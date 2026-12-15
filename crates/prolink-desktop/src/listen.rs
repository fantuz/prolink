// SPDX-License-Identifier: GPL-3.0-only

//! Find decks: a one-shot scan and a live monitor.
//!
//! Everything here only listens. [`Discovery::start`] binds UDP 50000 and
//! [`Monitor::start`] binds UDP 50001; neither transmits, and this module
//! never builds a `VirtualCdj` or sends a datagram of its own, so a deck on
//! the DJ network cannot tell that Prolink Desktop is there.

use std::net::Ipv4Addr;
use std::time::Duration;

use prolink::adapters::{self, Policy};
use prolink::device::Device;
use prolink::discovery::{self, Discovery};
use prolink::{DeviceKind, Interface, Monitor, MonitorEvent, PlayerState, Result};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio_util::sync::CancellationToken;

use crate::text::{LABEL_LIMIT, clean};
use crate::worker::Event;

/// How long a one-shot scan listens, as in the Tk application.
pub(crate) const SCAN_SECONDS: u64 = 12;

/// The cap for a deck name on screen.
pub(crate) const DECK_LABEL_LIMIT: usize = 120;

/// What the user is told when the network stays silent.
pub(crate) const FIREWALL_HINT: &str = "No LINK traffic yet. Check the cable and switch, or allow Prolink Desktop in the system firewall if you dismissed its prompt.";

/// How long without a discovery datagram before the hint is shown.
const FIREWALL_AFTER: Duration = Duration::from_secs(15);

/// How often the adapter is compared with the system's current list.
const WATCH_PERIOD: Duration = Duration::from_secs(5);

/// How often a changed deck list is pushed to the UI.
const DECKS_PERIOD: Duration = Duration::from_secs(1);

/// One device on the network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeckRow {
    /// The number it holds.
    pub(crate) number: u8,
    /// Its announced name, cleaned.
    pub(crate) name: String,
    /// Where it is.
    pub(crate) address: Ipv4Addr,
    /// The kind of device, including the CDJ-3000 or CDJ-3000X when identified.
    pub(crate) kind: &'static str,
    /// Whether it announced recently.
    pub(crate) online: bool,
}

/// The live beat state of one device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DeckTile {
    /// The device number.
    pub(crate) number: u8,
    /// The tempo playing now, only while it beats.
    pub(crate) bpm: Option<f64>,
    /// 1-4, only while it beats.
    pub(crate) beat_in_bar: Option<u8>,
    /// Whether beats are arriving; `false` is shown as "quiet".
    pub(crate) beating: bool,
}

impl DeckTile {
    /// A tile for a device that is not beating.
    pub(crate) const fn quiet(number: u8) -> Self {
        Self {
            number,
            bpm: None,
            beat_in_bar: None,
            beating: false,
        }
    }
}

/// What the listener says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ListenStatus {
    /// Listening for decks and beats.
    Listening,
    /// Nothing has been heard yet; the hint says what to check.
    Quiet {
        /// What to check.
        hint: &'static str,
    },
    /// Beat listening failed; the deck list still works where it can.
    Fallback {
        /// Why.
        reason: String,
    },
    /// Listening could not start at all, or a scan failed: nothing is running.
    Failed {
        /// Why.
        reason: String,
    },
    /// The adapter vanished or changed address; listening stopped.
    AdapterChanged,
    /// Stopped on request.
    Stopped,
}

/// A deck name, safe to draw.
pub(crate) fn deck_label(raw: &str) -> String {
    clean(raw, DECK_LABEL_LIMIT)
}

/// What a device calls itself, in words a DJ knows.
fn kind_label(device: &Device) -> &'static str {
    match device.kind {
        DeviceKind::MIXER => "Mixer",
        DeviceKind::CDJ if device.xdj_player_model().is_some() => "XDJ",
        DeviceKind::CDJ => "CDJ",
        DeviceKind::REKORDBOX_OR_CDJ3000 => device.cdj_3000_model().unwrap_or("rekordbox"),
        DeviceKind::CDJ3000_HELLO => "CDJ-3000",
        _ => "Device",
    }
}

