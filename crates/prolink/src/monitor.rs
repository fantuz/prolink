// SPDX-License-Identifier: GPL-3.0-only

//! What is playing, at what tempo, where in the bar — and who is master.
//!
//! Two ports answer that question and neither answers all of it.
//!
//! **UDP 50001** is broadcast. Beat packets arrive *on* the beat, so a passive
//! listener that has announced nothing still sees every playing deck's tempo,
//! its pitch fader and its position in the bar. [`Monitor::start`] is that, and
//! it transmits nothing.
//!
//! **UDP 50002** is unicast to peers that have announced themselves and to
//! nobody else (F21). It carries the loaded track, the play state and — at byte
//! `0x9e` — **who holds tempo master**, which is published there and nowhere
//! else. A device that never announces can therefore never know who the master
//! is, however long it listens. [`Monitor::with_status`] takes a
//! [`VirtualCdj`] by reference for exactly that reason: the requirement is in
//! the signature rather than in a comment somebody has to read.
//!
//! # Interpolating phase
//!
//! A beat packet is an event, not a report: its arrival *is* the deck saying "I
//! am starting a beat now". So phase is `elapsed_since_the_packet /
//! beat_interval`, clamped rather than wrapped, and re-anchored by the next
//! arrival. The interval comes from the **effective** tempo — the track's BPM
//! with the pitch fader applied — because the packet's own millisecond fields
//! are quoted as if the fader were centred (see [`prolink_proto::beat`]).
//!
//! Clamped, not wrapped, because a deck that has stopped should sit at the end
//! of its beat rather than spin: a wrapped estimate looks alive, and looking
//! alive is the one thing a stopped deck must not do.
//!
//! After [`BEAT_STALE_AFTER`] — three beats at 60 BPM, and seven at 145 — the
//! phase is not merely old, it is meaningless, and [`BeatObservation::beat_phase`]
//! returns `None`. The last tempo is still readable, because "it was playing at
//! 128 and stopped" is more useful than an empty row.
//!
//! Silence is evidence, but only about a CDJ. A nexus deck sends beat packets
//! only while playing and only for a rekordbox-analysed track: in this
//! project's corpus not one status packet reporting "nothing loaded" had a beat
//! from the same deck in the preceding second. A **mixer** sends them
//! continuously as a backup metronome, so no such inference holds for one.
//!
//! # Mixers, on-air and the playhead — from the literature
//!
//! No DJM and no CDJ-3000 is in this project's captures, so three things are
//! modelled from Deep Symmetry's analysis alone and are untested against
//! hardware: a mixer's status (`0x29`, [`MixerStatus`]), which carries its
//! master flag; a mixer's channels-on-air packet ([`ChannelsOnAir`]); and a
//! CDJ-3000's absolute position packet ([`AbsolutePosition`]). They feed
//! [`Monitor::tempo_master`] (a mixer can hold master, and its beats keep the
//! claim fresh), [`Monitor::on_air`] and [`Monitor::position`]. None of them
//! changes what this crate transmits.
//!
//! # One socket per port, and who else wants them
//!
//! [`Monitor::with_status`] binds UDP 50002, and a [`VirtualCdj`] built with
//! `emit_status` set binds it too, to answer media queries. Both sockets set
//! `SO_REUSEPORT`, so both binds succeed — but a **unicast** datagram is
//! delivered to only one of them: macOS gives it to the socket bound first,
//! Linux hashes. So a monitor and a serving virtual CDJ cannot both read status.
//!
//! That is not the constraint it looks like. What makes peers unicast their
//! status to us is the *keep-alive*, not our own status stream, so a virtual CDJ
//! configured with `emit_status: false` announces, receives everything, and
//! leaves 50002 free for the monitor. Emitting status is needed only to be
//! browsed. `prolink status --announce` does exactly that.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use prolink_proto::beat::{self, AbsolutePosition, Beat, BeatInBar, ChannelsOnAir, Pitch};
use prolink_proto::status::{self, CdjStatus, MixerStatus, StatusFlags};
use prolink_proto::{BEAT_PORT, DeviceName, DeviceNumber, STATUS_PORT, Slot};
use tokio::net::UdpSocket;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tracing::{debug, trace, warn};

use crate::Result;
use crate::interface::Interface;
use crate::socket::{self, MAX_DATAGRAM};
use crate::virtual_cdj::VirtualCdj;

/// How many events a slow subscriber may fall behind before it starts missing
/// them.
///
/// Generous: four playing decks produce about sixteen beats a second between
/// them, so this is a minute of slack rather than the seconds device churn
/// needs.
const EVENT_CAPACITY: usize = 1024;

/// A device that has sent no beat packet for this long has stopped, and its
/// phase is stale rather than merely old.
///
/// Three beats at 60 BPM, so even an unusually slow track keeps its phase alive
/// between packets; at the 145 BPM common in this corpus it is seven beats.
/// Deliberately generous — a phase reported a beat late is wrong in a way a DJ
/// notices, and a deck declared stopped a beat early is wrong in a way that
/// makes the display flicker.
pub const BEAT_STALE_AFTER: Duration = Duration::from_secs(3);

/// A loss of unicast status does not stop broadcast beats. After this grace
/// period (about fifteen expected status updates), track, transport, sync and
/// tempo-master observations are unknown, even on a deck still sending beats.
pub const STATUS_STALE_AFTER: Duration = Duration::from_secs(3);

/// A device that has said nothing on either port for this long is dropped.
///
/// Long enough to outlast a nudged cable or a switch reconverging, which the
/// device table treats the same way.
pub const FORGET_AFTER: Duration = Duration::from_secs(30);

/// A CDJ-3000's absolute position older than this is not reported.
///
/// The packet comes every 30 ms while a track is loaded, playing or not
/// (literature only), so a second without one means the track was unloaded,
/// the deck went away, or it is not a CDJ-3000 after all.
pub const POSITION_STALE_AFTER: Duration = Duration::from_secs(1);

/// The device number a DJM announces as, `0x21` (33): a master at or above it
/// is treated as a mixer, whose beats keep its mastership fresh.
const MIXER_NUMBER_MIN: u8 = 0x21;

/// How often staleness is noticed.
///
/// Fast enough that a stopped deck is reported within a fifth of a beat at any
/// plausible tempo.
const REAP_INTERVAL: Duration = Duration::from_millis(250);

/// Consecutive failed receives on the beat socket, with no datagram in between,
/// after which [`Monitor::beats_alive`] reports the listener as down. The
/// socket is retried with a growing backoff (20, 40, 80 ms…), so three in a row
/// is a socket that has stopped working, not a hiccup.
const BEATS_DOWN_AFTER: u32 = 3;

// -- what a player is doing -----------------------------------------------

/// Byte `0x7b` of a status packet: what the platter is doing.
///
/// A newtype rather than an enum because a firmware or a model we have not seen
/// may use a value we have not seen, and a decoder that refused it would lose
/// the tempo and the master flag in the same packet.
///
/// Ten of the twelve documented values appear in this project's corpus. The two
/// that do not are marked below.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlayState(pub u8);

impl PlayState {
    /// Nothing loaded.
    pub const NO_TRACK: Self = Self(0x00);
    /// A track is being loaded.
    pub const LOADING: Self = Self(0x02);
    /// Playing.
    pub const PLAYING: Self = Self(0x03);
    /// Playing inside a loop.
    pub const LOOPING: Self = Self(0x04);
    /// Paused, platter stopped.
    pub const PAUSED: Self = Self(0x05);
    /// Stopped at the cue point.
    pub const CUED: Self = Self(0x06);
    /// Playing from the cue point while the cue button is held.
    pub const CUE_PLAY: Self = Self(0x07);
    /// Scrubbing from the cue point. *Documented; never observed here.*
    pub const CUE_SCRATCH: Self = Self(0x08);
    /// Searching through the track.
    pub const SEARCHING: Self = Self(0x09);
    /// The CD has spun down. Observed only with nothing loaded.
    pub const SPUN_DOWN: Self = Self(0x0e);
    /// The end of the track has been reached. *Documented; never observed
    /// here.*
    pub const END_OF_TRACK: Self = Self(0x11);
    /// The emergency loop: the medium went away mid-play and the deck is
    /// looping what it has buffered.
    ///
    /// Confirmed rather than assumed — the 189 packets carrying this value all
    /// came from a deck whose slots had both just gone empty while a rekordbox
    /// track was loaded, and all set the emergency flag at byte `0xba`.
    pub const EMERGENCY_LOOP: Self = Self(0x12);

    /// A name for a display, or `None` for a value we have never seen.
    pub fn name(self) -> Option<&'static str> {
        Some(match self {
            Self::NO_TRACK => "no track",
            Self::LOADING => "loading",
            Self::PLAYING => "playing",
            Self::LOOPING => "looping",
            Self::PAUSED => "paused",
            Self::CUED => "cued",
            Self::CUE_PLAY => "cue play",
            Self::CUE_SCRATCH => "cue scratch",
            Self::SEARCHING => "searching",
            Self::SPUN_DOWN => "spun down",
            Self::END_OF_TRACK => "end of track",
            Self::EMERGENCY_LOOP => "emergency loop",
            _ => return None,
        })
    }

    /// Whether audio is coming out of this deck.
    ///
    /// The emergency loop counts, because it is audible — but note that it is
    /// the one playing state that produced **no** beat packets in this corpus,
    /// the medium having gone away. So "playing" and "sending beats" are two
    /// facts, not one.
    pub fn is_playing(self) -> bool {
        matches!(
            self,
            Self::PLAYING | Self::LOOPING | Self::CUE_PLAY | Self::EMERGENCY_LOOP
        )
    }
}

impl fmt::Debug for PlayState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => f.write_str(name),
            None => write!(f, "PlayState({:#04x})", self.0),
        }
    }
}

impl fmt::Display for PlayState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => f.write_str(name),
            None => write!(f, "{:#04x}", self.0),
        }
    }
}

/// Byte `0x2a` of a status packet: what kind of thing is loaded.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct TrackKind(pub u8);

impl TrackKind {
    /// Nothing.
    pub const NONE: Self = Self(0x00);
    /// A rekordbox-analysed track — the only kind with a beat grid, and so the
    /// only kind a deck sends beat packets for.
    pub const REKORDBOX: Self = Self(0x01);
    /// A file on the medium that rekordbox has not analysed.
    pub const UNANALYSED: Self = Self(0x02);
    /// A track on an audio CD.
    pub const AUDIO_CD: Self = Self(0x05);
    /// A track from a streaming service.
    pub const STREAMING: Self = Self(0x06);

    /// A name for a display, or `None` for a value we have never seen.
    pub fn name(self) -> Option<&'static str> {
        Some(match self {
            Self::NONE => "none",
            Self::REKORDBOX => "rekordbox",
            Self::UNANALYSED => "unanalysed",
            Self::AUDIO_CD => "audio cd",
            Self::STREAMING => "streaming",
            _ => return None,
        })
    }
}

impl fmt::Debug for TrackKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => f.write_str(name),
            None => write!(f, "TrackKind({:#04x})", self.0),
        }
    }
}

impl fmt::Display for TrackKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// What a player has loaded, and where it came from.
///
/// A track is identified by *whose* slot it came from as well as by its id: two
/// decks playing row 182 of two different sticks are playing two different
/// tracks, and a metadata lookup addressed to the wrong player returns
/// somebody else's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadedTrack {
    /// The player whose medium the track came from — its own number when it is
    /// playing from its own slot.
    pub source_player: DeviceNumber,
    /// Which of that player's slots.
    pub slot: Slot,
    /// The rekordbox row id, or the track number on an audio CD.
    pub id: u32,
    /// What kind of thing it is.
    pub kind: TrackKind,
}

