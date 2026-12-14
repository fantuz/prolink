// SPDX-License-Identifier: GPL-3.0-only

//! The peer table: who is on the Pro DJ Link network right now.
//!
//! # Keyed by MAC
//!
//! Not by device number, and not by address. Both of the obvious alternatives
//! are unstable in ways that matter: a player's number can be reassigned during
//! the startup handshake, and its address changes if the network switches
//! between DHCP and link-local self-assignment. The MAC is the one identifier
//! that survives both, which also makes it the right key for a library cache.
//!
//! # Two-tier lifetime
//!
//! A CDJ can drop off for a couple of seconds — a nudged cable, a switch
//! reconverging — and come straight back. Treating that as "device removed"
//! would tear down whatever the caller has built on top of it for a blip. So a
//! device that stops sending keep-alives first goes **stale** (still listed,
//! marked offline, all state retained) and only later is **forgotten**.
//!
//! The stale threshold is five missed keep-alives at the measured 2.0 s cadence,
//! not the six or seven that a mistaken 1.5 s cadence implies (C12).
//!
//! # Numbers are remembered after their owner is not
//!
//! [`DeviceTable::numbers_seen`] is never pruned, and that is deliberate. An
//! XDJ-XZ and an Opus Quad do not defend their numbers with conflict packets at
//! all, so "I have not seen a conflict" is *not* evidence that a number is free
//! — only "I have never seen anyone use it" is, and that requires remembering
//! numbers belonging to devices that have since gone quiet.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use prolink_proto::djl::{self, Body};
use prolink_proto::{DeviceKind, DeviceName, DeviceNumber, MacAddress};
use tracing::{debug, info};

/// A device silent for this long is marked offline, but kept.
pub const STALE_AFTER: Duration = djl::DEVICE_TIMEOUT;

/// ...and dropped entirely this long after that.
pub const FORGET_AFTER: Duration = Duration::from_mins(1);

/// One peer, as learned purely by listening.
#[derive(Clone, PartialEq, Eq)]
pub struct Device {
    /// The key. Stable across renumbering and readdressing.
    pub mac: MacAddress,
    /// Where to unicast to.
    pub ip: Ipv4Addr,
    /// The name it announces, and the literal bytes of that field — the padding
    /// is part of what makes an announcement recognisable.
    pub name: DeviceName,
    /// The number it currently holds.
    pub number: DeviceNumber,
    /// What kind of device it says it is.
    pub kind: DeviceKind,
    /// How many peers it says it can see, including itself.
    pub peer_count: u8,
    /// Keep-alive byte `0x35`, a product-generation code.
    pub generation: u8,
    /// When we first heard from it.
    pub first_seen: Instant,
    /// When we last heard from it.
    pub last_seen: Instant,
    /// How many keep-alives we have folded in.
    pub keep_alives: u64,
    /// Whether it has gone quiet.
    pub offline: bool,
}

