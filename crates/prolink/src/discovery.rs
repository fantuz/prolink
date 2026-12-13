// SPDX-License-Identifier: GPL-3.0-only

//! Listening on UDP 50000: who is on the network.
//!
//! Entirely passive. Starting a [`Discovery`] transmits nothing, which is what
//! makes it safe to run next to a live rig: it cannot contend for a device
//! number and cannot disturb anything. Announcing is a separate, explicit step
//! — see [`crate::virtual_cdj`].
//!
//! # What passive listening can and cannot tell you
//!
//! Keep-alives are broadcast, so a passive listener sees every device, its
//! number, its name, its address and its hardware address. That is enough to
//! reach a player's NFS export and pull its database.
//!
//! It is **not** enough to know what is in a player's slots, or who holds tempo
//! master. Both are published only in UDP-50002 status packets, and those are
//! unicast to peers that have announced themselves: 1507 status packets in one
//! session all went deck-to-deck, and not one reached a host that had been on
//! the network the whole time without announcing (F21).

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use prolink_proto::{DISCOVERY_PORT, MacAddress, djl};
use tokio::net::UdpSocket;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tracing::{debug, trace, warn};

use crate::device::{Device, DeviceEvent, DeviceTable};
use crate::interface::Interface;
use crate::socket::{self, MAX_DATAGRAM};
use crate::{Error, Result};

/// How many events a slow subscriber may fall behind before it starts missing
/// them. Device churn is rare, so this is generous.
const EVENT_CAPACITY: usize = 256;

/// How often silent devices are checked for staleness.
const REAP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

/// Datagrams from one address on UDP 50000 that did not decode.
///
/// Counted per source so that a peer speaking a form this crate does not model
/// is reported instead of silently missing from the device list. Since
/// 2026-12-10 AlphaTheta encrypts PRO DJ LINK on patched firmware (CDJ-3000
/// 3.64+, CDJ-3000X 1.83+), and no public description of the encrypted form
/// exists yet; a deck that is on the cable but never appears, while this
/// counter grows for its address, is the first thing to suspect. See
/// `docs/ENCRYPTED-LINK.md`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Undecodable {
    /// The sending address.
    pub from: Ipv4Addr,
    /// How many datagrams from it failed to decode.
    pub count: u64,
    /// Size of the most recent one.
    pub last_len: usize,
    /// Whether the most recent one still began with the Pro DJ Link magic.
    /// `false` with a steady count is what a fully encrypted datagram would
    /// look like; `true` is more likely a packet kind we do not model.
    pub has_magic: bool,
}

/// One decoded discovery datagram and where it came from.
#[derive(Clone, Debug)]
pub struct Announcement {
    /// The decoded packet.
    pub packet: djl::Packet,
    /// The address it arrived from. Not always the address the packet claims —
    /// which is the point of keeping both.
    pub from: Ipv4Addr,
}

/// A passive listener on UDP 50000.
///
/// Dropping it stops the listener.
#[derive(Debug)]
pub struct Discovery {
    interface: Interface,
    socket: Arc<UdpSocket>,
    table: Arc<Mutex<DeviceTable>>,
    events: broadcast::Sender<DeviceEvent>,
    announcements: broadcast::Sender<Announcement>,
    undecodable: Arc<Mutex<UndecodableSources>>,
    tasks: Vec<JoinHandle<()>>,
}