/// The fields of a status packet this crate models.
///
/// Everything here comes from UDP 50002 and is therefore unavailable without a
/// [`VirtualCdj`] announcing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerStatus {
    /// What the platter is doing.
    pub play_state: PlayState,
    /// What is loaded, or `None` when nothing is.
    pub track: Option<LoadedTrack>,
    /// The track's own tempo in hundredths of a BPM, before the pitch fader.
    ///
    /// `None` when the deck has no track, rather than the `0xffff` the wire
    /// carries there — which reads as 655.35 BPM (F49).
    pub bpm_centi: Option<u16>,
    /// The pitch fader as a multiplier, from `0x8c`.
    ///
    /// While [`Self::is_synced`] this is not the DJ's fader position: the deck
    /// slews it to hold its effective tempo equal to the master's.
    pub pitch: Option<Pitch>,
    /// Whether this player holds tempo master, from byte `0x9e`.
    ///
    /// **The only place mastership is published.** Byte `0x9e` and flag bit 5
    /// of byte `0x89` agreed in 46 011 of the 46 012 status packets in this
    /// corpus; the byte is used because it distinguishes a master on a
    /// rekordbox track (`1`) from one with no usable tempo (`2`).
    pub is_tempo_master: bool,
    /// Whether SYNC is lit on this deck, from flag bit 4 of byte `0x89`.
    pub is_synced: bool,
    /// Whether the deck is producing sound, from flag bit 6 of byte `0x89`
    /// or inferred from transport and motion on a pre-nexus player.
    ///
    /// Not a restatement of [`Self::play_state`]: 289 of the 8 859 captured
    /// packets with play state `Playing` have this bit clear (F50).
    pub is_playing: bool,
    /// The device this master is handing mastership to, mid-handoff.
    ///
    /// `None` except for the one or two packets between a
    /// [`prolink_proto::beat::MasterResponse`] and the old master dropping its
    /// claim — the window in which **both** decks report `is_tempo_master`.
    pub yielding_to: Option<DeviceNumber>,
    /// The beat the playhead is in, counting the track's first beat as 1, from
    /// bytes `0xa0`–`0xa3`. `0` is the lead-in before it; `None` off the grid.
    ///
    /// **Kept current while the deck is paused**, which is what makes it worth
    /// having when beat packets already say where a playing deck is: they stop
    /// with the platter, and this goes on counting as the jog wheel moves the
    /// playhead. A paused deck in S10i, its playhead wound back, reports 225,
    /// 224, 223, 222 in consecutive packets.
    pub beat: Option<u32>,
    /// Which beat of the bar that is, 1–4, from byte `0xa6`.
    ///
    /// `None` off the grid, and also while searching, when a deck reports `0`
    /// here while [`Self::beat`] runs on.
    pub beat_in_bar: Option<BeatInBar>,
}

impl PlayerStatus {
    /// Where in the four-beat bar this status puts the playhead, `0.0` on the
    /// downbeat — **to the nearest beat below**. A status packet names the beat
    /// the playhead is in, not how far through it, so this is the start of
    /// that beat.
    ///
    /// What there is to draw for a deck that is not playing; see [`Self::beat`]
    /// for why it follows the jog wheel. While searching, byte `0xa6` is `0` and
    /// the bar is counted from the beat number instead, by the convention the
    /// beat grid itself uses: beat 1 is a downbeat. `None` off the grid.
    pub fn bar_position(&self) -> Option<f64> {
        let per_bar = BeatInBar::PER_BAR;
        let index = if let Some(in_bar) = self.beat_in_bar {
            in_bar.index()
        } else {
            let beat = self.beat?;
            let per_bar = u32::from(per_bar);
            // Beat 1 is index 0, and beat 0 -- the lead-in -- is the last beat
            // of the bar before it.
            u8::try_from((beat % per_bar + per_bar - 1) % per_bar).ok()?
        };
        Some(f64::from(index) / f64::from(per_bar))
    }

    /// This status with the playhead's position left out.
    ///
    /// What counts as a change worth an event. The position moves with every
    /// beat a playing deck plays, and an event per beat would bury the changes
    /// a subscriber is actually waiting for; it is read off the snapshot
    /// instead.
    fn without_position(self) -> Self {
        Self {
            beat: None,
            beat_in_bar: None,
            ..self
        }
    }

    /// The tempo actually playing: the track's tempo with the fader applied.
    ///
    /// `None` when either half is missing. Unlike
    /// [`BeatObservation::effective_bpm`] this is available while the deck is
    /// paused, because status packets keep flowing when beats do not.
    pub fn effective_bpm(&self) -> Option<f64> {
        let bpm = f64::from(self.bpm_centi?) / 100.0;
        Some(bpm * self.pitch?.multiplier())
    }
}

/// A beat packet and how long ago it landed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BeatObservation {
    /// The packet.
    pub beat: Beat,
    /// How long ago it arrived. Zero at the instant of the beat.
    pub age: Duration,
}

impl BeatObservation {
    /// Whether this observation is too old to place the player in its beat.
    ///
    /// See [`BEAT_STALE_AFTER`]. A stale observation still carries the last
    /// tempo, which is why it is kept rather than discarded.
    pub fn is_stale(self) -> bool {
        self.age > BEAT_STALE_AFTER
    }

    /// The tempo actually playing: the track's tempo with the pitch fader
    /// applied.
    pub fn effective_bpm(self) -> f64 {
        self.beat.effective_bpm()
    }

    /// Where in the current beat the player is: `0.0` on the beat, approaching
    /// `1.0` before the next.
    ///
    /// `None` when the observation is stale, or when the packet carries no
    /// usable tempo to divide by. Clamped rather than wrapped — a player that
    /// has stopped sits at the end of its beat instead of spinning.
    pub fn beat_phase(self) -> Option<f64> {
        if self.is_stale() {
            return None;
        }
        let interval = self.beat.beat_interval()?.as_secs_f64();
        if interval <= 0.0 {
            return None;
        }
        Some((self.age.as_secs_f64() / interval).clamp(0.0, 1.0))
    }

    /// Where in the four-beat bar the player is: `0.0` on the downbeat.
    ///
    /// `None` when there is no phase, and also when the player is not on a
    /// rekordbox track — byte `0x5c` is then `0`, which means "no bar to be in"
    /// rather than "beat zero".
    pub fn bar_phase(self) -> Option<f64> {
        let position = self.beat.beat_in_bar?;
        let within = self.beat_phase()?;
        Some((f64::from(position.index()) + within) / f64::from(BeatInBar::PER_BAR))
    }
}

/// A status packet's modelled fields and how long ago it landed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusObservation {
    /// The fields.
    pub status: PlayerStatus,
    /// How long ago the packet arrived. A deck sends one every ~200 ms.
    pub age: Duration,
}

/// Everything both ports say about one device, as of one instant.
///
/// Keyed by device number, because that is the only identifier a beat packet
/// carries: there is no MAC and no address in it, and the number at `0x21` is
/// the same one at `0x5f`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerState {
    /// The number the device holds.
    pub device: DeviceNumber,
    /// The name it puts in its packets.
    pub name: DeviceName,
    /// The last beat packet. `None` until one arrives — which for a CDJ means
    /// it has not played a rekordbox track since we started listening.
    pub beat: Option<BeatObservation>,
    /// The last fresh status packet. `None` if status is unavailable or stale.
    pub status: Option<StatusObservation>,
}

impl PlayerState {
    /// The tempo actually playing, from the beat packet.
    ///
    /// `None` when no beat packet has arrived. A stale one still answers: a
    /// deck that stopped a minute ago stopped at *some* tempo, and reporting
    /// nothing would lose that.
    pub fn effective_bpm(&self) -> Option<f64> {
        self.beat.map(BeatObservation::effective_bpm)
    }

    /// Where in the current beat, `0.0`–`1.0`. `None` when stale or unknown.
    pub fn beat_phase(&self) -> Option<f64> {
        self.beat.and_then(BeatObservation::beat_phase)
    }

    /// Where in the bar, `0.0`–`1.0`. `None` when stale or off the grid.
    pub fn bar_phase(&self) -> Option<f64> {
        self.beat.and_then(BeatObservation::bar_phase)
    }

    /// Where in the bar the last status packet put the playhead, to the beat.
    ///
    /// The answer for a deck that is not playing, which [`Self::bar_phase`]
    /// has none for; see [`PlayerStatus::bar_position`]. `None` without status
    /// or off the grid.
    pub fn bar_position(&self) -> Option<f64> {
        self.status
            .and_then(|observed| observed.status.bar_position())
    }

    /// Which beat of the bar the last packet announced, 1–4.
    pub fn beat_in_bar(&self) -> Option<BeatInBar> {
        self.beat.and_then(|observed| observed.beat.beat_in_bar)
    }

    /// Whether this device holds tempo master.
    ///
    /// `None` — not `false` — when no status packet has been seen, because a
    /// listener that has not announced cannot tell "not master" from "cannot
    /// know" and must not report the first when it means the second.
    pub fn is_tempo_master(&self) -> Option<bool> {
        self.status.map(|observed| observed.status.is_tempo_master)
    }

    /// Whether SYNC is lit on this deck. `None` without status.
    pub fn is_synced(&self) -> Option<bool> {
        self.status.map(|observed| observed.status.is_synced)
    }

    /// The device this one is handing mastership to, if a handoff is in
    /// progress. Almost always `None`; see [`PlayerStatus::yielding_to`].
    pub fn yielding_to(&self) -> Option<DeviceNumber> {
        self.status.and_then(|observed| observed.status.yielding_to)
    }

    /// What the deck says it is doing. `None` without status.
    pub fn play_state(&self) -> Option<PlayState> {
        self.status.map(|observed| observed.status.play_state)
    }

    /// What is loaded. `None` without status, and also when nothing is loaded.
    pub fn track(&self) -> Option<LoadedTrack> {
        self.status.and_then(|observed| observed.status.track)
    }

    /// Whether this device is sending beats right now.
    ///
    /// For a nexus CDJ this is "playing a rekordbox track"; for a mixer it is
    /// always true, since a mixer is a metronome whatever the decks are doing.
    pub fn is_beating(&self) -> bool {
        self.beat.is_some_and(|observed| !observed.is_stale())
    }
}

/// Where a playhead position came from. See [`Monitor::position`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PositionSource {
    /// A CDJ-3000's absolute position packet (UDP 50001, kind `0x0b`): the
    /// deck's own playhead, to the millisecond, right through scratching,
    /// loops and reverse play. **Literature-only decode** — see
    /// [`AbsolutePosition`].
    ///
    /// The only source for now. Older decks send no such packet; deriving
    /// their position from the beat number and the track's beat grid (ANLZ
    /// `PQTZ`) is not done here yet, and would be a second variant.
    PrecisePacket,
}

/// Something changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MonitorEvent {
    /// A device started a beat. One per packet, so about four a second per
    /// playing deck.
    Beat(Box<PlayerState>),
    /// A device's status changed, expired, or recovered. The state carries
    /// no status after expiry. Repeats of an unchanged, fresh status are not
    /// events.
    ///
    /// Also sent when only the device's on-air state changed — its own
    /// on-air flag, or a mixer's channels-on-air packet — which the state does
    /// not carry: read it with [`Monitor::on_air`].
    Status(Box<PlayerState>),
    /// Tempo master moved, or was lost.
    TempoMaster(Option<DeviceNumber>),
    /// A device pressed MASTER and is asking the holder to hand over.
    ///
    /// Addressed to whoever holds it, so receiving one means **we** hold it and
    /// are expected to answer with a [`prolink_proto::beat::MasterResponse`]
    /// and stand down. A deck that ignores it keeps claiming mastership the
    /// rest of the network has already moved on from.
    MasterRequested(DeviceNumber),
    /// A device stopped sending beats: it has stopped playing.
    Stopped(DeviceNumber),
    /// A device said nothing on either port for [`FORGET_AFTER`].
    Gone(DeviceNumber),
}

impl MonitorEvent {
    /// The device this event is about, where it is about one.
    pub fn device(&self) -> Option<DeviceNumber> {
        match self {
            Self::Beat(state) | Self::Status(state) => Some(state.device),
            Self::Stopped(device) | Self::Gone(device) | Self::MasterRequested(device) => {
                Some(*device)
            }
            Self::TempoMaster(device) => *device,
        }
    }
}

// -- the table ------------------------------------------------------------

#[derive(Clone, Debug)]
struct Entry {
    name: DeviceName,
    beat: Option<(Beat, Instant)>,
    status: Option<(PlayerStatus, Instant)>,
    /// Kept separately so an expired status-only player is not forgotten early.
    last_heard: Instant,
    /// Set while the device is beating, so that stopping is reported once
    /// rather than at every tick of the reaper.
    beating: bool,
    /// The on-air flag (bit `0x08` of byte `0x89`) of the status in
    /// [`Self::status`], kept beside it because [`PlayerStatus`] has no field
    /// for it. Meaningful only while that status is fresh.
    status_on_air: Option<bool>,
    /// The last CDJ-3000 absolute position packet.
    position: Option<(AbsolutePosition, Instant)>,
}