/// A discovery table entry as a list row.
fn row_from(device: &Device) -> DeckRow {
    DeckRow {
        number: device.number.get(),
        name: deck_label(&device.name.as_str()),
        address: device.ip,
        kind: kind_label(device),
        online: !device.offline,
    }
}

/// The tile for a player's current state. BPM and bar position are shown only
/// while beats are arriving: a stopped deck is "quiet", not wrong.
pub(crate) fn tile_from_state(state: &PlayerState) -> DeckTile {
    let beating = state.is_beating();
    DeckTile {
        number: state.device.get(),
        bpm: state.effective_bpm().filter(|_| beating),
        beat_in_bar: state
            .beat_in_bar()
            .map(prolink::BeatInBar::get)
            .filter(|_| beating),
        beating,
    }
}

/// The tile change a monitor event implies, if any.
pub(crate) fn tile_for_event(event: &MonitorEvent) -> Option<DeckTile> {
    match event {
        MonitorEvent::Beat(state) | MonitorEvent::Status(state) => Some(tile_from_state(state)),
        MonitorEvent::Stopped(number) | MonitorEvent::Gone(number) => {
            Some(DeckTile::quiet(number.get()))
        }
        MonitorEvent::TempoMaster(_) | MonitorEvent::MasterRequested(_) => None,
    }
}

/// Whether `current` is still among the system's adapters at the same address.
fn adapter_unchanged(current: &Interface, listed: &[Interface]) -> bool {
    listed
        .iter()
        .any(|other| other.name == current.name && other.ip == current.ip)
}

/// Listen for `seconds` and return every device heard. Transmits nothing.
pub(crate) async fn scan(interface: Interface, seconds: u64) -> Result<Vec<DeckRow>> {
    let devices = discovery::scan(interface, Duration::from_secs(seconds)).await?;
    Ok(devices.iter().map(row_from).collect())
}

/// The system's current eligible adapters, always under the strict policy.
fn list_adapters() -> Result<Vec<Interface>> {
    adapters::eligible(Policy::StrictWired)
}

/// Wait for the next message on an optional channel; forever when there is
/// none, so a `select!` arm for a missing listener simply never fires.
async fn next<T: Clone>(
    rx: &mut Option<broadcast::Receiver<T>>,
) -> std::result::Result<T, RecvError> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

/// Listen on `interface` until `stop` is cancelled or the adapter changes,
/// reporting through `emit`. Transmits nothing.
pub(crate) async fn monitor<E>(interface: Interface, emit: E, stop: CancellationToken)
where
    E: Fn(Event) + Send + Sync,
{
    watch(interface, emit, stop, list_adapters, WATCH_PERIOD).await;
}