impl Discovery {
    /// Start listening on `interface`.
    ///
    /// Transmits nothing.
    #[expect(
        clippy::unused_async,
        reason = "spawns tasks, so it needs a tokio runtime; async is how that is documented \
                  at the call site, and keeps the signature stable if setup later awaits"
    )]
    pub async fn start(interface: Interface) -> Result<Self> {
        let socket = Arc::new(socket::bind(DISCOVERY_PORT, Some(&interface))?);
        let table = Arc::new(Mutex::new(DeviceTable::new()));
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        let (announcements, _) = broadcast::channel(EVENT_CAPACITY);

        let mut discovery = Self {
            interface,
            socket,
            table,
            events,
            announcements,
            undecodable: Arc::default(),
            tasks: Vec::new(),
        };
        discovery.tasks.push(discovery.spawn_receiver());
        discovery.tasks.push(discovery.spawn_reaper());
        Ok(discovery)
    }

    /// The interface being listened on.
    pub fn interface(&self) -> &Interface {
        &self.interface
    }

    /// The socket, shared so that a virtual CDJ can transmit from it.
    ///
    /// Replies to a device-number claim — conflicts, and mixer assignments —
    /// are unicast **to port 50000**, so an announcer must send from the port it
    /// is listening on. A second socket would mean never hearing the answer.
    pub fn socket(&self) -> Arc<UdpSocket> {
        Arc::clone(&self.socket)
    }

    /// Every device currently known, ordered by number.
    pub fn devices(&self) -> Vec<Device> {
        self.with_table(DeviceTable::all)
    }

    /// Devices currently answering.
    pub fn online(&self) -> Vec<Device> {
        self.with_table(DeviceTable::online)
    }

    /// Every device number ever observed, including from devices since gone.
    pub fn numbers_seen(&self) -> std::collections::BTreeSet<u8> {
        self.with_table(|table| table.numbers_seen().clone())
    }

    /// Whether nothing else was on the network when this was asked.
    ///
    /// What a deck starts from: it drives both the stage-3 claim repeat count
    /// and keep-alive byte `0x25`, and a deck holding `0x02` keeps it as peers
    /// join (F9). It is not the last word on `0x25`, which the devices settle
    /// between them afterwards (`docs/PROTOCOL.md` §2.5).
    pub fn is_alone(&self) -> bool {
        self.with_table(DeviceTable::is_empty)
    }

    /// Stop treating packets from this address as coming from a peer.
    ///
    /// We bind `0.0.0.0` and so receive our own broadcasts.
    pub fn ignore(&self, mac: MacAddress) {
        self.with_table_mut(|table| table.ignore(mac));
    }

    /// Sources whose datagrams on 50000 did not decode, by address.
    ///
    /// Empty on a healthy legacy link. See [`Undecodable`].
    pub fn undecodable(&self) -> Vec<Undecodable> {
        match self.undecodable.lock() {
            Ok(sources) => sources.list(),
            Err(poisoned) => poisoned.into_inner().list(),
        }
    }

    /// Reads the online devices without borrowing `self`, for a task that
    /// outlives the borrow (a subscriber rebuilding after it lagged).
    pub(crate) fn online_reader(&self) -> impl Fn() -> Vec<Device> + Send + Sync + 'static {
        let table = Arc::clone(&self.table);
        move || match table.lock() {
            Ok(table) => table.online(),
            Err(poisoned) => poisoned.into_inner().online(),
        }
    }

    /// Subscribe to changes in the device table.
    pub fn subscribe(&self) -> broadcast::Receiver<DeviceEvent> {
        self.events.subscribe()
    }

    /// Subscribe to every decoded discovery datagram, including the ones that
    /// do not change the table.
    ///
    /// This is what a virtual CDJ watches for conflict packets aimed at the
    /// number it is claiming.
    pub fn announcements(&self) -> broadcast::Receiver<Announcement> {
        self.announcements.subscribe()
    }

    fn with_table<T>(&self, read: impl FnOnce(&DeviceTable) -> T) -> T {
        match self.table.lock() {
            Ok(table) => read(&table),
            // The table holds no invariants that a panic mid-update could break
            // — every mutation is a single assignment — so recovering is
            // strictly better than propagating a panic into a DJ's set.
            Err(poisoned) => read(&poisoned.into_inner()),
        }
    }

    fn with_table_mut<T>(&self, write: impl FnOnce(&mut DeviceTable) -> T) -> T {
        match self.table.lock() {
            Ok(mut table) => write(&mut table),
            Err(poisoned) => write(&mut poisoned.into_inner()),
        }
    }

    fn spawn_receiver(&self) -> JoinHandle<()> {
        let socket = Arc::clone(&self.socket);
        let table = Arc::clone(&self.table);
        let events = self.events.clone();
        let announcements = self.announcements.clone();
        let undecodable = Arc::clone(&self.undecodable);

        tokio::spawn(async move {
            let mut buffer = vec![0u8; MAX_DATAGRAM];
            loop {
                let (len, from) = socket::recv_from(&socket, &mut buffer, "discovery").await;
                let SocketAddr::V4(from) = from else { continue };
                let Some(datagram) = buffer.get(..len) else {
                    continue;
                };

                let packet = match djl::Packet::decode(datagram) {
                    Ok(packet) => packet,
                    Err(error) => {
                        // Something else on port 50000, or a form we do not
                        // model. Not worth a warning at every keep-alive.
                        trace!(%error, bytes = len, "undecodable datagram on 50000");
                        record_undecodable(&undecodable, *from.ip(), datagram);
                        continue;
                    }
                };

                let event = match table.lock() {
                    Ok(mut table) => table.observe(&packet, Instant::now()),
                    Err(poisoned) => poisoned.into_inner().observe(&packet, Instant::now()),
                };
                if let Some(event) = event {
                    debug!(?event, "device table changed");
                    // A send with no subscribers is not an error here.
                    let _ = events.send(event);
                }
                let _ = announcements.send(Announcement {
                    packet,
                    from: *from.ip(),
                });
            }
        })
    }

    fn spawn_reaper(&self) -> JoinHandle<()> {
        let table = Arc::clone(&self.table);
        let events = self.events.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(REAP_INTERVAL);
            loop {
                ticker.tick().await;
                let expired = match table.lock() {
                    Ok(mut table) => table.reap(Instant::now()),
                    Err(poisoned) => poisoned.into_inner().reap(Instant::now()),
                };
                for event in expired {
                    debug!(?event, "device timed out");
                    let _ = events.send(event);
                }
            }
        })
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// Watch the network for `duration` and return what was seen.
///
/// A convenience for the common one-shot case. Transmits nothing.
pub async fn scan(interface: Interface, duration: std::time::Duration) -> Result<Vec<Device>> {
    let discovery = Discovery::start(interface).await?;
    tokio::time::sleep(duration).await;
    Ok(discovery.devices())
}