impl Device {
    /// Standalone XDJ player identity for display. These players can use
    /// the same kind and generation as a CDJ-2000nexus. Only the complete
    /// announced name distinguishes the original 1000 from the MK2.
    pub fn xdj_player_model(&self) -> Option<&'static str> {
        if self.kind != DeviceKind::CDJ || !(1..=4).contains(&self.number.get()) {
            return None;
        }
        ["XDJ-700", "XDJ-1000", "XDJ-1000MK2"]
            .into_iter()
            .find(|model| self.name == DeviceName::new(model))
    }

    /// CDJ identity for display on kind 0x03, which computers also use.
    ///
    /// Two CDJ-3000X players on firmware 1.31 announced 0xe4 in byte 0x35
    /// (<https://github.com/key2/libdjlink/blob/main/tests/test_wire.c>).
    /// Match the observed name too. The high bit alone is insufficient to
    /// identify an X, and says nothing about our own announcement policy.
    pub fn cdj_3000_model(&self) -> Option<&'static str> {
        if self.kind != DeviceKind::REKORDBOX_OR_CDJ3000 || !self.number.is_player() {
            return None;
        }
        match self.generation {
            0x64 => Some("CDJ-3000"),
            0xe4 if self.name == DeviceName::new("CDJ-3000X") => Some("CDJ-3000X"),
            _ => None,
        }
    }

    /// Product generation, from keep-alive byte `0x35`.
    ///
    /// The pre-hardware literature reads this byte as "00 classic, 01 typical
    /// CDJ, 64 CDJ-3000", which would make every nexus deck "classic". It is
    /// wrong: both a CDJ-2000nexus and a DJM-2000nexus send **`0x00`** (C3), and
    /// `0x01` has never been observed on hardware at all.
    pub fn generation_name(&self) -> &'static str {
        match self.generation {
            0x00 => self.xdj_player_model().unwrap_or("nexus or earlier"),
            0x01 => "0x01 (documented, never observed)",
            0x20 => "Stagehand",
            0x64 => "CDJ-3000",
            _ => self.cdj_3000_model().unwrap_or("unknown"),
        }
    }

    /// How long since its last keep-alive.
    pub fn silence(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.last_seen)
    }
}

impl fmt::Display for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:>2}  {:<20}  {:<15}  {}  {}",
            self.number,
            self.name,
            self.ip,
            self.mac,
            self.generation_name()
        )?;
        if self.offline {
            f.write_str("  (offline)")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Device")
            .field("number", &self.number)
            .field("name", &self.name)
            .field("ip", &self.ip)
            .field("mac", &self.mac)
            .field("kind", &self.kind)
            .field("offline", &self.offline)
            .finish_non_exhaustive()
    }
}

/// Something changed in the table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceEvent {
    /// A device we had not seen before.
    Found(Device),
    /// A device whose number, address or name changed.
    Updated(Device),
    /// A device that stopped sending keep-alives.
    WentOffline(Device),
    /// A device that came back before being forgotten.
    CameBack(Device),
    /// A device dropped from the table entirely.
    Forgotten(Device),
}

impl DeviceEvent {
    /// The device this event is about.
    pub fn device(&self) -> &Device {
        match self {
            Self::Found(device)
            | Self::Updated(device)
            | Self::WentOffline(device)
            | Self::CameBack(device)
            | Self::Forgotten(device) => device,
        }
    }
}

/// How many (sender, number) pairs of number-assignment packets are
/// remembered for logging, as for undecodable sources in discovery: past
/// this many the pair seen least recently is forgotten.
const MAX_ASSIGNMENTS_LOGGED: usize = 64;

/// The number-assignment packets (discovery `0x01`/`0x03`) already logged at
/// info level, keyed by sender name and number, at most
/// [`MAX_ASSIGNMENTS_LOGGED`] of them.
#[derive(Debug, Default)]
struct AssignmentLog {
    /// When each pair was last seen, in packets counted overall.
    pairs: BTreeMap<([u8; DeviceName::LEN], u8), u64>,
    /// Packets counted so far.
    seen: u64,
}

impl AssignmentLog {
    /// Note one packet; `true` if this pair was not remembered yet.
    fn first_time(&mut self, from: DeviceName, number: u8) -> bool {
        self.seen = self.seen.saturating_add(1);
        let key = (from.0, number);
        let first = !self.pairs.contains_key(&key);
        if first
            && self.pairs.len() >= MAX_ASSIGNMENTS_LOGGED
            && let Some(oldest) = self
                .pairs
                .iter()
                .min_by_key(|(_, last)| **last)
                .map(|(pair, _)| *pair)
        {
            self.pairs.remove(&oldest);
        }
        self.pairs.insert(key, self.seen);
        first
    }
}

/// Peers keyed by MAC, with staleness and forgetting.
#[derive(Debug)]
pub struct DeviceTable {
    devices: BTreeMap<[u8; 6], Device>,
    numbers_seen: BTreeSet<u8>,
    assignments: AssignmentLog,
    ignored: BTreeSet<[u8; 6]>,
    stale_after: Duration,
    forget_after: Duration,
}