/// [`monitor`] with the adapter source and watch period injectable.
#[allow(
    clippy::needless_pass_by_value,
    clippy::too_many_lines,
    reason = "the select loop owns everything it watches for the whole session"
)]
async fn watch<E>(
    interface: Interface,
    emit: E,
    stop: CancellationToken,
    list: fn() -> Result<Vec<Interface>>,
    period: Duration,
) where
    E: Fn(Event) + Send + Sync,
{
    let discovery = match Discovery::start(interface.clone()).await {
        Ok(discovery) => discovery,
        Err(error) => {
            let reason = clean(&format!("cannot listen for decks: {error}"), LABEL_LIMIT);
            emit(Event::Listen(ListenStatus::Failed { reason }));
            return;
        }
    };
    // The beat socket is the part that can fail on its own (a busy port, a
    // denied bind). The deck list does not need it, so keep going without.
    let beat_monitor = match Monitor::start(interface.clone()).await {
        Ok(monitor) => {
            emit(Event::Listen(ListenStatus::Listening));
            Some(monitor)
        }
        Err(error) => {
            let reason = clean(&format!("cannot listen for beats: {error}"), LABEL_LIMIT);
            emit(Event::Listen(ListenStatus::Fallback { reason }));
            None
        }
    };
    let mut beats = beat_monitor.as_ref().map(Monitor::subscribe);
    let mut announcements = Some(discovery.announcements());

    let mut adapter_timer = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    let mut decks_timer = tokio::time::interval(DECKS_PERIOD);
    decks_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let firewall = tokio::time::sleep(FIREWALL_AFTER);
    tokio::pin!(firewall);
    let (mut heard, mut hinted) = (false, false);
    let mut beats_reported = beat_monitor.is_none();
    let mut last_rows: Vec<DeckRow> = Vec::new();

    loop {
        tokio::select! {
            // The worker reports the stop itself, so it is ordered before
            // anything a replacement session says.
            () = stop.cancelled() => return,
            _ = adapter_timer.tick() => {
                // The beat socket is retried for as long as the monitor lives;
                // `beats_alive` turns false when it keeps failing (or the task
                // ends), which would otherwise look like a quiet network.
                if !beats_reported
                    && beat_monitor.as_ref().is_some_and(|monitor| !monitor.beats_alive())
                {
                    beats_reported = true;
                    emit(Event::Listen(ListenStatus::Fallback {
                        reason: "the beat socket stopped".to_owned(),
                    }));
                }
                // Listing interfaces is a blocking system call. A failed
                // listing proves nothing, so only a clean answer that lacks
                // our adapter ends the session: never a re-route.
                if let Ok(Ok(listed)) = tokio::task::spawn_blocking(list).await
                    && !adapter_unchanged(&interface, &listed)
                {
                    emit(Event::Listen(ListenStatus::AdapterChanged));
                    return;
                }
            }
            _ = decks_timer.tick() => {
                let rows: Vec<DeckRow> = discovery.devices().iter().map(row_from).collect();
                if rows != last_rows {
                    emit(Event::Decks(rows.clone()));
                    last_rows = rows;
                }
            }
            received = next(&mut beats) => match received {
                Ok(event) => {
                    if let Some(tile) = tile_for_event(&event) {
                        emit(Event::Tile(tile));
                    }
                }
                // The next beat carries the whole picture again.
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => beats = None,
            },
            received = next(&mut announcements) => match received {
                Ok(_) | Err(RecvError::Lagged(_)) => {
                    heard = true;
                    if hinted {
                        hinted = false;
                        emit(Event::Listen(ListenStatus::Listening));
                    }
                }
                Err(RecvError::Closed) => announcements = None,
            },
            () = &mut firewall, if !heard && !hinted => {
                hinted = true;
                emit(Event::Listen(ListenStatus::Quiet { hint: FIREWALL_HINT }));
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::default_trait_access
    )]
    use std::sync::mpsc;

    use prolink::monitor::BeatObservation;
    use prolink::{Beat, BeatInBar, DeviceName, DeviceNumber, MacAddress, Pitch};

    use super::*;

    fn number(raw: u8) -> DeviceNumber {
        DeviceNumber::new(raw).unwrap()
    }

    /// A player state with a beat at 145.00 BPM, fader centred.
    fn playing(device: u8, position: u8, age: Duration) -> PlayerState {
        PlayerState {
            device: number(device),
            name: DeviceName::new("CDJ-2000nexus"),
            beat: Some(BeatObservation {
                beat: Beat {
                    name: DeviceName::new("CDJ-2000nexus"),
                    device: number(device),
                    timings: Default::default(),
                    pitch: Pitch::UNITY,
                    bpm_centi: 14500,
                    beat_in_bar: BeatInBar::new(position),
                    scratching: false,
                },
                age,
            }),
            status: None,
        }
    }

    fn loopback() -> Interface {
        Interface {
            name: if cfg!(target_os = "linux") {
                "lo"
            } else {
                "lo0"
            }
            .to_owned(),
            index: 1,
            ip: Ipv4Addr::LOCALHOST,
            netmask: Ipv4Addr::new(255, 0, 0, 0),
            mac: MacAddress([0; 6]),
        }
    }

    #[test]
    fn tile_from_beat_event() {
        let event = MonitorEvent::Beat(Box::new(playing(2, 3, Duration::ZERO)));
        let tile = tile_for_event(&event).unwrap();
        assert_eq!(tile.number, 2);
        assert!(
            (tile.bpm.unwrap() - 145.0).abs() < 1e-9,
            "bpm {:?}",
            tile.bpm
        );
        assert_eq!(tile.beat_in_bar, Some(3));
        assert!(tile.beating);
    }

    #[test]
    fn stopped_event_marks_the_tile_quiet() {
        let stopped = tile_for_event(&MonitorEvent::Stopped(number(2))).unwrap();
        assert_eq!(stopped, DeckTile::quiet(2));
        // A stale beat observation is also quiet, with no tempo shown.
        let stale = playing(2, 3, Duration::from_secs(10));
        assert_eq!(tile_from_state(&stale), DeckTile::quiet(2));
    }

    fn peer_named(name: &str, kind: DeviceKind, generation: u8) -> Device {
        let now = std::time::Instant::now();
        Device {
            mac: MacAddress([0; 6]),
            ip: Ipv4Addr::LOCALHOST,
            name: DeviceName::new(name),
            number: number(1),
            kind,
            peer_count: 3,
            generation,
            first_seen: now,
            last_seen: now,
            keep_alives: 1,
            offline: false,
        }
    }

    #[test]
    fn xdj_player_labels_require_a_known_model_and_player_identity() {
        for model in ["XDJ-700", "XDJ-1000", "XDJ-1000MK2"] {
            let mut peer = peer_named(model, DeviceKind::CDJ, 0);
            assert_eq!(row_from(&peer).name, model);
            assert_eq!(row_from(&peer).kind, "XDJ");
            for id in [5, 6, 17] {
                peer.number = number(id);
                assert_eq!(row_from(&peer).kind, "CDJ");
            }
            assert_eq!(
                row_from(&peer_named(model, DeviceKind::MIXER, 0)).kind,
                "Mixer"
            );
        }
        for name in ["XDJ-1000MK2X", "CDJ-2000nexus"] {
            assert_eq!(row_from(&peer_named(name, DeviceKind::CDJ, 0)).kind, "CDJ");
        }
    }

    #[test]
    fn cdj_3000x_and_rekordbox_share_a_kind_but_get_different_labels() {
        let mut peer = peer_named("CDJ-3000X", DeviceKind::REKORDBOX_OR_CDJ3000, 0xe4);
        assert_eq!(row_from(&peer).kind, "CDJ-3000X");
        peer.name = DeviceName::new("rekordbox");
        assert_eq!(row_from(&peer).kind, "rekordbox");
        peer.number = number(17);
        peer.generation = 8;
        assert_eq!(row_from(&peer).kind, "rekordbox");
        peer.name = DeviceName::new("CDJ-3000");
        peer.number = number(6);
        peer.generation = 0x64;
        assert_eq!(row_from(&peer).kind, "CDJ-3000");
    }

    #[test]
    fn deck_label_is_cleaned() {
        let raw = format!("\u{1b}[31mdeck{}\u{202e}", "x".repeat(200));
        let label = deck_label(&raw);
        assert!(
            !label.is_empty(),
            "a hostile name must not clean to nothing"
        );
        // The cap is applied before the trim removes the leading blank.
        let count = label.chars().count();
        assert!(
            (DECK_LABEL_LIMIT - 1..=DECK_LABEL_LIMIT).contains(&count),
            "length {count}"
        );
        assert!(!label.chars().any(char::is_control), "control survived");
        assert!(!label.contains('\u{202e}'), "bidi override survived");
        // The escape byte became a space and was trimmed; the text survives.
        assert!(label.starts_with("[31mdeck"), "content lost: {label:?}");
    }

    #[test]
    fn adapter_comparison_notices_a_new_address() {
        let current = loopback();
        let mut moved = current.clone();
        moved.ip = Ipv4Addr::new(169, 254, 1, 2);
        assert!(adapter_unchanged(&current, std::slice::from_ref(&current)));
        assert!(!adapter_unchanged(&current, &[moved]));
        assert!(!adapter_unchanged(&current, &[]));
    }

    #[allow(clippy::unnecessary_wraps, reason = "must match the `list` signature")]
    fn moved_adapters() -> Result<Vec<Interface>> {
        let mut moved = loopback();
        moved.ip = Ipv4Addr::new(169, 254, 9, 9);
        Ok(vec![moved])
    }

    /// The network tests bind the same UDP ports; run them one at a time
    /// (the real-helper share test takes it too).
    pub(crate) static PORTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// A test that cannot exercise its path here is skipped, except on the
    /// Linux CI runners, where it must run.
    fn skip(why: &str) {
        assert!(
            !(cfg!(target_os = "linux") && std::env::var_os("CI").is_some()),
            "must not be skipped on Linux CI: {why}"
        );
        eprintln!("skipped: {why}");
    }

    fn collect(rx: &mpsc::Receiver<Event>) -> Vec<Event> {
        rx.try_iter().collect()
    }

    fn discovery_failed(events: &[Event]) -> bool {
        matches!(
            events.first(),
            Some(Event::Listen(ListenStatus::Failed { .. }))
        )
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn adapter_change_stops_without_rerouting() {
        let _ports = PORTS.lock().await;
        let (tx, rx) = mpsc::channel();
        let emit = move |event| {
            let _ = tx.send(event);
        };
        let stop = CancellationToken::new();
        let mut task = tokio::spawn(watch(
            loopback(),
            emit,
            stop.clone(),
            moved_adapters,
            Duration::from_millis(50),
        ));
        // Returning is the point: it stops by itself, without being asked.
        let returned = tokio::time::timeout(Duration::from_secs(10), &mut task)
            .await
            .is_ok();
        // Either way its sockets are released before PORTS is.
        shut_down(&stop, task).await;
        assert!(
            returned,
            "the watcher kept running after the adapter changed"
        );
        let events = collect(&rx);
        if discovery_failed(&events) {
            skip("cannot bind UDP 50000 on loopback here");
            return;
        }
        assert!(
            matches!(
                events.last(),
                Some(Event::Listen(ListenStatus::AdapterChanged))
            ),
            "the last event must be AdapterChanged, got {events:?}"
        );
        let before = events.len().saturating_sub(1);
        assert!(
            events.iter().take(before).all(|event| matches!(
                event,
                Event::Listen(ListenStatus::Listening | ListenStatus::Fallback { .. })
            )),
            "only Listening or Fallback may precede it, got {events:?}"
        );
    }

    /// Stop a spawned [`monitor`] and wait until it has ended, so its sockets
    /// are released while the caller still holds [`PORTS`]: the next test
    /// must not find a lingering listener on 50000/50001 (on Windows a stale
    /// socket sharing the port can take the datagrams meant for another).
    async fn shut_down(stop: &CancellationToken, mut task: tokio::task::JoinHandle<()>) {
        stop.cancel();
        // A handle already awaited to completion must not be polled again.
        if !task.is_finished()
            && tokio::time::timeout(Duration::from_secs(5), &mut task)
                .await
                .is_err()
        {
            task.abort();
            let _ = task.await;
        }
        // Discovery and Monitor abort their own tasks when dropped; let the
        // runtime run those aborts, which close the sockets.
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn discovery_bind_failure_returns_ui_to_idle() {
        let _ports = PORTS.lock().await;
        // Hold 50000 without sharing, as another program might.
        // Sockets of the previous test may take a moment to be released.
        let mut holder = None;
        for _ in 0..100 {
            holder = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 50000)).ok();
            if holder.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let Some(holder) = holder else {
            skip("cannot take UDP 50000 exclusively");
            return;
        };
        let (tx, rx) = mpsc::channel();
        let emit = move |event| {
            let _ = tx.send(event);
        };
        let stop = CancellationToken::new();
        let mut task = tokio::spawn(monitor(loopback(), emit, stop.clone()));
        let finished = tokio::time::timeout(Duration::from_secs(3), &mut task).await;
        // Whatever happened, the monitor is gone before the port is let go.
        shut_down(&stop, task).await;
        drop(holder);
        let events = collect(&rx);
        if finished.is_err() {
            skip("this platform lets Discovery share a held port");
            return;
        }
        assert!(
            matches!(
                events.last(),
                Some(Event::Listen(ListenStatus::Failed { .. }))
            ),
            "the last event must be terminal Failed, got {events:?}"
        );
    }

    /// A socket that shares a Pro DJ Link port, to see what else is sent to it.
    fn sniffer(port: u16) -> std::io::Result<std::net::UdpSocket> {
        use socket2::{Domain, Protocol, Socket, Type};
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        socket.set_reuse_address(true)?;
        #[cfg(unix)]
        socket.set_reuse_port(true)?;
        socket.set_nonblocking(true)?;
        socket.bind(&std::net::SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)).into())?;
        Ok(socket.into())
    }

    const CANARY: &[u8] = b"canary";

    /// Every datagram waiting on `socket`, without blocking.
    fn drain(socket: &std::net::UdpSocket) -> Vec<Vec<u8>> {
        let mut buffer = [0u8; 2048];
        let mut received = Vec::new();
        while let Ok((length, _)) = socket.recv_from(&mut buffer) {
            received.push(buffer.get(..length).unwrap_or(&buffer).to_vec());
        }
        received
    }

    /// Send the canary to `port` until `socket` hears it: up to ten tries,
    /// 100 ms apart, since a socket of an earlier test may still be closing
    /// and take the first ones.
    async fn hears_canary(
        canary: &std::net::UdpSocket,
        socket: &std::net::UdpSocket,
        port: u16,
    ) -> bool {
        for _ in 0..10 {
            canary.send_to(CANARY, (Ipv4Addr::LOCALHOST, port)).unwrap();
            for _ in 0..5 {
                tokio::time::sleep(Duration::from_millis(20)).await;
                if drain(socket).iter().any(|payload| payload == CANARY) {
                    return true;
                }
            }
        }
        false
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn listen_path_never_sends() {
        let _ports = PORTS.lock().await;
        let (Ok(on_50000), Ok(on_50001)) = (sniffer(50000), sniffer(50001)) else {
            skip("cannot share UDP 50000/50001 on this runner");
            return;
        };
        // Prove the sniffers hear a datagram at all, so silence means something.
        let canary = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        for (port, socket) in [(50000, &on_50000), (50001, &on_50001)] {
            assert!(
                hears_canary(&canary, socket, port).await,
                "sniffer on {port} is deaf"
            );
        }
        // Late copies of the canary are not the monitor's.
        tokio::time::sleep(Duration::from_millis(100)).await;
        drain(&on_50000);
        drain(&on_50001);
        let (tx, rx) = mpsc::channel();
        let emit = move |event| {
            let _ = tx.send(event);
        };
        let stop = CancellationToken::new();
        let task = tokio::spawn(monitor(loopback(), emit, stop.clone()));
        tokio::time::sleep(Duration::from_secs(1)).await;
        shut_down(&stop, task).await;
        let events = collect(&rx);
        if discovery_failed(&events) {
            skip("cannot bind UDP 50000 on loopback here");
            return;
        }
        for (port, socket) in [(50000, &on_50000), (50001, &on_50001)] {
            let sent: Vec<Vec<u8>> = drain(socket)
                .into_iter()
                .filter(|payload| payload != CANARY)
                .collect();
            assert!(
                sent.is_empty(),
                "datagrams reached the sniffer on {port}: {sent:?}"
            );
        }
    }
}