/// How long to watch before a device that is present can be assumed to have
/// been seen.
///
/// A CDJ broadcasts every 2.0 s, so anything longer than that catches a settled
/// device; the margin covers one dropped packet.
pub const SCAN_DURATION: std::time::Duration = std::time::Duration::from_millis(4500);

impl Discovery {
    /// The error to raise when nothing browsable is free, listing what is taken.
    pub(crate) fn no_browsable_number(&self) -> Error {
        Error::NoBrowsableNumber {
            taken: self.numbers_seen().into_iter().collect(),
        }
    }
}

/// How many sources of undecodable datagrams are remembered.
///
/// Anyone on the segment can send junk to UDP 50000, from as many addresses as
/// they like; past this many the source seen least recently is forgotten. A
/// real link has a handful of devices, so a source that matters is never the
/// one dropped.
const MAX_UNDECODABLE_SOURCES: usize = 64;

/// The sources of undecodable datagrams, at most [`MAX_UNDECODABLE_SOURCES`].
#[derive(Debug, Default)]
struct UndecodableSources {
    /// Each source's counts, and when it was last seen in datagrams counted
    /// overall: a sequence number, so ties cannot happen.
    sources: std::collections::BTreeMap<Ipv4Addr, (Undecodable, u64)>,
    /// Datagrams counted so far.
    seen: u64,
    /// Whether a source has ever been forgotten to make room.
    overflowed: bool,
}

impl UndecodableSources {
    fn list(&self) -> Vec<Undecodable> {
        self.sources.values().map(|(source, _)| *source).collect()
    }
}