impl Entry {
    fn fresh_status(&self, now: Instant) -> Option<(PlayerStatus, Instant)> {
        self.status
            .filter(|(_, at)| now.saturating_duration_since(*at) <= STATUS_STALE_AFTER)
    }

    /// The deck's own on-air flag, while its status is fresh.
    fn fresh_on_air(&self, now: Instant) -> Option<bool> {
        self.fresh_status(now).and(self.status_on_air)
    }

    fn fresh_position(&self, now: Instant) -> Option<(AbsolutePosition, Duration)> {
        let (position, at) = self.position?;
        let age = now.saturating_duration_since(at);
        (age <= POSITION_STALE_AFTER).then_some((position, age))
    }

    fn snapshot(&self, device: DeviceNumber, now: Instant) -> PlayerState {
        PlayerState {
            device,
            name: self.name,
            beat: self.beat.map(|(beat, at)| BeatObservation {
                beat,
                age: now.saturating_duration_since(at),
            }),
            status: self
                .fresh_status(now)
                .map(|(status, at)| StatusObservation {
                    status,
                    age: now.saturating_duration_since(at),
                }),
        }
    }
}

/// Players keyed by device number, with the tempo master alongside.
#[derive(Debug, Default)]
struct PlayerTable {
    players: BTreeMap<DeviceNumber, Entry>,
    /// Timestamp of the status that established the claim or handoff — or,
    /// while a mixer holds it, of that mixer's latest beat or status.
    master: Option<(DeviceNumber, Instant)>,
    /// The last channels-on-air packet from a mixer.
    channels_on_air: Option<(ChannelsOnAir, Instant)>,
    /// Devices that have sent a mixer status or a channels-on-air packet.
    mixers: BTreeSet<DeviceNumber>,
}

impl PlayerTable {
    fn entry(&mut self, device: DeviceNumber, name: DeviceName, now: Instant) -> &mut Entry {
        let entry = self.players.entry(device).or_insert_with(|| Entry {
            name,
            beat: None,
            status: None,
            last_heard: now,
            beating: false,
            status_on_air: None,
            position: None,
        });
        entry.name = name;
        entry.last_heard = entry.last_heard.max(now);
        entry
    }

    fn observe_beat(&mut self, beat: &Beat, now: Instant) -> MonitorEvent {
        // A mixer publishes mastership in its own status (0x29), which a
        // deck-only listener may never decode; its beats are continuous, so
        // they are what keeps a mixer's mastership from going stale.
        if self.master_number() == Some(beat.device) && self.is_mixer(beat.device) {
            self.master = Some((beat.device, now));
        }
        let entry = self.entry(beat.device, beat.name, now);
        entry.beat = Some((*beat, now));
        entry.beating = true;
        MonitorEvent::Beat(Box::new(entry.snapshot(beat.device, now)))
    }

    fn is_mixer(&self, device: DeviceNumber) -> bool {
        device.get() >= MIXER_NUMBER_MIN || self.mixers.contains(&device)
    }

    /// Fold in a mixer status packet (literature-only decode): the mixer is
    /// heard from, and its master flag and handoff byte settle the master as
    /// a CDJ's do.
    fn observe_mixer_status(&mut self, packet: &MixerStatus, now: Instant) -> Option<MonitorEvent> {
        self.mixers.insert(packet.device);
        self.entry(packet.device, packet.name, now);
        self.settle_master(
            packet.device,
            packet.is_tempo_master(),
            packet.yielding_to(),
            now,
        )
    }

    /// Fold in a mixer's channels-on-air packet (literature-only decode), and
    /// report every known player whose on-air state it changed.
    fn observe_on_air(&mut self, packet: &ChannelsOnAir, now: Instant) -> Vec<MonitorEvent> {
        if let Some(sender) = packet.sender {
            self.mixers.insert(sender);
            self.entry(sender, packet.name, now);
        }
        let devices: Vec<DeviceNumber> = self.players.keys().copied().collect();
        let before: Vec<Option<bool>> = devices
            .iter()
            .map(|device| self.on_air(*device, now))
            .collect();
        self.channels_on_air = Some((*packet, now));
        devices
            .iter()
            .zip(before)
            .filter(|(device, was)| self.on_air(**device, now) != *was)
            .filter_map(|(device, _)| self.state(*device, now))
            .map(|state| MonitorEvent::Status(Box::new(state)))
            .collect()
    }

    fn observe_position(&mut self, packet: &AbsolutePosition, now: Instant) {
        let entry = self.entry(packet.device, packet.name, now);
        entry.position = Some((*packet, now));
    }

    /// Whether a mixer has been heard: one whose packets were decoded (an
    /// on-air packet counts even without a sender), or any device numbered
    /// like one (`0x21` and up) in the table.
    fn mixer_seen(&self) -> bool {
        !self.mixers.is_empty()
            || self.channels_on_air.is_some()
            || self
                .players
                .keys()
                .any(|device| device.get() >= MIXER_NUMBER_MIN)
    }

    /// Whether `device` is on air: unknown until a mixer has been heard (a
    /// deck's flag means nothing without one), then the mixer's word while
    /// its packet is fresh, otherwise the deck's own flag while its status is.
    fn on_air(&self, device: DeviceNumber, now: Instant) -> Option<bool> {
        if !self.mixer_seen() {
            return None;
        }
        let from_mixer = self
            .channels_on_air
            .as_ref()
            .filter(|(_, at)| now.saturating_duration_since(*at) <= STATUS_STALE_AFTER)
            .and_then(|(packet, _)| packet.is_on_air(usize::from(device.get())));
        from_mixer.or_else(|| self.players.get(&device)?.fresh_on_air(now))
    }

    fn position(&self, device: DeviceNumber, now: Instant) -> Option<(AbsolutePosition, Duration)> {
        self.players.get(&device)?.fresh_position(now)
    }

    /// Fold in a status packet. Returns nothing when it says the same as the
    /// last one, which at five packets a second is nearly all of them.
    fn observe_status(&mut self, packet: &CdjStatus, now: Instant) -> Vec<MonitorEvent> {
        let Some(device) = packet.sender() else {
            return Vec::new();
        };
        let flags = packet.flags();
        let status = PlayerStatus {
            play_state: PlayState(packet.play_state().unwrap_or(0)),
            track: loaded_track(packet),
            bpm_centi: packet.bpm_centi(),
            pitch: packet.pitch(),
            is_tempo_master: packet.is_tempo_master().unwrap_or(false),
            is_synced: flags.is_some_and(StatusFlags::is_synced),
            is_playing: packet.is_playing().unwrap_or(false),
            yielding_to: packet.yielding_to(),
            beat: packet.beat_number(),
            beat_in_bar: packet.beat_in_bar(),
        };
        let on_air_before = self.on_air(device, now);
        let entry = self.entry(device, packet.name(), now);
        let changed = entry
            .fresh_status(now)
            .map(|(previous, _)| previous.without_position())
            != Some(status.without_position());
        entry.status = Some((status, now));
        entry.status_on_air = flags.map(StatusFlags::is_on_air);
        let changed = changed || self.on_air(device, now) != on_air_before;

        let mut events = Vec::new();
        if changed && let Some(state) = self.state(device, now) {
            events.push(MonitorEvent::Status(Box::new(state)));
        }
        if let Some(event) =
            self.settle_master(device, status.is_tempo_master, status.yielding_to, now)
        {
            events.push(event);
        }
        events
    }

    /// Keep [`Self::master`] in step with what a device just claimed.
    ///
    /// A device asserting master takes it; a device that was master and is no
    /// longer gives it up. Only the claim is authoritative — there is no packet
    /// that says "nobody is master" — so losing it is inferred from the
    /// previous holder's own status and from nothing else.
    ///
    /// The exception is a handoff. For the one or two packets between agreeing
    /// to hand over and dropping its claim, the outgoing master reports itself
    /// master *and* names its successor in byte `0x9f`, so both decks claim it
    /// at once. Taking that byte as the answer makes the transition atomic:
    /// without it, whether a listener sees a spurious "nobody is master" in
    /// between depends on which of two packets 14 ms apart it happens to
    /// process first.
    fn settle_master(
        &mut self,
        device: DeviceNumber,
        claims: bool,
        yielding_to: Option<DeviceNumber>,
        now: Instant,
    ) -> Option<MonitorEvent> {
        let was = self.master_number();
        match yielding_to {
            // Only to a device that has actually been heard from, so a stray
            // byte cannot invent a master that is not on the network.
            Some(successor) if self.players.contains_key(&successor) => {
                self.master = Some((successor, now));
            }
            _ if claims => self.master = Some((device, now)),
            _ if was == Some(device) => self.master = None,
            _ => {}
        }
        let master = self.master_number();
        (master != was).then_some(MonitorEvent::TempoMaster(master))
    }

    fn master_number(&self) -> Option<DeviceNumber> {
        self.master.map(|(number, _)| number)
    }

    fn fresh_master(&self, now: Instant) -> Option<DeviceNumber> {
        self.master
            .filter(|(_, at)| now.saturating_duration_since(*at) <= STATUS_STALE_AFTER)
            .map(|(number, _)| number)
    }

    fn state(&self, device: DeviceNumber, now: Instant) -> Option<PlayerState> {
        self.players
            .get(&device)
            .map(|entry| entry.snapshot(device, now))
    }

    fn snapshot(&self, now: Instant) -> Vec<PlayerState> {
        self.players
            .keys()
            .filter_map(|device| self.state(*device, now))
            .collect()
    }

    /// Report devices that have stopped beating, and drop ones that have gone
    /// silent altogether.
    fn reap(&mut self, now: Instant) -> Vec<MonitorEvent> {
        let mut events = Vec::new();
        let mut gone = Vec::new();
        for (device, entry) in &mut self.players {
            if entry.beating
                && entry
                    .beat
                    .is_none_or(|(_, at)| now.saturating_duration_since(at) > BEAT_STALE_AFTER)
            {
                entry.beating = false;
                events.push(MonitorEvent::Stopped(*device));
            }
            if now.saturating_duration_since(entry.last_heard) > FORGET_AFTER {
                gone.push(*device);
            } else if entry.status.is_some() && entry.fresh_status(now).is_none() {
                entry.status = None;
                events.push(MonitorEvent::Status(Box::new(entry.snapshot(*device, now))));
            }
        }
        if self.master.is_some() && self.fresh_master(now).is_none() {
            self.master = None;
            events.push(MonitorEvent::TempoMaster(None));
        }
        for device in gone {
            self.players.remove(&device);
            if self.master_number() == Some(device) {
                self.master = None;
                events.push(MonitorEvent::TempoMaster(None));
            }
            events.push(MonitorEvent::Gone(device));
        }
        events
    }
}

/// The loaded track, or `None` when the packet says nothing is loaded.
///
/// "Nothing loaded" is a source player of `0`, which [`CdjStatus::source_player`]
/// already reports as `None`; a zero track id with a real source player is a
/// deck that has a medium selected and no track chosen, which is the same
/// answer.
fn loaded_track(packet: &CdjStatus) -> Option<LoadedTrack> {
    let source_player = packet.source_player()?;
    let id = packet.track_id();
    let kind = TrackKind(packet.track_type());
    if id == 0 && kind == TrackKind::NONE {
        return None;
    }
    Some(LoadedTrack {
        source_player,
        slot: packet.source_slot(),
        id,
        kind,
    })
}

// -- the monitor ----------------------------------------------------------

/// A live view of the players on the network.
///
/// Dropping it stops the listeners.
#[derive(Debug)]
pub struct Monitor {
    interface: Interface,
    players: Arc<Mutex<PlayerTable>>,
    events: broadcast::Sender<MonitorEvent>,
    watches_status: bool,
    tasks: Vec<JoinHandle<()>>,
    /// The beat socket's current run of failed receives.
    beat_failures: Arc<AtomicU32>,
}

impl Monitor {
    /// Watch beats on UDP 50001. **Transmits nothing.**
    ///
    /// Tempo, pitch and bar position for every playing deck, from a host that
    /// has announced nothing. What this cannot see is the loaded track, the
    /// play state and the tempo master — for those, see [`Self::with_status`].
    pub async fn start(interface: Interface) -> Result<Self> {
        Self::build(interface, None).await
    }