impl Default for DeviceTable {
    fn default() -> Self {
        Self::new()
    }
}

impl DeviceTable {
    /// An empty table with the observed timings.
    pub fn new() -> Self {
        Self {
            devices: BTreeMap::new(),
            numbers_seen: BTreeSet::new(),
            assignments: AssignmentLog::default(),
            ignored: BTreeSet::new(),
            stale_after: STALE_AFTER,
            forget_after: FORGET_AFTER,
        }
    }

    /// Ignore packets from this hardware address.
    ///
    /// We bind `0.0.0.0` and so receive our own broadcasts. Without this, an
    /// announcing virtual CDJ lists itself as a peer — confusing in output, and
    /// it would corrupt the peer count we put in our own keep-alive.
    pub fn ignore(&mut self, mac: MacAddress) {
        self.ignored.insert(mac.0);
    }

    /// Fold one decoded UDP-50000 packet into the table.
    ///
    /// **Only keep-alives create devices.** They are the only packet carrying
    /// the full set — number, name, MAC, address — and the only one a settled
    /// device keeps sending. Claim packets contribute their proposed number to
    /// [`Self::numbers_seen`] but do not create entries, because a device
    /// mid-handshake may never end up with the number it is proposing.
    pub fn observe(&mut self, packet: &djl::Packet, now: Instant) -> Option<DeviceEvent> {
        if packet
            .body
            .mac()
            .is_some_and(|mac| self.ignored.contains(&mac.0))
        {
            return None;
        }

        let Body::KeepAlive {
            device_number,
            mac,
            ip,
            peer_count,
            trailing,
            ..
        } = packet.body
        else {
            if let Some(number) = packet.body.device_number().filter(|&number| number != 0) {
                self.numbers_seen.insert(number);
            }
            self.observe_mixer_assignment(packet);
            return None;
        };

        self.numbers_seen.insert(device_number);
        // A keep-alive naming device 0 cannot be addressed, so it cannot become
        // a peer. Its number still counts as seen, above.
        let number = DeviceNumber::new(device_number)?;

        match self.devices.get_mut(&mac.0) {
            None => {
                let device = Device {
                    mac,
                    ip,
                    name: packet.name,
                    number,
                    kind: packet.device_kind,
                    peer_count,
                    generation: trailing,
                    first_seen: now,
                    last_seen: now,
                    keep_alives: 1,
                    offline: false,
                };
                self.devices.insert(mac.0, device.clone());
                Some(DeviceEvent::Found(device))
            }
            Some(existing) => {
                let was_offline = existing.offline;
                let changed =
                    existing.number != number || existing.ip != ip || existing.name != packet.name;
                existing.last_seen = now;
                existing.keep_alives = existing.keep_alives.saturating_add(1);
                existing.number = number;
                existing.ip = ip;
                existing.name = packet.name;
                existing.kind = packet.device_kind;
                existing.peer_count = peer_count;
                existing.generation = trailing;
                existing.offline = false;

                if was_offline {
                    Some(DeviceEvent::CameBack(existing.clone()))
                } else if changed {
                    Some(DeviceEvent::Updated(existing.clone()))
                } else {
                    None
                }
            }
        }
    }