/// Count one undecodable datagram, and say so once per source.
///
/// Once per source *remembered*: past [`MAX_UNDECODABLE_SOURCES`] the least
/// recently seen is forgotten, and a source new at that point is reported at
/// debug level only — one warning says the table overflowed — so that junk
/// from ever-changing addresses cannot turn into a warning per datagram.
fn record_undecodable(sources: &Mutex<UndecodableSources>, from: Ipv4Addr, datagram: &[u8]) {
    let mut sources = match sources.lock() {
        Ok(sources) => sources,
        Err(poisoned) => poisoned.into_inner(),
    };
    let sources = &mut *sources;
    sources.seen = sources.seen.saturating_add(1);
    let mut evicted = None;
    if !sources.sources.contains_key(&from) && sources.sources.len() >= MAX_UNDECODABLE_SOURCES {
        evicted = sources
            .sources
            .iter()
            .min_by_key(|(_, (_, last))| *last)
            .map(|(address, _)| *address);
        if let Some(address) = evicted {
            sources.sources.remove(&address);
        }
    }
    let has_magic = datagram.starts_with(&prolink_proto::MAGIC);
    let (entry, last) = sources.sources.entry(from).or_insert((
        Undecodable {
            from,
            count: 0,
            last_len: 0,
            has_magic,
        },
        0,
    ));
    *last = sources.seen;
    entry.count = entry.count.saturating_add(1);
    entry.last_len = datagram.len();
    entry.has_magic = has_magic;
    if entry.count != 1 {
        return;
    }
    match evicted {
        None => warn!(
            %from,
            bytes = datagram.len(),
            has_magic,
            "a device on UDP 50000 sends datagrams this version cannot decode; \
             if it is a deck on encrypted PRO DJ LINK firmware it will not appear \
             (see docs/ENCRYPTED-LINK.md)"
        ),
        Some(forgotten) => {
            if !sources.overflowed {
                warn!(
                    limit = MAX_UNDECODABLE_SOURCES,
                    "more sources than this sends undecodable datagrams to UDP 50000; \
                     forgetting the least recently seen, and reporting new ones at debug level"
                );
                sources.overflowed = true;
            }
            debug!(%from, %forgotten, bytes = datagram.len(), has_magic, "another source of undecodable datagrams");
        }
    }
}

#[cfg(test)]
mod undecodable_tests {
    use super::*;

    #[test]
    fn counts_per_source_and_tracks_the_magic() {
        let map = Mutex::new(UndecodableSources::default());
        let deck = Ipv4Addr::new(169, 254, 1, 2);
        record_undecodable(&map, deck, &[0xde, 0xad, 0xbe, 0xef]);
        record_undecodable(&map, deck, b"Qspt1WmJOL\xff\xff");
        let seen = map.lock().unwrap().list();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].count, 2);
        assert_eq!(seen[0].last_len, 12);
        assert!(seen[0].has_magic);
    }

    #[test]
    fn the_map_is_capped_and_forgets_the_least_recently_seen() {
        let map = Mutex::new(UndecodableSources::default());
        let source = |n: usize| Ipv4Addr::new(10, 0, 0, u8::try_from(n).unwrap());
        for n in 0..MAX_UNDECODABLE_SOURCES {
            record_undecodable(&map, source(n), &[0]);
        }
        // Source 0 is heard from again, so source 1 is now the least recent.
        record_undecodable(&map, source(0), &[0]);
        for n in MAX_UNDECODABLE_SOURCES..MAX_UNDECODABLE_SOURCES + 3 {
            record_undecodable(&map, source(n), &[0]);
        }
        let sources = map.lock().unwrap();
        let held: Vec<Ipv4Addr> = sources.list().iter().map(|seen| seen.from).collect();
        assert_eq!(held.len(), MAX_UNDECODABLE_SOURCES, "capped");
        assert!(held.contains(&source(0)), "seen lately: kept");
        assert_eq!(
            sources.sources.get(&source(0)).map(|(seen, _)| seen.count),
            Some(2),
            "and its count with it"
        );
        for gone in 1..=3 {
            assert!(!held.contains(&source(gone)), "source {gone} forgotten");
        }
        assert!(held.contains(&source(MAX_UNDECODABLE_SOURCES + 2)));
        assert!(sources.overflowed);
    }
}