    /// Watch beats on 50001 *and* status on 50002.
    ///
    /// The [`VirtualCdj`] is not decoration: status is unicast to peers that
    /// have announced themselves (F21), so without one announcing, 50002 stays
    /// silent however long it is listened to. Taking it by reference puts that
    /// requirement in the type rather than in a comment.
    ///
    /// The virtual CDJ should be configured with `emit_status: false` — see the
    /// module documentation for why a serving virtual CDJ and a monitor cannot
    /// share port 50002.
    /// Watch beats and status alongside a virtual CDJ.
    ///
    /// When that CDJ emits status it already holds UDP 50002, and this reads
    /// its tap rather than binding a second socket — see
    /// [`VirtualCdj::status_datagrams`]. Binding anyway would split the
    /// unicast stream arbitrarily between the two sockets and silently lose
    /// half of every deck's status.
    pub async fn with_status(interface: Interface, announcing: &VirtualCdj) -> Result<Self> {
        match announcing.status_datagrams() {
            Some(tap) => Self::build_shared(interface, announcing.number(), tap).await,
            None => Self::build(interface, Some(announcing.number())).await,
        }
    }

    /// Like [`Monitor::build`], but reading status from someone else's socket.
    #[expect(
        clippy::unused_async,
        reason = "spawns tasks, so it needs a tokio runtime; matches build's signature"
    )]
    async fn build_shared(
        interface: Interface,
        ours: DeviceNumber,
        tap: broadcast::Receiver<Arc<Vec<u8>>>,
    ) -> Result<Self> {
        let mut monitor = Self::empty(interface, true);
        let beats = socket::bind(BEAT_PORT, Some(&monitor.interface))?;
        monitor.tasks.push(monitor.spawn_beats(beats, Some(ours)));
        monitor.tasks.push(monitor.spawn_tapped_status(tap, ours));
        monitor.tasks.push(monitor.spawn_reaper());
        Ok(monitor)
    }

    #[expect(
        clippy::unused_async,
        reason = "spawns tasks, so it needs a tokio runtime; async is how that is documented \
                  at the call site, and keeps the signature stable if setup later awaits"
    )]
    async fn build(interface: Interface, ours: Option<DeviceNumber>) -> Result<Self> {
        let mut monitor = Self::empty(interface, ours.is_some());
        let beats = socket::bind(BEAT_PORT, Some(&monitor.interface))?;
        monitor.tasks.push(monitor.spawn_beats(beats, ours));
        if let Some(ours) = ours {
            let status = socket::bind(STATUS_PORT, Some(&monitor.interface))?;
            monitor.tasks.push(monitor.spawn_status(status, ours));
        }
        monitor.tasks.push(monitor.spawn_reaper());
        Ok(monitor)
    }

    /// The parts every constructor shares, with no tasks started yet.
    fn empty(interface: Interface, watches_status: bool) -> Self {
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        Self {
            interface,
            players: Arc::new(Mutex::new(PlayerTable::default())),
            events,
            watches_status,
            tasks: Vec::new(),
            beat_failures: Arc::new(AtomicU32::new(0)),
        }
    }

    /// The interface being listened on.
    pub fn interface(&self) -> &Interface {
        &self.interface
    }

    /// Whether the 50002 half is running.
    ///
    /// `false` means the loaded track, the play state and the tempo master are
    /// permanently unknown — not absent, unknown — and a display should say so
    /// rather than show blanks.
    pub fn watches_status(&self) -> bool {
        self.watches_status
    }

    /// Every device heard from, ordered by number.
    pub fn players(&self) -> Vec<PlayerState> {
        let now = Instant::now();
        self.with_table(|table| table.snapshot(now))
    }

    /// One device, or `None` if it has said nothing.
    pub fn player(&self, device: DeviceNumber) -> Option<PlayerState> {
        let now = Instant::now();
        self.with_table(|table| table.state(device, now))
    }

    /// Who holds tempo master.
    ///
    /// Always `None` without [`Self::watches_status`], because mastership is
    /// published only on 50002. A claim that has not been refreshed for
    /// [`STATUS_STALE_AFTER`] is also treated as unknown.
    ///
    /// A mixer can hold master too: a deck hands it over by naming the mixer
    /// (`0x21`) in byte `0x9f`, and the mixer then says so in its own status
    /// (`0x29`, a literature-only decode). While a mixer holds it, the claim
    /// is kept fresh by that mixer's beats, which it sends continuously, as
    /// well as by its status.
    pub fn tempo_master(&self) -> Option<DeviceNumber> {
        self.with_table(|table| table.fresh_master(Instant::now()))
    }

    /// Whether a player's channel is audible in the mix, or `None` if
    /// nothing says.
    ///
    /// Two sources, both **literature-only** decodes (no DJM is in this
    /// project's captures): a mixer's channels-on-air packet on UDP 50001,
    /// channel N being player N, which wins while it is no older than
    /// [`STATUS_STALE_AFTER`]; otherwise the player's own on-air flag (bit
    /// `0x08` of status byte `0x89`), which needs [`Self::watches_status`] and
    /// which a CDJ sets only because a mixer told it so.
    ///
    /// Until a mixer has been heard — a packet decoded from one, or any device
    /// numbered `0x21` or above — the answer is `None`: without a mixer the
    /// deck's flag is simply clear, and `Some(false)` would claim a silence
    /// nothing reported. Changes arrive as [`MonitorEvent::Status`].
    pub fn on_air(&self, device: DeviceNumber) -> Option<bool> {
        self.with_table(|table| table.on_air(device, Instant::now()))
    }

    /// Where a player's playhead is in its track, and how that is known.
    ///
    /// Only from a CDJ-3000's absolute position packet for now
    /// ([`PositionSource::PrecisePacket`], a **literature-only** decode), as
    /// of its last packet — at most about 30 ms old while the deck is sending
    /// them — and `None` once none has come for [`POSITION_STALE_AFTER`].
    /// Older decks send no such packet, and estimating their position from the
    /// beat grid is not done yet, so for them this is `None`. See
    /// [`Self::absolute_position`] for the whole packet.
    pub fn position(&self, device: DeviceNumber) -> Option<(Duration, PositionSource)> {
        self.absolute_position(device)
            .map(|(position, _)| (position.playhead, PositionSource::PrecisePacket))
    }

    /// A CDJ-3000's last absolute position packet — track length, playhead,
    /// pitch and effective tempo — and how long ago it arrived.
    ///
    /// `None` without one in the last [`POSITION_STALE_AFTER`]. The age lets a
    /// caller project the playhead forward between packets.
    pub fn absolute_position(&self, device: DeviceNumber) -> Option<(AbsolutePosition, Duration)> {
        self.with_table(|table| table.position(device, Instant::now()))
    }

    /// Whether the beat listener is still running.
    ///
    /// The beat socket is retried for as long as the monitor lives, so a
    /// socket that has stopped working would otherwise look like a quiet
    /// network: the player table simply stops changing. `false` means the beat
    /// task has ended, or its socket has failed three times in a row
    /// with no datagram in between. It turns `true` again if a datagram
    /// then arrives.
    pub fn beats_alive(&self) -> bool {
        self.tasks.first().is_some_and(|task| !task.is_finished())
            && self.beat_failures.load(Ordering::Relaxed) < BEATS_DOWN_AFTER
    }

    /// Subscribe to changes.
    pub fn subscribe(&self) -> broadcast::Receiver<MonitorEvent> {
        self.events.subscribe()
    }

    fn with_table<T>(&self, read: impl FnOnce(&PlayerTable) -> T) -> T {
        match self.players.lock() {
            Ok(table) => read(&table),
            // The table holds no invariant a panic mid-update could break —
            // every mutation is a single assignment — so recovering beats
            // propagating a panic into a DJ's set.
            Err(poisoned) => read(&poisoned.into_inner()),
        }
    }

    fn spawn_beats(&self, socket: UdpSocket, ours: Option<DeviceNumber>) -> JoinHandle<()> {
        let players = Arc::clone(&self.players);
        let events = self.events.clone();
        let failures = Arc::clone(&self.beat_failures);
        tokio::spawn(async move {
            let mut buffer = vec![0u8; MAX_DATAGRAM];
            loop {
                let datagram = receive(&socket, &mut buffer, "beat", &failures).await;
                observe_beat_datagram(&players, &events, datagram, ours);
            }
        })
    }

    fn spawn_status(&self, socket: UdpSocket, ours: DeviceNumber) -> JoinHandle<()> {
        let players = Arc::clone(&self.players);
        let events = self.events.clone();
        tokio::spawn(async move {
            let mut buffer = vec![0u8; MAX_DATAGRAM];
            let failures = AtomicU32::new(0);
            loop {
                let datagram = receive(&socket, &mut buffer, "status", &failures).await;
                observe_status_datagram(&players, &events, datagram, ours);
            }
        })
    }

    /// The status half, reading datagrams somebody else received.
    fn spawn_tapped_status(
        &self,
        mut tap: broadcast::Receiver<Arc<Vec<u8>>>,
        ours: DeviceNumber,
    ) -> JoinHandle<()> {
        let players = Arc::clone(&self.players);
        let events = self.events.clone();
        tokio::spawn(async move {
            loop {
                let datagram = match tap.recv().await {
                    Ok(datagram) => datagram,
                    Err(broadcast::error::RecvError::Lagged(missed)) => {
                        // The picture is stale rather than wrong: the next
                        // status packet from each player is 200 ms away and
                        // carries the whole state, so nothing has to be
                        // reconstructed.
                        warn!(missed, "fell behind the status tap");
                        continue;
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                };
                observe_status_datagram(&players, &events, &datagram, ours);
            }
        })
    }

    fn spawn_reaper(&self) -> JoinHandle<()> {
        let players = Arc::clone(&self.players);
        let events = self.events.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(REAP_INTERVAL);
            loop {
                ticker.tick().await;
                let now = Instant::now();
                for event in with_table_mut(&players, |table| table.reap(now)) {
                    debug!(?event, "player went quiet");
                    let _ = events.send(event);
                }
            }
        })
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// Fold one datagram from UDP 50001 into the player table.
///
/// `ours` is the number our own virtual deck holds, if any. It broadcasts beats
/// to 50001 while it plays, and this socket hears them back: without the
/// filter it would appear as a beat-only player, as its status would without
/// the same filter in [`observe_status_datagram`].
fn observe_beat_datagram(
    players: &Arc<Mutex<PlayerTable>>,
    events: &broadcast::Sender<MonitorEvent>,
    datagram: &[u8],
    ours: Option<DeviceNumber>,
) {
    let decoded = match beat::decode(datagram) {
        Ok(decoded) => decoded,
        Err(error) => {
            trace!(%error, bytes = datagram.len(), "undecodable datagram on 50001");
            return;
        }
    };
    let beat = match decoded {
        beat::Packet::Beat(beat) => beat,
        // Somebody pressed MASTER. Unicast at whoever holds it, which is why
        // it is worth an event rather than a shrug: if that is us, we have to
        // answer and stand down, and this socket is the only one that can hear
        // it — the beat port is shared with `SO_REUSEPORT` and only one member
        // of the group receives a given unicast datagram.
        beat::Packet::MasterRequest(request) => {
            let _ = events.send(MonitorEvent::MasterRequested(request.device));
            return;
        }
        // Which channels a mixer says are audible (literature only).
        beat::Packet::ChannelsOnAir(on_air) => {
            let now = Instant::now();
            for event in with_table_mut(players, |table| table.observe_on_air(&on_air, now)) {
                debug!(?event, "on air changed");
                let _ = events.send(event);
            }
            return;
        }
        other => {
            // A CDJ-3000's absolute position (literature only), every 30 ms:
            // kept for `Monitor::position`, and not an event — at that rate
            // it would bury every other one.
            if let Some(position) = AbsolutePosition::from_packet(&other) {
                if Some(position.device) != ours {
                    let now = Instant::now();
                    with_table_mut(players, |table| table.observe_position(&position, now));
                }
                return;
            }
            // Fader start from a mixer, and anything else. Nothing here
            // models them, and saying so at trace level beats a warning per
            // packet.
            trace!(kind = ?other.kind(), "unmodelled datagram on 50001");
            return;
        }
    };
    if Some(beat.device) == ours {
        return;
    }
    let now = Instant::now();
    let event = with_table_mut(players, |table| table.observe_beat(&beat, now));
    let _ = events.send(event);
}