    /// Log a type `0x01` or `0x03` discovery packet, and remember the number a
    /// `0x03` carries.
    ///
    /// A DJM unicasts type `0x01` ("I will assign you a number") and then
    /// `0x03` ("use number D") to a player on one of its channel-specific LINK
    /// ports — **literature only**, since no DJM is in this project's captures.
    /// An emulated CDJ-2000nexus sends the same `0x03` carrying the number it
    /// holds, to a joiner proposing that number (`emu-captures/E10`–`E20`).
    /// Either way the number is taken or being handed out, so it is recorded
    /// in [`Self::numbers_seen`], which the claim chain's candidates skip once
    /// its prescan is over. It is **not** honoured: a virtual CDJ keeps its
    /// own claim until a DJM capture shows what a real exchange looks like
    /// ([#42](https://github.com/fantuz/prolink/issues/42)).
    ///
    /// A DJM repeats these, and an emulated deck answers every joiner, so each
    /// (sender, number) is logged at info level once and at debug level after
    /// that; see [`AssignmentLog`].
    fn observe_mixer_assignment(&mut self, packet: &djl::Packet) {
        if let Some(assign) = packet.mixer_assign() {
            let number = assign.device_number.get();
            self.numbers_seen.insert(number);
            if self.assignments.first_time(packet.name, number) {
                info!(
                    from = %packet.name,
                    number,
                    "number assignment (discovery type 0x03) seen; recorded as a number \
                     seen, not honoured (literature-only decode for a mixer)"
                );
            } else {
                debug!(from = %packet.name, number, "number assignment (discovery type 0x03) again");
            }
        } else if let Some(intent) = packet.mixer_assign_intent() {
            // The intent carries no number: one entry per mixer, as number 0.
            if self.assignments.first_time(packet.name, 0) {
                info!(
                    mixer = %packet.name,
                    ip = %intent.ip,
                    "a mixer announced it will assign a device number on its channel port \
                     (discovery type 0x01, literature-only decode; not honoured)"
                );
            } else {
                debug!(mixer = %packet.name, ip = %intent.ip, "number assignment intent (discovery type 0x01) again");
            }
        }
    }

    /// Mark newly-silent devices offline and drop long-gone ones.
    pub fn reap(&mut self, now: Instant) -> Vec<DeviceEvent> {
        let mut events = Vec::new();
        self.devices.retain(|_, device| {
            let silence = device.silence(now);
            if silence > self.stale_after + self.forget_after {
                events.push(DeviceEvent::Forgotten(device.clone()));
                false
            } else {
                if silence > self.stale_after && !device.offline {
                    device.offline = true;
                    events.push(DeviceEvent::WentOffline(device.clone()));
                }
                true
            }
        });
        events
    }

    /// Drop every offline device now, without waiting out the grace period.
    pub fn forget_offline(&mut self) -> Vec<DeviceEvent> {
        let mut events = Vec::new();
        self.devices.retain(|_, device| {
            if device.offline {
                events.push(DeviceEvent::Forgotten(device.clone()));
                false
            } else {
                true
            }
        });
        events
    }

    /// Every device, ordered by number then address.
    pub fn all(&self) -> Vec<Device> {
        let mut devices: Vec<Device> = self.devices.values().cloned().collect();
        devices.sort_by_key(|device| (device.number, device.ip));
        devices
    }

    /// Devices currently answering.
    pub fn online(&self) -> Vec<Device> {
        self.all()
            .into_iter()
            .filter(|device| !device.offline)
            .collect()
    }

    /// The device holding this number, if any.
    pub fn by_number(&self, number: DeviceNumber) -> Option<Device> {
        self.devices
            .values()
            .find(|device| device.number == number)
            .cloned()
    }

    /// The device at this address, if any.
    pub fn by_ip(&self, ip: Ipv4Addr) -> Option<Device> {
        self.devices
            .values()
            .find(|device| device.ip == ip)
            .cloned()
    }

    /// Every device number ever observed, including from devices since gone.
    pub fn numbers_seen(&self) -> &BTreeSet<u8> {
        &self.numbers_seen
    }

    /// How many devices are in the table.
    pub fn len(&self) -> usize {
        self.devices.len()
    }

    /// Whether the table is empty — which is also how a virtual CDJ decides
    /// whether it was first onto the network.
    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keep_alive(number: u8, mac: [u8; 6], ip: [u8; 4]) -> djl::Packet {
        djl::Packet::new(
            DeviceName::new("CDJ-2000nexus"),
            DeviceKind::CDJ,
            Body::KeepAlive {
                device_number: number,
                was_first_on_network: 0x02,
                mac: MacAddress(mac),
                ip: Ipv4Addr::from(ip),
                peer_count: 1,
                pad_31: [0; 3],
                flags: 0x01,
                trailing: 0x00,
            },
        )
    }

    /// Both public KA_CDJ1 and KA_CDJ2 observations, firmware 1.31.
    /// <https://github.com/key2/libdjlink/blob/main/tests/test_wire.c>
    const CDJ_3000X: [[u8; 54]; 2] = [
        [
            0x51, 0x73, 0x70, 0x74, 0x31, 0x57, 0x6d, 0x4a, 0x4f, 0x4c, 0x06, 0x00, 0x43, 0x44,
            0x4a, 0x2d, 0x33, 0x30, 0x30, 0x30, 0x58, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x01, 0x03, 0x00, 0x36, 0x01, 0x01, 0x24, 0x97, 0xed, 0x3e,
            0x4c, 0x79, 0xa9, 0xfe, 0x07, 0xb9, 0x03, 0x00, 0x00, 0x00, 0x01, 0xe4,
        ],
        [
            0x51, 0x73, 0x70, 0x74, 0x31, 0x57, 0x6d, 0x4a, 0x4f, 0x4c, 0x06, 0x00, 0x43, 0x44,
            0x4a, 0x2d, 0x33, 0x30, 0x30, 0x30, 0x58, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x01, 0x03, 0x00, 0x36, 0x02, 0x01, 0x24, 0x97, 0xed, 0x3e,
            0x54, 0x6e, 0xa9, 0xfe, 0x07, 0xa2, 0x03, 0x00, 0x00, 0x00, 0x01, 0xe4,
        ],
    ];

    #[test]
    fn two_cdj_3000x_keep_alives_remain_distinct_players() {
        let mut table = DeviceTable::new();
        for (number, bytes) in [1, 2].into_iter().zip(CDJ_3000X) {
            let packet = djl::Packet::decode(&bytes).unwrap();
            assert_eq!(packet.encode(), bytes, "keep the high bit on the wire");
            let Some(DeviceEvent::Found(peer)) = table.observe(&packet, Instant::now()) else {
                panic!("missing CDJ-3000X player {number}");
            };
            assert_eq!(peer.number.get(), number);
            assert_eq!(peer.kind, DeviceKind::REKORDBOX_OR_CDJ3000);
            assert_eq!(peer.generation, 0xe4);
            assert_eq!(peer.generation_name(), "CDJ-3000X");
            assert_eq!(peer.cdj_3000_model(), Some("CDJ-3000X"));
            assert!(table.observe(&packet, Instant::now()).is_none());
        }
        assert_eq!(table.len(), 2);
    }

    /// XDJ-700 discovery layout with synthetic addresses, then two synthetic
    /// peers using the same layout. See §1.2 of
    /// <https://alekappa75.github.io/aggeggino/docs/protocol-notes.html>.
    #[test]
    fn xdj_player_keep_alives_share_the_cdj_kind_and_retain_each_model() {
        let mut table = DeviceTable::new();
        for (number, model) in [(1, "XDJ-700"), (2, "XDJ-1000"), (3, "XDJ-1000MK2")] {
            let mut bytes = [0u8; 54];
            bytes[..12].copy_from_slice(b"Qspt1WmJOL\x06\x00");
            bytes[12..12 + model.len()].copy_from_slice(model.as_bytes());
            bytes[32..].copy_from_slice(&[
                1, 2, 0, 54, number, 1, 2, 0, 0, 0, 0, number, 192, 0, 2, number, 2, 0, 0, 0, 1, 0,
            ]);
            let packet = djl::Packet::decode(&bytes).unwrap();
            assert_eq!(packet.encode(), bytes);
            let Some(DeviceEvent::Found(peer)) = table.observe(&packet, Instant::now()) else {
                panic!("missing {model}");
            };
            assert_eq!(peer.number.get(), number);
            assert_eq!(peer.kind, DeviceKind::CDJ);
            assert_eq!(peer.generation, 0);
            assert_eq!(peer.xdj_player_model(), Some(model));
            assert_eq!(peer.generation_name(), model);
            assert!(table.observe(&packet, Instant::now()).is_none());
        }
        assert_eq!(table.len(), 3);
    }