/// Fold one datagram from UDP 50002 into the player table.
///
/// Shared by the two status tasks, which differ only in where the bytes come
/// from — our own socket, or the tap of a virtual CDJ that holds the port.
fn observe_status_datagram(
    players: &Arc<Mutex<PlayerTable>>,
    events: &broadcast::Sender<MonitorEvent>,
    datagram: &[u8],
    ours: DeviceNumber,
) {
    let packet = match status::decode(datagram) {
        Ok(status::Packet::CdjStatus(packet)) => packet,
        // A mixer's status (literature only): mastership, when it holds it.
        Ok(other) => {
            if let Some(mixer) = MixerStatus::from_packet(&other)
                && mixer.device != ours
            {
                let now = Instant::now();
                if let Some(event) =
                    with_table_mut(players, |table| table.observe_mixer_status(&mixer, now))
                {
                    debug!(?event, "mixer status moved the master");
                    let _ = events.send(event);
                }
            }
            return;
        }
        Err(_) => return,
    };
    // Our own status, echoed back by a switch or reflected by a peer, would
    // show up as a player claiming our number.
    if packet.sender() == Some(ours) {
        return;
    }
    let now = Instant::now();
    for event in with_table_mut(players, |table| table.observe_status(&packet, now)) {
        debug!(?event, "player status changed");
        let _ = events.send(event);
    }
}

/// Borrow one IPv4 datagram from the reusable buffer. Socket errors are
/// ridden out ([`socket::recv_from_watched`]), so this never gives up; their
/// current run is published in `failures`.
async fn receive<'buf>(
    socket: &UdpSocket,
    buffer: &'buf mut [u8],
    port: &'static str,
    failures: &AtomicU32,
) -> &'buf [u8] {
    loop {
        let (len, from) = socket::recv_from_watched(socket, buffer, port, failures).await;
        if !matches!(from, SocketAddr::V4(_)) {
            continue;
        }
        // `recv_from` never reports more than the buffer holds.
        return buffer.get(..len).unwrap_or_default();
    }
}