    #[test]
    fn a_keep_alive_creates_a_device() {
        let mut table = DeviceTable::new();
        let event = table.observe(
            &keep_alive(2, [1, 2, 3, 4, 5, 6], [169, 254, 1, 2]),
            Instant::now(),
        );
        assert!(matches!(event, Some(DeviceEvent::Found(_))));
        assert_eq!(table.len(), 1);
    }

    #[test]
    fn a_claim_contributes_its_number_without_creating_a_device() {
        // A device mid-handshake may never end up with the number it proposes.
        let mut table = DeviceTable::new();
        let claim = djl::Packet::new(
            DeviceName::default(),
            DeviceKind::CDJ,
            Body::ClaimNumber {
                device_number: 3,
                iteration: 1,
            },
        );
        assert!(table.observe(&claim, Instant::now()).is_none());
        assert!(table.is_empty());
        assert!(
            table.numbers_seen().contains(&3),
            "but the number is remembered"
        );
    }

    #[test]
    fn renumbering_is_an_update_not_a_new_device() {
        let mut table = DeviceTable::new();
        let now = Instant::now();
        table.observe(&keep_alive(2, [1, 2, 3, 4, 5, 6], [169, 254, 1, 2]), now);
        let event = table.observe(&keep_alive(4, [1, 2, 3, 4, 5, 6], [169, 254, 1, 2]), now);
        assert!(matches!(event, Some(DeviceEvent::Updated(_))));
        assert_eq!(table.len(), 1, "keyed by MAC, so this is the same device");
    }

    #[test]
    fn readdressing_is_an_update_not_a_new_device() {
        // DHCP giving up and link-local taking over is exactly this.
        let mut table = DeviceTable::new();
        let now = Instant::now();
        table.observe(&keep_alive(2, [1, 2, 3, 4, 5, 6], [192, 168, 1, 5]), now);
        let event = table.observe(&keep_alive(2, [1, 2, 3, 4, 5, 6], [169, 254, 1, 2]), now);
        assert!(matches!(event, Some(DeviceEvent::Updated(_))));
        assert_eq!(table.len(), 1);
    }

    #[test]
    fn a_repeated_keep_alive_is_not_an_event() {
        let mut table = DeviceTable::new();
        let now = Instant::now();
        let packet = keep_alive(2, [1, 2, 3, 4, 5, 6], [169, 254, 1, 2]);
        table.observe(&packet, now);
        assert!(table.observe(&packet, now).is_none(), "nothing changed");
    }

    #[test]
    fn silence_makes_a_device_offline_before_it_is_forgotten() {
        let mut table = DeviceTable::new();
        let start = Instant::now();
        table.observe(&keep_alive(2, [1, 2, 3, 4, 5, 6], [169, 254, 1, 2]), start);

        assert!(
            table.reap(start + Duration::from_secs(5)).is_empty(),
            "still fresh"
        );

        let events = table.reap(start + STALE_AFTER + Duration::from_secs(1));
        assert!(matches!(events.as_slice(), [DeviceEvent::WentOffline(_)]));
        assert_eq!(table.len(), 1, "kept, so a blip does not tear down state");
        assert!(table.online().is_empty());

        let events = table.reap(start + STALE_AFTER + FORGET_AFTER + Duration::from_secs(1));
        assert!(matches!(events.as_slice(), [DeviceEvent::Forgotten(_)]));
        assert!(table.is_empty());
    }

    #[test]
    fn a_device_that_comes_back_is_not_a_new_device() {
        let mut table = DeviceTable::new();
        let start = Instant::now();
        let packet = keep_alive(2, [1, 2, 3, 4, 5, 6], [169, 254, 1, 2]);
        table.observe(&packet, start);
        table.reap(start + STALE_AFTER + Duration::from_secs(1));

        let event = table.observe(&packet, start + STALE_AFTER + Duration::from_secs(2));
        assert!(matches!(event, Some(DeviceEvent::CameBack(_))));
        assert_eq!(table.online().len(), 1);
    }

    #[test]
    fn a_forgotten_devices_number_is_still_remembered() {
        // Silence is not evidence a number is free: an XDJ-XZ and an Opus Quad
        // do not defend their numbers at all.
        let mut table = DeviceTable::new();
        let start = Instant::now();
        table.observe(&keep_alive(2, [1, 2, 3, 4, 5, 6], [169, 254, 1, 2]), start);
        table.reap(start + STALE_AFTER + FORGET_AFTER + Duration::from_secs(1));
        assert!(table.is_empty());
        assert!(table.numbers_seen().contains(&2));
    }

    fn from_mixer(kind: djl::PacketKind, payload: Vec<u8>) -> djl::Packet {
        djl::Packet::new(
            DeviceName::new("DJM-2000nexus"),
            DeviceKind::MIXER,
            Body::Unknown { kind, payload },
        )
    }

    #[test]
    fn a_mixer_assigned_number_is_seen_but_creates_no_device() {
        let mut table = DeviceTable::new();
        let now = Instant::now();
        let intent = from_mixer(
            djl::PacketKind::MIXER_ASSIGN_INTENT,
            vec![169, 254, 1, 33, 0, 0xe0, 0x36, 1, 2, 3, 1],
        );
        assert!(table.observe(&intent, now).is_none());
        assert!(
            table.numbers_seen().is_empty(),
            "the intent carries no number"
        );

        let assign = from_mixer(djl::PacketKind::MIXER_ASSIGN, vec![3, 1, 0]);
        assert!(table.observe(&assign, now).is_none());
        assert!(table.is_empty(), "only keep-alives create devices");
        assert!(table.numbers_seen().contains(&3));

        let zero = from_mixer(djl::PacketKind::MIXER_ASSIGN, vec![0, 1, 0]);
        table.observe(&zero, now);
        assert!(!table.numbers_seen().contains(&0));
    }

    #[test]
    fn a_repeated_assignment_is_logged_once_and_the_log_is_bounded() {
        let mut table = DeviceTable::new();
        let now = Instant::now();
        let assign = from_mixer(djl::PacketKind::MIXER_ASSIGN, vec![3, 1, 0]);
        for _ in 0..10 {
            table.observe(&assign, now);
        }
        assert!(
            table.numbers_seen().contains(&3),
            "still recorded every time"
        );
        assert_eq!(table.assignments.pairs.len(), 1, "one pair, logged once");
        assert!(
            !table
                .assignments
                .first_time(DeviceName::new("DJM-2000nexus"), 3)
        );
        assert!(
            table
                .assignments
                .first_time(DeviceName::new("DJM-2000nexus"), 4)
        );

        let mut log = AssignmentLog::default();
        assert!(log.first_time(DeviceName::new("first"), 1));
        assert_eq!(MAX_ASSIGNMENTS_LOGGED, 64);
        // 65 new pairs: one more than fits, so "first" has to go.
        for number in 0..=64u8 {
            log.first_time(DeviceName::new("flood"), number);
            assert!(log.pairs.len() <= MAX_ASSIGNMENTS_LOGGED);
        }
        assert!(
            log.first_time(DeviceName::new("first"), 1),
            "the pair seen least recently was forgotten"
        );
    }

    #[test]
    fn our_own_broadcasts_are_not_peers() {
        let mut table = DeviceTable::new();
        table.ignore(MacAddress([1, 2, 3, 4, 5, 6]));
        let event = table.observe(
            &keep_alive(2, [1, 2, 3, 4, 5, 6], [169, 254, 1, 2]),
            Instant::now(),
        );
        assert!(event.is_none());
        assert!(table.is_empty());
    }
}