fn with_table_mut<T>(table: &Mutex<PlayerTable>, write: impl FnOnce(&mut PlayerTable) -> T) -> T {
    match table.lock() {
        Ok(mut table) => write(&mut table),
        Err(poisoned) => write(&mut poisoned.into_inner()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prolink_proto::beat::{Pitch, Timings};

    fn device(number: u8) -> DeviceNumber {
        DeviceNumber::new(number).expect("a non-zero device number")
    }

    /// A beat packet at 145.00 BPM with the fader centred: a 413.79 ms beat.
    fn beat_at(number: u8, position: u8) -> Beat {
        Beat {
            name: DeviceName::new("CDJ-2000nexus"),
            device: device(number),
            timings: Timings {
                next_beat: Some(Duration::from_millis(414)),
                second_beat: Some(Duration::from_millis(828)),
                next_bar: Some(Duration::from_millis(414)),
                fourth_beat: Some(Duration::from_millis(1655)),
                second_bar: Some(Duration::from_millis(2069)),
                eighth_beat: Some(Duration::from_millis(3310)),
            },
            pitch: Pitch::UNITY,
            bpm_centi: 14500,
            beat_in_bar: BeatInBar::new(position),
            scratching: false,
        }
    }

    /// A status packet with the fields this crate models substituted into a
    /// real deck's skeleton.
    fn status_from(number: u8, play: u8, master: bool, track_id: u32) -> CdjStatus {
        let mut raw = CdjStatus::builder()
            .device_number(device(number))
            .name(DeviceName::new("CDJ-2000nexus"))
            .play_state(play)
            .build()
            .into_bytes();
        raw[0x28] = number; // source player
        raw[0x29] = Slot::USB.0;
        raw[0x2a] = TrackKind::REKORDBOX.0;
        raw[0x2c..0x30].copy_from_slice(&track_id.to_be_bytes());
        raw[0x92..0x94].copy_from_slice(&14500u16.to_be_bytes());
        raw[0x9e] = u8::from(master);
        CdjStatus::parse(&raw).expect("a status packet")
    }

    #[test]
    fn a_tapped_datagram_lands_in_the_table_unless_it_is_our_own() {
        // The path a session takes when a virtual CDJ holds UDP 50002: the
        // bytes arrive from its tap rather than from a socket of ours, and
        // everything downstream has to behave as though they had not.
        let players = Arc::new(Mutex::new(PlayerTable::default()));
        let (events, mut heard) = broadcast::channel(16);
        let ours = device(4);

        let foreign = status_from(2, PlayState::PLAYING.0, true, 0x1234).into_bytes();
        observe_status_datagram(&players, &events, &foreign, ours);
        let now = Instant::now();
        let state = with_table_mut(&players, |table| table.state(device(2), now))
            .expect("the deck is in the table");
        assert!(
            state
                .status
                .as_ref()
                .is_some_and(|seen| seen.status.is_tempo_master),
            "device 2 said it was the tempo master"
        );
        assert!(heard.try_recv().is_ok(), "and that was worth an event");

        // Our own status, reflected back to us. A device claiming our number
        // is us, and adding ourselves would show Mixxx as a player.
        let echo = status_from(ours.get(), PlayState::PLAYING.0, false, 0).into_bytes();
        observe_status_datagram(&players, &events, &echo, ours);
        assert!(
            with_table_mut(&players, |table| table.state(ours, now)).is_none(),
            "our own echo must not become a player"
        );
    }

    #[test]
    fn our_own_beats_heard_back_do_not_make_us_a_player() {
        let players = Arc::new(Mutex::new(PlayerTable::default()));
        let (events, _heard) = broadcast::channel(16);
        let ours = device(5);
        let now = Instant::now();

        observe_beat_datagram(&players, &events, &beat_at(5, 1).encode(), Some(ours));
        assert!(
            with_table_mut(&players, |table| table.state(ours, now)).is_none(),
            "our own beat must not become a player"
        );

        observe_beat_datagram(&players, &events, &beat_at(2, 1).encode(), Some(ours));
        assert!(
            with_table_mut(&players, |table| table.state(device(2), Instant::now())).is_some(),
            "a real deck's beat still does"
        );
    }

    #[test]
    fn a_beat_packet_anchors_the_phase_at_the_beat() {
        let mut table = PlayerTable::default();
        let now = Instant::now();
        table.observe_beat(&beat_at(2, 1), now);
        let state = table.state(device(2), now).expect("a player");
        let phase = state.beat_phase().expect("a phase");
        assert!(phase.abs() < 1e-9, "on the beat the phase is zero: {phase}");
        assert!(state.bar_phase().expect("a bar phase").abs() < 1e-9);
        assert_eq!(state.beat_in_bar().map(BeatInBar::get), Some(1));
    }

    #[test]
    fn the_phase_advances_with_the_clock_and_clamps_rather_than_wrapping() {
        // 145 BPM is a 413.79 ms beat, so half a beat is 207 ms.
        let mut table = PlayerTable::default();
        let start = Instant::now();
        table.observe_beat(&beat_at(2, 1), start);

        let half = table
            .state(device(2), start + Duration::from_millis(207))
            .and_then(|state| state.beat_phase())
            .expect("a phase");
        assert!((half - 0.5).abs() < 0.005, "half a beat in: {half}");

        // Past the next beat with no packet to re-anchor it, the estimate sits
        // at the end of the beat instead of spinning round again.
        let late = table
            .state(device(2), start + Duration::from_millis(1200))
            .and_then(|state| state.beat_phase())
            .expect("a phase");
        assert!(
            (late - 1.0).abs() < 1e-9,
            "clamped, not wrapped, so a stopped deck cannot look alive: {late}"
        );
    }

    #[test]
    fn the_bar_phase_walks_the_four_beats() {
        let mut table = PlayerTable::default();
        let now = Instant::now();
        for (position, expected) in [(1u8, 0.0), (2, 0.25), (3, 0.5), (4, 0.75)] {
            table.observe_beat(&beat_at(2, position), now);
            let phase = table
                .state(device(2), now)
                .and_then(|state| state.bar_phase())
                .expect("a bar phase");
            assert!(
                (phase - expected).abs() < 1e-9,
                "beat {position} of 4 is {expected} of the bar, got {phase}"
            );
        }
    }

    #[test]
    fn a_player_silent_for_three_beats_has_a_stale_phase_not_an_old_one() {
        let mut table = PlayerTable::default();
        let start = Instant::now();
        table.observe_beat(&beat_at(2, 1), start);
        let state = table
            .state(
                device(2),
                start + BEAT_STALE_AFTER + Duration::from_millis(1),
            )
            .expect("a player");
        assert!(state.beat_phase().is_none(), "the phase is meaningless");
        assert!(state.bar_phase().is_none());
        assert!(!state.is_beating());
        // ...but the tempo it stopped at is still worth showing.
        assert!(
            state
                .effective_bpm()
                .is_some_and(|bpm| (bpm - 145.0).abs() < 0.01)
        );
    }

    #[test]
    fn a_player_with_no_rekordbox_track_has_no_bar_to_be_in() {
        // Byte 0x5c is 0, which is not beat zero.
        let mut beat = beat_at(2, 1);
        beat.beat_in_bar = None;
        let mut table = PlayerTable::default();
        let now = Instant::now();
        table.observe_beat(&beat, now);
        let state = table.state(device(2), now).expect("a player");
        assert!(state.beat_phase().is_some(), "the beat is still placed");
        assert!(state.bar_phase().is_none(), "but the bar is not");
    }

    /// A status packet whose playhead is on *beat*, with *in_bar* at byte
    /// `0xa6` -- `0` there is what a deck sends while searching.
    fn status_on_beat(number: u8, play: u8, beat: Option<u32>, in_bar: u8) -> CdjStatus {
        let mut raw = status_from(number, play, false, 182).into_bytes();
        raw[0xa0..0xa4].copy_from_slice(&beat.unwrap_or(0xffff_ffff).to_be_bytes());
        raw[0xa6] = in_bar;
        CdjStatus::parse(&raw).expect("a status packet")
    }

    #[test]
    fn a_paused_deck_is_placed_on_its_beat_and_follows_the_playhead() {
        // S10i: a paused deck, its playhead wound back a beat a packet.
        let mut table = PlayerTable::default();
        let start = Instant::now();
        for (step, (beat, in_bar, expected)) in
            [(225, 1, 0.0), (224, 4, 0.75), (223, 3, 0.5), (222, 2, 0.25)]
                .into_iter()
                .enumerate()
        {
            let now = start + Duration::from_millis(200 * u64::try_from(step).unwrap_or(0));
            let packet = status_on_beat(2, PlayState::PAUSED.0, Some(beat), in_bar);
            table.observe_status(&packet, now);
            let state = table.state(device(2), now).expect("a player");
            assert_eq!(state.bar_position(), Some(expected), "beat {beat}");
            assert!(state.bar_phase().is_none(), "no beats, so no phase");
        }
    }

    #[test]
    fn while_searching_the_bar_is_counted_from_the_beat() {
        // Byte 0xa6 is 0 while searching; beat 1 is a downbeat, and beat 0 is
        // the lead-in, the last beat of the bar before it.
        let mut table = PlayerTable::default();
        let now = Instant::now();
        for (beat, expected) in [(245, Some(0.0)), (6, Some(0.25)), (0, Some(0.75))] {
            let packet = status_on_beat(2, PlayState::SEARCHING.0, Some(beat), 0);
            table.observe_status(&packet, now);
            let state = table.state(device(2), now).expect("a player");
            assert_eq!(state.bar_position(), expected, "beat {beat}");
        }
        let off_the_grid = status_on_beat(2, PlayState::PAUSED.0, None, 0);
        table.observe_status(&off_the_grid, now);
        let state = table.state(device(2), now).expect("a player");
        assert_eq!(state.bar_position(), None);
    }

    #[test]
    fn a_moving_playhead_is_not_a_status_change() {
        // A playing deck's beat moves twice a second; that is in the snapshot,
        // not an event apiece.
        let mut table = PlayerTable::default();
        let now = Instant::now();
        let first = status_on_beat(3, PlayState::PLAYING.0, Some(10), 2);
        let next = status_on_beat(3, PlayState::PLAYING.0, Some(11), 3);
        assert_eq!(table.observe_status(&first, now).len(), 1);
        let later = now + Duration::from_millis(200);
        assert!(table.observe_status(&next, later).is_empty());
        let state = table.state(device(3), later).expect("a player");
        assert_eq!(state.bar_position(), Some(0.5));
    }

    #[test]
    fn the_effective_tempo_follows_the_pitch_fader() {
        let mut beat = beat_at(2, 1);
        beat.pitch = Pitch(0x000f_8312); // −3.05%
        let mut table = PlayerTable::default();
        let now = Instant::now();
        table.observe_beat(&beat, now);
        let state = table.state(device(2), now).expect("a player");
        let bpm = state.effective_bpm().expect("a tempo");
        assert!(
            (bpm - 140.577).abs() < 0.01,
            "145.00 at −3.05% is 140.58, not 145.00: {bpm}"
        );
        // ...and the phase is paced by the effective tempo, not the track's.
        let phase = table
            .state(device(2), now + Duration::from_millis(213))
            .and_then(|state| state.beat_phase())
            .expect("a phase");
        assert!(
            (phase - 0.5).abs() < 0.01,
            "half of a 426.8 ms beat: {phase}"
        );
    }

    #[test]
    fn without_status_the_master_is_unknown_rather_than_absent() {
        // The distinction a passive listener must not blur: nobody being
        // reported master is not the same as nobody being master.
        let mut table = PlayerTable::default();
        let now = Instant::now();
        table.observe_beat(&beat_at(2, 1), now);
        let state = table.state(device(2), now).expect("a player");
        assert_eq!(state.is_tempo_master(), None);
        assert_eq!(state.play_state(), None);
        assert_eq!(state.track(), None);
        assert_eq!(table.master_number(), None);
    }

    #[test]
    fn a_status_packet_names_the_track_and_the_master() {
        let mut table = PlayerTable::default();
        let now = Instant::now();
        let events = table.observe_status(&status_from(3, PlayState::PLAYING.0, true, 182), now);
        assert!(matches!(
            events.as_slice(),
            [MonitorEvent::Status(_), MonitorEvent::TempoMaster(Some(_))]
        ));
        let state = table.state(device(3), now).expect("a player");
        assert_eq!(state.is_tempo_master(), Some(true));
        assert_eq!(state.play_state(), Some(PlayState::PLAYING));
        assert!(state.play_state().is_some_and(PlayState::is_playing));
        let track = state.track().expect("a loaded track");
        assert_eq!(track.id, 182);
        assert_eq!(track.slot, Slot::USB);
        assert_eq!(track.kind, TrackKind::REKORDBOX);
        assert_eq!(track.source_player, device(3));
        assert_eq!(table.master_number(), Some(device(3)));
    }

    #[test]
    fn an_unchanged_status_is_not_an_event() {
        // A deck sends five a second and almost never changes anything.
        let mut table = PlayerTable::default();
        let now = Instant::now();
        let packet = status_from(3, PlayState::PLAYING.0, false, 182);
        assert_eq!(table.observe_status(&packet, now).len(), 1);
        assert!(
            table
                .observe_status(&packet, now + Duration::from_millis(200))
                .is_empty()
        );
    }

    #[test]
    fn nothing_loaded_is_no_track_rather_than_track_zero() {
        let mut table = PlayerTable::default();
        let now = Instant::now();
        let mut raw = status_from(3, PlayState::NO_TRACK.0, false, 0).into_bytes();
        raw[0x28] = 0; // no source player
        raw[0x29] = Slot::NONE.0;
        raw[0x2a] = TrackKind::NONE.0;
        let packet = CdjStatus::parse(&raw).expect("a status packet");
        table.observe_status(&packet, now);
        assert_eq!(table.state(device(3), now).and_then(|s| s.track()), None);
    }

    #[test]
    fn the_master_moves_when_another_deck_claims_it() {
        let mut table = PlayerTable::default();
        let now = Instant::now();
        table.observe_status(&status_from(1, PlayState::PLAYING.0, true, 10), now);
        assert_eq!(table.master_number(), Some(device(1)));

        let events = table.observe_status(&status_from(2, PlayState::PLAYING.0, true, 20), now);
        assert!(events.contains(&MonitorEvent::TempoMaster(Some(device(2)))));
        assert_eq!(table.master_number(), Some(device(2)));

        // The old master dropping the flag must not take the new one with it.
        let events = table.observe_status(&status_from(1, PlayState::PLAYING.0, false, 10), now);
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, MonitorEvent::TempoMaster(_))),
            "device 1 giving up a role it no longer holds changes nothing"
        );
        assert_eq!(table.master_number(), Some(device(2)));
    }

    #[test]
    fn the_master_is_lost_when_the_holder_gives_it_up() {
        let mut table = PlayerTable::default();
        let now = Instant::now();
        table.observe_status(&status_from(1, PlayState::PLAYING.0, true, 10), now);
        let events = table.observe_status(&status_from(1, PlayState::PAUSED.0, false, 10), now);
        assert!(events.contains(&MonitorEvent::TempoMaster(None)));
        assert_eq!(table.master_number(), None);
    }

    #[test]
    fn beats_do_not_keep_stale_status_or_master_alive_and_status_recovers() {
        let mut table = PlayerTable::default();
        let start = Instant::now();
        let player = device(2);
        let status = status_from(2, PlayState::PLAYING.0, true, 182);
        table.observe_status(&status, start);
        let expiry = start + STATUS_STALE_AFTER + Duration::from_millis(1);

        // A snapshot is honest even before the periodic reaper next ticks.
        let MonitorEvent::Beat(beat_state) = table.observe_beat(&beat_at(2, 3), expiry) else {
            panic!("expected a beat");
        };
        assert!(beat_state.is_beating());
        assert!(beat_state.effective_bpm().is_some());
        assert_eq!(beat_state.track(), None);
        assert_eq!(beat_state.play_state(), None);
        assert_eq!(beat_state.is_tempo_master(), None);
        assert_eq!(table.fresh_master(expiry), None);

        let events = table.reap(expiry);
        assert!(matches!(
            events.as_slice(),
            [MonitorEvent::Status(state), MonitorEvent::TempoMaster(None)]
                if state.device == player && state.status.is_none()
        ));
        let returned = expiry + Duration::from_millis(1);
        assert!(table.reap(returned).is_empty());
        let events = table.observe_status(&status, returned);
        assert!(matches!(
            events.as_slice(),
            [MonitorEvent::Status(state), MonitorEvent::TempoMaster(Some(master))]
                if state.track().map(|track| track.id) == Some(182) && *master == player
        ));
        assert_eq!(table.fresh_master(returned), Some(player));
    }

    #[test]
    fn an_expired_status_only_player_is_not_forgotten_early() {
        let mut table = PlayerTable::default();
        let now = Instant::now();
        table.observe_status(&status_from(4, PlayState::PAUSED.0, false, 7), now);
        let expiry = now + STATUS_STALE_AFTER + Duration::from_millis(1);
        assert!(matches!(
            table.reap(expiry).as_slice(),
            [MonitorEvent::Status(state)] if state.status.is_none()
        ));
        assert_eq!(table.snapshot(expiry).len(), 1);
        assert!(table.reap(expiry + Duration::from_millis(250)).is_empty());
        assert_eq!(
            table.reap(now + FORGET_AFTER + Duration::from_millis(1)),
            vec![MonitorEvent::Gone(device(4))]
        );
    }

    #[test]
    fn a_beat_received_earlier_does_not_rewind_last_heard() {
        // Separate socket tasks can capture time before acquiring the table lock.
        let mut table = PlayerTable::default();
        let earlier = Instant::now();
        let later = earlier + Duration::from_secs(1);
        table.observe_status(&status_from(2, PlayState::PAUSED.0, false, 7), later);
        table.observe_beat(&beat_at(2, 2), earlier);
        let first_check = earlier + FORGET_AFTER + Duration::from_millis(1);
        assert!(
            !table
                .reap(first_check)
                .contains(&MonitorEvent::Gone(device(2)))
        );
        assert_eq!(table.snapshot(first_check).len(), 1);
        assert_eq!(
            table.reap(later + FORGET_AFTER + Duration::from_millis(1)),
            vec![MonitorEvent::Gone(device(2))]
        );
    }

    #[tokio::test]
    async fn receives_exact_datagram_length_in_the_reused_buffer() {
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = receiver.local_addr().unwrap();
        let mut buffer = [0u8; 32];
        let pointer = buffer.as_ptr();
        for payload in [&b"longer first datagram"[..], &b"short"[..]] {
            sender.send_to(payload, target).await.unwrap();
            let datagram = tokio::time::timeout(
                Duration::from_secs(1),
                receive(&receiver, &mut buffer, "test", &AtomicU32::new(0)),
            )
            .await
            .expect("loopback datagram arrived before deadline");
            assert_eq!(datagram.as_ptr(), pointer);
            assert_eq!(datagram, payload);
        }
    }

    fn test_interface() -> Interface {
        Interface {
            name: "test0".to_owned(),
            index: 1,
            ip: std::net::Ipv4Addr::LOCALHOST,
            netmask: std::net::Ipv4Addr::new(255, 0, 0, 0),
            mac: prolink_proto::MacAddress([0; 6]),
        }
    }

    #[tokio::test]
    async fn passive_monitor_hears_a_simulated_deck_over_loopback() {
        // Use the real receive task on an ephemeral port. Neither socket can
        // reach a physical deck and this never reserves a LINK port.
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = receiver.local_addr().unwrap();
        let deck = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut monitor = Monitor::empty(test_interface(), false);
        let mut events = monitor.subscribe();
        monitor.tasks.push(monitor.spawn_beats(receiver, None));
        deck.send_to(&beat_at(2, 3).encode(), target).await.unwrap();
        let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .expect("the simulated deck's beat must arrive")
            .unwrap();
        let MonitorEvent::Beat(player) = event else {
            panic!("expected a beat from the simulated deck");
        };
        assert_eq!(player.device, device(2));
        assert_eq!(player.beat_in_bar().map(BeatInBar::get), Some(3));
        assert!((player.effective_bpm().unwrap() - 145.0).abs() < 1e-9);
        assert_eq!(player.track(), None);
        assert_eq!(player.play_state(), None);
        assert_eq!(player.is_tempo_master(), None);
        assert!(!monitor.watches_status());
        assert_eq!(monitor.players().len(), 1);
    }

    #[tokio::test]
    async fn beats_alive_follows_the_beat_task() {
        let mut monitor = Monitor::empty(test_interface(), false);
        assert!(!monitor.beats_alive(), "no beat task yet");
        monitor
            .tasks
            .push(tokio::spawn(std::future::pending::<()>()));
        assert!(monitor.beats_alive());
        monitor
            .beat_failures
            .store(BEATS_DOWN_AFTER - 1, Ordering::Relaxed);
        assert!(monitor.beats_alive(), "a short run of failures is a hiccup");
        monitor
            .beat_failures
            .store(BEATS_DOWN_AFTER, Ordering::Relaxed);
        assert!(
            !monitor.beats_alive(),
            "a socket that keeps failing is down even though its task runs"
        );
        monitor.beat_failures.store(0, Ordering::Relaxed);
        assert!(monitor.beats_alive(), "a datagram brings it back");
        monitor.tasks[0].abort();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while monitor.beats_alive() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "task never finished"
            );
            tokio::task::yield_now().await;
        }
    }

    #[test]
    fn equal_fresh_status_continues_to_refresh_master_claim() {
        let mut table = PlayerTable::default();
        let now = Instant::now();
        let status = status_from(3, PlayState::PLAYING.0, true, 182);
        table.observe_status(&status, now);
        let refresh = now + STATUS_STALE_AFTER;
        assert!(table.observe_status(&status, refresh).is_empty());
        let later = refresh + Duration::from_millis(1);
        assert!(table.reap(later).is_empty());
        assert_eq!(table.fresh_master(later), Some(device(3)));
        assert_eq!(
            table.state(device(3), later).unwrap().track().unwrap().id,
            182
        );
    }

    #[test]
    fn a_deck_that_stops_beating_is_reported_once() {
        let mut table = PlayerTable::default();
        let start = Instant::now();
        table.observe_beat(&beat_at(2, 1), start);
        assert!(
            table.reap(start + Duration::from_millis(500)).is_empty(),
            "still beating"
        );
        let stale = start + BEAT_STALE_AFTER + Duration::from_millis(1);
        assert_eq!(table.reap(stale), vec![MonitorEvent::Stopped(device(2))]);
        assert!(
            table.reap(stale + Duration::from_millis(250)).is_empty(),
            "and not again at every tick"
        );
    }

    #[test]
    fn a_device_that_says_nothing_at_all_is_forgotten_and_gives_up_the_master() {
        let mut table = PlayerTable::default();
        let start = Instant::now();
        table.observe_status(&status_from(4, PlayState::PLAYING.0, true, 7), start);
        assert_eq!(table.master_number(), Some(device(4)));

        let events = table.reap(start + FORGET_AFTER + Duration::from_secs(1));
        assert!(events.contains(&MonitorEvent::Gone(device(4))));
        assert!(events.contains(&MonitorEvent::TempoMaster(None)));
        assert!(table.snapshot(start).is_empty());
        assert_eq!(table.master_number(), None);
    }

    /// The outgoing master mid-handoff: still claiming, but naming its
    /// successor at `0x9f`.
    fn yielding_status(number: u8, to: u8) -> CdjStatus {
        let mut raw = status_from(number, PlayState::PLAYING.0, true, 182).into_bytes();
        raw[0x9f] = to;
        CdjStatus::parse(&raw).expect("a status packet")
    }

    #[test]
    fn a_master_handoff_moves_mastership_exactly_once() {
        // Both decks report themselves master for the packet or two between the
        // outgoing master agreeing to hand over and dropping its claim. Byte
        // 0x9f is what breaks the tie, and it has to break it the same way
        // whichever order those packets are processed in — on the wire they are
        // 14 ms apart (F52).
        for reversed in [false, true] {
            let mut table = PlayerTable::default();
            let now = Instant::now();
            table.observe_status(&status_from(2, PlayState::PLAYING.0, true, 182), now);
            table.observe_status(&status_from(1, PlayState::PLAYING.0, false, 7), now);
            assert_eq!(
                table.master_number(),
                Some(device(2)),
                "device 2 starts as master"
            );

            let claiming = status_from(1, PlayState::PLAYING.0, true, 7);
            let dropped = status_from(2, PlayState::PLAYING.0, false, 182);
            let mut events = table.observe_status(&yielding_status(2, 1), now);
            let rest = if reversed {
                [dropped, claiming]
            } else {
                [claiming, dropped]
            };
            for packet in &rest {
                events.extend(table.observe_status(packet, now));
            }

            let handovers: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    MonitorEvent::TempoMaster(master) => Some(*master),
                    _ => None,
                })
                .collect();
            assert_eq!(
                handovers,
                vec![Some(device(1))],
                "mastership moved straight from 2 to 1 (reversed: {reversed})"
            );
            assert_eq!(table.master_number(), Some(device(1)));
        }
    }

    #[test]
    fn a_deck_yielding_to_a_device_that_is_not_here_is_ignored() {
        // The successor has to be a device we have heard from, so a stray byte
        // cannot invent a master that is not on the network.
        let mut table = PlayerTable::default();
        let now = Instant::now();
        table.observe_status(&status_from(2, PlayState::PLAYING.0, true, 182), now);
        table.observe_status(&yielding_status(2, 4), now);
        assert_eq!(table.master_number(), Some(device(2)));
    }

    #[test]
    fn the_two_ports_describe_one_player() {
        let mut table = PlayerTable::default();
        let now = Instant::now();
        table.observe_beat(&beat_at(2, 3), now);
        table.observe_status(&status_from(2, PlayState::PLAYING.0, true, 182), now);
        let state = table.state(device(2), now).expect("a player");
        assert_eq!(state.name.as_str(), "CDJ-2000nexus");
        assert!(state.effective_bpm().is_some(), "tempo from 50001");
        assert_eq!(state.is_tempo_master(), Some(true), "master from 50002");
        assert_eq!(state.track().map(|track| track.id), Some(182));
        assert_eq!(state.beat_in_bar().map(BeatInBar::get), Some(3));
        assert_eq!(table.snapshot(now).len(), 1, "one player, not two");
    }

    #[test]
    fn six_device_numbers_keep_separate_monitor_state() {
        let mut table = PlayerTable::default();
        let now = Instant::now();
        for number in 1..=6 {
            table.observe_beat(&beat_at(number, 3), now);
            table.observe_status(
                &status_from(number, PlayState::PLAYING.0, number == 6, u32::from(number)),
                now,
            );
        }
        let players = table.snapshot(now);
        assert_eq!(players.len(), 6);
        for (player, number) in players.iter().zip(1..=6) {
            assert_eq!(player.device, device(number));
            assert_eq!(
                player.track().map(|track| track.id),
                Some(u32::from(number))
            );
            assert!(player.is_beating());
        }
        assert_eq!(table.fresh_master(now), Some(device(6)));
    }

    #[test]
    fn play_states_are_named_where_we_have_seen_them() {
        for (state, name) in [
            (PlayState::NO_TRACK, "no track"),
            (PlayState::PLAYING, "playing"),
            (PlayState::PAUSED, "paused"),
            (PlayState::EMERGENCY_LOOP, "emergency loop"),
        ] {
            assert_eq!(state.name(), Some(name));
        }
        assert_eq!(PlayState(0x7f).name(), None);
        assert_eq!(format!("{}", PlayState(0x7f)), "0x7f");
        assert!(!PlayState::PAUSED.is_playing());
        assert!(PlayState::LOOPING.is_playing());
    }

    // -- literature-only packets: mixers and the CDJ-3000 -----------------
    //
    // Built from Deep Symmetry's documented layouts, since no DJM and no
    // CDJ-3000 is in the corpus.

    /// Unmodified 1,152-byte datagram from the public CDJ-3000X firmware
    /// 1.31 capture at <https://github.com/key2/libdjlink/blob/main/tests/vector_cdj3000x.h>.
    /// No assumption that later firmware sends the same format.
    #[test]
    fn a_cdj_3000x_can_be_on_air_and_tempo_master_after_the_track_ends() {
        let raw: Vec<_> = include_str!("monitor/cdj-3000x-status.hex")
            .lines()
            .flat_map(|line| line.as_bytes().as_chunks::<2>().0)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        assert_eq!(raw.len(), 0x480);
        let status::Packet::CdjStatus(packet) = status::decode(&raw).unwrap() else {
            panic!("CDJ-3000X status");
        };
        assert_eq!(packet.subtype(), 8);
        assert_eq!(packet.body_length(), 0x45c);
        assert_eq!(packet.firmware().as_deref(), Some("1.31"));
        assert_eq!(packet.into_bytes(), raw, "keep all opaque extension bytes");

        let players = Arc::new(Mutex::new(PlayerTable::default()));
        let (events, mut heard) = broadcast::channel(8);
        // Only trust a deck's on-air indication when a mixer is present.
        with_table_mut(&players, |table| {
            table.observe_mixer_status(&mixer_status(false, 0xff), Instant::now());
        });
        observe_status_datagram(&players, &events, &raw, device(4));
        let MonitorEvent::Status(state) = heard.try_recv().unwrap() else {
            panic!("missing player update");
        };
        assert_eq!(state.name.as_str(), "CDJ-3000X");
        assert_eq!(state.device, device(1));
        let status = state.status.unwrap().status;
        assert_eq!(status.play_state, PlayState::END_OF_TRACK);
        assert!(!status.is_playing && !status.is_synced);
        assert_eq!(status.bpm_centi, Some(12_801));
        assert_eq!(status.beat, Some(482));
        assert_eq!(status.beat_in_bar.map(BeatInBar::get), Some(2));
        assert_eq!(
            heard.try_recv().unwrap(),
            MonitorEvent::TempoMaster(Some(device(1)))
        );
        with_table_mut(&players, |table| {
            assert_eq!(table.on_air(device(1), Instant::now()), Some(true));
            assert_eq!(table.position(device(1), Instant::now()), None);
        });
    }

    /// Synthetic complete layouts from Deep Symmetry. The same generation
    /// can send multiple lengths (F22). The play flag can be clear even
    /// while P1 reports play on a nexus (F50).
    /// <https://djl-analysis.deepsymmetry.org/djl-analysis/vcdj.html>
    #[test]
    fn cdj_2000_and_3000_status_layouts_preserve_playback_and_track_identity() {
        let players = Arc::new(Mutex::new(PlayerTable::default()));
        let (events, mut heard) = broadcast::channel(8);
        for (number, model, size, motion) in [
            (1, "CDJ-2000", 0xd0, 0x6a),
            (2, "CDJ-2000nexus", 0xd4, 0x7a),
            (3, "CDJ-2000nexus", 0x11c, 0xfa),
            (4, "CDJ-2000NXS2", 0x124, 0xfa),
            (5, "CDJ-3000", 0x200, 0xfa),
            (6, "CDJ-3000", 0x200, 0xfa),
        ] {
            let legacy = size == 0xd0;
            let mut raw = literature_packet(0x0a, model, number, size);
            raw[0x20] = 3;
            raw[0x24] = number;
            raw[0x28] = 2; // the deck serving the USB stick, not the recipient
            raw[0x29] = Slot::USB.0;
            raw[0x2a] = TrackKind::REKORDBOX.0;
            raw[0x2f] = number;
            raw[0x7b] = PlayState::PLAYING.0;
            raw[0x89] = if legacy { 0 } else { 0xc4 };
            raw[0x8b] = motion;
            raw[0x8c..0x90].copy_from_slice(&Pitch::UNITY.0.to_be_bytes());
            raw[0x92..0x94].copy_from_slice(&12800u16.to_be_bytes());
            raw[0x9f] = 0xff;
            let beat = if legacy { u32::MAX } else { 31 };
            raw[0xa0..0xa4].copy_from_slice(&beat.to_be_bytes());
            observe_status_datagram(&players, &events, &raw, device(17));
            let MonitorEvent::Status(state) = heard.try_recv().unwrap() else {
                panic!("expected status for {model}");
            };
            assert_eq!(state.name.as_str(), model);
            assert_eq!(state.device, device(number));
            let status = state.status.unwrap().status;
            assert!(status.is_playing, "{model} {size:#x}");
            assert_eq!(status.beat, (!legacy).then_some(31));
            let track = status.track.unwrap();
            assert_eq!(track.source_player, device(2));
            assert_eq!(track.id, u32::from(number));
            assert_eq!(track.slot, Slot::USB);
        }
        with_table_mut(&players, |table| {
            assert_eq!(table.players.len(), 6);
            assert_eq!(table.master_number(), None);
        });
    }

    /// Synthetic four-player session. The 700 timings come from cap07, the
    /// original 1000's length from Deep Symmetry and the MK2's 0x05/256
    /// header from AudioDestrukt. See docs/TESTING.md for the sources.
    #[test]
    fn xdj_players_share_usb_without_sharing_transport_or_beat_state() {
        let players = Arc::new(Mutex::new(PlayerTable::default()));
        let (events, mut heard) = broadcast::channel(16);
        let follower_pitch = Pitch(1_107_296); // +5.6%, 125 BPM -> 132 BPM
        for (number, model, size, subtype) in [
            (1, "XDJ-700", 0x11c, 4),
            (2, "XDJ-700", 0x11c, 4),
            (3, "XDJ-1000", 0x11b, 3),
            (4, "XDJ-1000MK2", 0x124, 5),
        ] {
            let mut raw = literature_packet(0x0a, model, number, size);
            raw[0x20] = subtype;
            if number == 3 {
                // Beat Link reports an XDJ-1000 subtracting the 0x24-byte
                // header twice. Keep accepting the complete UDP datagram.
                raw[0x22..0x24].copy_from_slice(&0xd3u16.to_be_bytes());
            }
            raw[0x24] = number;
            raw[0x28] = 1;
            raw[0x29] = Slot::USB.0;
            raw[0x2a] = TrackKind::REKORDBOX.0;
            raw[0x2f] = number;
            raw[0x7b] = PlayState::PLAYING.0;
            raw[0x89] = if number == 1 { 0xe4 } else { 0xd4 };
            let (bpm, pitch) = if number == 2 {
                (12500u16, follower_pitch)
            } else {
                (13200, Pitch::UNITY)
            };
            raw[0x92..0x94].copy_from_slice(&bpm.to_be_bytes());
            for offset in [0x8c, 0x98, 0xc0, 0xc4] {
                raw[offset..offset + 4].copy_from_slice(&pitch.0.to_be_bytes());
            }
            raw[0x9e] = u8::from(number == 1);
            raw[0x9f] = 0xff;
            raw[0xa3] = number;
            raw[0xa6] = number;
            observe_status_datagram(&players, &events, &raw, device(17));
            let MonitorEvent::Status(state) = heard.try_recv().unwrap() else {
                panic!("missing {model} status");
            };
            assert_eq!(state.name.as_str(), model);
            assert_eq!(state.device, device(number));
            assert_eq!(state.is_synced(), Some(number != 1));
            let status = state.status.unwrap().status;
            assert!(status.is_playing);
            assert_eq!(status.beat, Some(u32::from(number)));
            assert!((status.effective_bpm().unwrap() - 132.0).abs() < 0.001);
            let track = state.track().unwrap();
            assert_eq!(track.source_player, device(1));
            assert_eq!(track.slot, Slot::USB);
            assert_eq!(track.id, u32::from(number));
            if number == 1 {
                assert!(
                    matches!(heard.try_recv().unwrap(), MonitorEvent::TempoMaster(Some(master)) if master == device(1))
                );
            }
        }

        // The 700 reports the nominal interval even with pitch applied.
        let mut beat = literature_packet(0x28, "XDJ-700", 2, 0x60);
        for (field, ms) in beat[0x24..0x3c]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip([480u32, 960, 1440, 1920, 3360, 3840])
        {
            *field = ms.to_be_bytes();
        }
        beat[0x3c..0x54].fill(0xff);
        beat[0x54..0x58].copy_from_slice(&follower_pitch.0.to_be_bytes());
        beat[0x5a..0x5c].copy_from_slice(&12500u16.to_be_bytes());
        beat[0x5c] = 2;
        beat[0x5f] = 2;
        observe_beat_datagram(&players, &events, &beat, Some(device(17)));
        let MonitorEvent::Beat(state) = heard.try_recv().unwrap() else {
            panic!("missing XDJ-700 beat");
        };
        assert_eq!(state.device, device(2));
        assert_eq!(state.track().unwrap().id, 2);
        assert_eq!(state.beat_in_bar().map(BeatInBar::get), Some(2));
        assert!((state.effective_bpm().unwrap() - 132.0).abs() < 0.001);
        let packet = state.beat.unwrap().beat;
        assert_eq!(packet.timings.next_beat, Some(Duration::from_millis(480)));
        assert_eq!(packet.beat_interval().unwrap().as_millis(), 454);
        with_table_mut(&players, |table| {
            assert_eq!(table.players.len(), 4);
            assert_eq!(table.master_number(), Some(device(1)));
            assert!(
                table
                    .state(device(4), Instant::now())
                    .unwrap()
                    .beat
                    .is_none()
            );
        });
    }

    /// The shared 50001/50002 header: magic, kind, name, `0x01`, subtype,
    /// sender and the body length, in a buffer of `len` bytes.
    fn literature_packet(kind: u8, name: &str, sender: u8, len: usize) -> Vec<u8> {
        let mut raw = vec![0u8; len];
        raw[..10].copy_from_slice(b"Qspt1WmJOL");
        raw[0x0a] = kind;
        raw[0x0b..0x0b + name.len()].copy_from_slice(name.as_bytes());
        raw[0x1f] = 0x01;
        raw[0x21] = sender;
        let body = u16::try_from(len - 0x24).expect("a short packet");
        raw[0x22..0x24].copy_from_slice(&body.to_be_bytes());
        raw
    }

    /// A DJM's channels-on-air packet, four-channel form.
    fn channels_on_air(on: [bool; 4]) -> ChannelsOnAir {
        let mut raw = literature_packet(0x03, "DJM-2000nexus", 0x21, 0x2d);
        for (index, flag) in on.iter().enumerate() {
            raw[0x24 + index] = u8::from(*flag);
        }
        ChannelsOnAir::parse(&raw).expect("an on-air packet")
    }

    /// A DJM's status: master or not, and the handoff byte.
    fn mixer_status(master: bool, handoff: u8) -> MixerStatus {
        let mut raw = literature_packet(0x29, "DJM-2000nexus", 0x21, 0x38);
        raw[0x24] = 0x21;
        raw[0x27] = if master { 0xf0 } else { 0xd0 };
        raw[0x28..0x2c].copy_from_slice(&Pitch::UNITY.0.to_be_bytes());
        raw[0x36] = handoff;
        MixerStatus::parse(&raw).expect("a mixer status")
    }

    /// A CDJ-3000's absolute position: playhead in ms, 245 s track.
    fn absolute_position(number: u8, playhead_ms: u32) -> AbsolutePosition {
        let mut raw = literature_packet(0x0b, "CDJ-3000", number, 0x3c);
        raw[0x1f] = 0x02;
        raw[0x24..0x28].copy_from_slice(&245u32.to_be_bytes());
        raw[0x28..0x2c].copy_from_slice(&playhead_ms.to_be_bytes());
        raw[0x38..0x3c].copy_from_slice(&1280u32.to_be_bytes());
        AbsolutePosition::parse(&raw).expect("a position packet")
    }

    fn on_air_status(number: u8, on_air: bool) -> CdjStatus {
        let mut raw = status_from(number, PlayState::PLAYING.0, false, 182).into_bytes();
        if on_air {
            raw[0x89] |= StatusFlags::ON_AIR;
        } else {
            raw[0x89] &= !StatusFlags::ON_AIR;
        }
        CdjStatus::parse(&raw).expect("a status packet")
    }

    #[test]
    fn a_decks_on_air_flag_is_reported_and_its_change_is_an_event() {
        let mut table = PlayerTable::default();
        let now = Instant::now();
        assert_eq!(table.on_air(device(2), now), None, "nothing heard yet");
        table.observe_status(&on_air_status(2, true), now);
        assert_eq!(
            table.on_air(device(2), now),
            None,
            "without a mixer the flag says nothing"
        );
        assert!(
            table
                .observe_status(&on_air_status(2, false), now)
                .is_empty(),
            "nor does its change: on air stays unknown"
        );
        // A DJM's beats are enough to know a mixer is there.
        table.observe_beat(&beat_at(0x21, 1), now);
        assert_eq!(table.on_air(device(2), now), Some(false));
        assert!(
            table
                .observe_status(&on_air_status(2, false), now)
                .is_empty(),
            "unchanged"
        );
        let events = table.observe_status(&on_air_status(2, true), now);
        assert!(
            matches!(events.as_slice(), [MonitorEvent::Status(state)] if state.device == device(2)),
            "only the flag changed, and that is an event: {events:?}"
        );
        assert_eq!(table.on_air(device(2), now), Some(true));
        let stale = now + STATUS_STALE_AFTER + Duration::from_millis(1);
        assert_eq!(table.on_air(device(2), stale), None, "goes with its status");
    }

    #[test]
    fn a_mixers_on_air_packet_wins_and_reports_the_players_it_changed() {
        let mut table = PlayerTable::default();
        let now = Instant::now();
        table.observe_status(&on_air_status(1, false), now);
        table.observe_status(&on_air_status(2, false), now);
        let events = table.observe_on_air(&channels_on_air([true, false, false, false]), now);
        let changed: Vec<_> = events.iter().filter_map(MonitorEvent::device).collect();
        assert_eq!(changed, vec![device(1)], "only player 1 changed");
        assert_eq!(table.on_air(device(1), now), Some(true), "the mixer's word");
        assert_eq!(table.on_air(device(2), now), Some(false));
        assert_eq!(
            table.on_air(device(3), now),
            Some(false),
            "channel 3 is described even with no deck heard on it"
        );
        assert_eq!(table.on_air(device(5), now), None, "a four-channel mixer");
        assert!(
            table.players.contains_key(&device(0x21)),
            "the mixer is heard from"
        );
        let later = now + STATUS_STALE_AFTER + Duration::from_millis(1);
        table.observe_status(&on_air_status(1, false), later);
        assert_eq!(
            table.on_air(device(1), later),
            Some(false),
            "a stale mixer packet gives way to the deck's own flag"
        );
    }

    #[test]
    fn a_mixer_holding_master_stays_master_while_it_beats() {
        let mut table = PlayerTable::default();
        let start = Instant::now();
        let mixer = device(0x21);
        table.observe_beat(&beat_at(0x21, 1), start);
        table.observe_status(&status_from(2, PlayState::PLAYING.0, true, 182), start);
        table.observe_status(&yielding_status(2, 0x21), start);
        assert_eq!(table.master_number(), Some(mixer), "handed to the DJM");
        table.observe_status(&status_from(2, PlayState::PLAYING.0, false, 182), start);
        assert_eq!(table.master_number(), Some(mixer));

        // Seven seconds on, with only the mixer's beats to go by.
        let mut now = start;
        for _ in 0..14 {
            now += Duration::from_millis(500);
            table.observe_beat(&beat_at(0x21, 1), now);
            assert!(
                table
                    .reap(now)
                    .iter()
                    .all(|event| !matches!(event, MonitorEvent::TempoMaster(_))),
                "never lost while it beats"
            );
        }
        assert_eq!(table.fresh_master(now), Some(mixer));

        let silent = now + STATUS_STALE_AFTER + Duration::from_millis(1);
        assert!(
            table
                .reap(silent)
                .contains(&MonitorEvent::TempoMaster(None)),
            "a silent mixer loses it like anyone else"
        );
    }

    #[test]
    fn a_decks_beats_do_not_refresh_its_master_claim() {
        // Only a mixer's: a deck refreshes its claim with status, and a deck
        // whose status has stopped arriving is not known to be master.
        let mut table = PlayerTable::default();
        let start = Instant::now();
        table.observe_status(&status_from(2, PlayState::PLAYING.0, true, 182), start);
        let later = start + STATUS_STALE_AFTER + Duration::from_millis(1);
        table.observe_beat(&beat_at(2, 1), later);
        assert_eq!(table.fresh_master(later), None);
    }

    #[test]
    fn a_mixer_status_names_a_master_no_deck_mentioned() {
        // The mixer was master before we started: no deck will ever hand it
        // over in front of us, so its own status is the only way to know.
        let mut table = PlayerTable::default();
        let now = Instant::now();
        let event = table.observe_mixer_status(&mixer_status(true, 0xff), now);
        assert_eq!(event, Some(MonitorEvent::TempoMaster(Some(device(0x21)))));
        assert_eq!(table.fresh_master(now), Some(device(0x21)));
        assert!(
            table
                .observe_mixer_status(&mixer_status(true, 0xff), now)
                .is_none(),
            "repeated: no event"
        );

        table.observe_status(&status_from(3, PlayState::PLAYING.0, false, 7), now);
        let event = table.observe_mixer_status(&mixer_status(true, 3), now);
        assert_eq!(
            event,
            Some(MonitorEvent::TempoMaster(Some(device(3)))),
            "handing over to a deck it has heard"
        );
        let event = table.observe_mixer_status(&mixer_status(false, 0xff), now);
        assert_eq!(event, None, "the mixer letting go does not unseat deck 3");
    }

    #[test]
    fn a_cdj_3000_position_is_reported_until_it_goes_stale() {
        let mut table = PlayerTable::default();
        let now = Instant::now();
        assert_eq!(table.position(device(3), now), None);
        table.observe_position(&absolute_position(3, 61_234), now);
        let (position, age) = table.position(device(3), now).expect("a position");
        assert_eq!(position.playhead, Duration::from_millis(61_234));
        assert_eq!(position.track_length, Duration::from_secs(245));
        assert_eq!(age, Duration::ZERO);
        assert!(
            table.players.contains_key(&device(3)),
            "the deck is heard from"
        );
        let stale = now + POSITION_STALE_AFTER + Duration::from_millis(1);
        assert_eq!(table.position(device(3), stale), None);
    }

    #[test]
    fn literature_packets_arrive_through_the_datagram_paths() {
        let players = Arc::new(Mutex::new(PlayerTable::default()));
        let (events, mut heard) = broadcast::channel(16);
        let ours = device(4);

        let mut position = literature_packet(0x0b, "CDJ-3000", 3, 0x3c);
        position[0x28..0x2c].copy_from_slice(&5_000u32.to_be_bytes());
        observe_beat_datagram(&players, &events, &position, Some(ours));
        let now = Instant::now();
        let seen = with_table_mut(&players, |table| table.position(device(3), now));
        assert_eq!(
            seen.map(|(position, _)| position.playhead),
            Some(Duration::from_secs(5))
        );
        assert!(heard.try_recv().is_err(), "a position is not an event");

        let mut mixer = literature_packet(0x29, "DJM-2000nexus", 0x21, 0x38);
        mixer[0x27] = 0xf0;
        mixer[0x36] = 0xff;
        observe_status_datagram(&players, &events, &mixer, ours);
        assert_eq!(
            heard.try_recv().ok(),
            Some(MonitorEvent::TempoMaster(Some(device(0x21)))),
            "a mixer status is decoded on the status path"
        );
    }
}
