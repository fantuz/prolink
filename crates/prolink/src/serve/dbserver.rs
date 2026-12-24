// SPDX-License-Identifier: GPL-3.0-only

//! The dbserver **server**: what makes a local rekordbox medium browsable from
//! a real CDJ's LINK screen.
//!
//! Every reference project in this space is a *consumer* — grepping all seven
//! for a TCP listener turns up an OBS overlay and an HTTP API, and nothing that
//! answers a dbserver query. So the shapes here were settled by replaying real
//! deck-to-deck sessions out of the capture corpus and matching what the other
//! deck sent, request type by request type.
//!
//! Two listeners, mirroring a real player:
//!
//! - **TCP [`PORT_QUERY_PORT`]**, answering the fixed nineteen-byte query with
//!   the port our dbserver is actually on. The port is nominally dynamic, which
//!   is what that port exists to say; both reference captures answer
//!   [`PORT`], and so do we when we can bind it.
//! - **the dbserver port**, one task per connection, holding that connection's
//!   menu state — because the protocol *is* stateful. A menu request
//!   establishes a result set and the `0x3000` render that follows pages
//!   through it.
//!
//! # Menus are keyed on `(descriptor, item count)`, not the count alone
//!
//! A deck does not browse one menu at a time. It dips into a metadata menu for
//! the highlighted track and then resumes a 692-item list at the next offset
//! **without re-issuing the menu request**, so several result sets have to be
//! held at once. Keying on the count alone worked until a metadata reply became
//! thirteen items and collided with a thirteen-track album, at which point
//! browsing that album served metadata for every page (F27, then F41). The
//! descriptor supplies the missing bit: its menu-target byte separates the list
//! being scrolled (`M=1`) from the transient menu dipped into (`M=2`), and it
//! is present in both the menu request and the render.
//!
//! The table is bounded — see [`MAX_PENDING_MENUS`] — because a connection that
//! never forgets a result set is a connection that grows for as long as a DJ
//! browses.
//!
//! # `0x0001` draws no reply at all, and must not discard state
//!
//! "Done with that menu, release it" is the natural reading of `MENU_CLOSE` and
//! acting on it is a bug: a deck sends it *while still scrolling* the list it is
//! supposedly finished with, so honouring it destroys the result set mid-scroll
//! (F16, F27). Reply with nothing, discard nothing.
//!
//! # The medium is resolved per message, never per connection
//!
//! A player browsing two media on the same peer opens **one** dbserver
//! connection and tells them apart purely by the descriptor's slot byte (F37).
//! Caching the medium on the connection serves the wrong library the moment the
//! DJ switches slots.
//!
//! # Never answer an unknown request with an error
//!
//! Answering `0x3e03` with `0x4003` made a deck fetch our root menu, render
//! every category, and then disconnect without opening one of them (F25). An
//! error and an empty folder are indistinguishable on a CDJ's screen, so the
//! cost of a refusal is unbounded and the cost of an empty acknowledgement is
//! one blank list. Three undocumented requests are answered explicitly —
//! `0x3e03` with the `0x4b02` a real player sends, `0x3100` and `0x3d03` with a
//! bare `SUCCESS` — and **everything else this module does not understand is
//! answered `SUCCESS[type, 0]`**, which is a shape real hardware also uses and
//! is never a refusal.
//!
//! # Starting one
//!
//! ```no_run
//! # async fn example() -> prolink::Result<()> {
//! use std::sync::{Arc, Mutex};
//! use prolink::serve::dbserver::{DbServer, DbServerConfig};
//! use prolink::serve::{Medium, ServedSlot};
//!
//! let usb = Arc::new(Medium::from_volume("/Volumes/DJ".as_ref(), ServedSlot::USB)?);
//! let sd = Arc::new(Medium::from_volume("/Volumes/SD".as_ref(), ServedSlot::SD)?);
//! let server = DbServer::start(DbServerConfig::default(), [usb, sd]).await?;
//! println!("browsable on {}", server.port());
//! # Ok(())
//! # }
//! ```

mod analysis;
mod keys;
mod link_export;
mod menu;
mod plain;

use std::collections::{BTreeMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use prolink_proto::dbserver::{
    self, Descriptor, Field, MAX_RENDER_BATCH, MenuItem, Message, MessageKind, PORT,
    PORT_QUERY_PORT, PREAMBLE,
};
use prolink_proto::{BrowsableDeviceNumber, DeviceNumber, Slot};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{AbortHandle, JoinHandle, JoinSet};
use tracing::{debug, info, warn};

use crate::interface::Interface;
use crate::serve::medium::{Medium, ServedSlot};
use crate::serve::player::MediaSet;
use crate::socket;
use crate::virtual_cdj::LoadedTracks;
use crate::{Error, Result};

/// How many result sets one connection holds before the oldest is dropped.
///
/// Not a protocol limit. A deck interleaves a handful at most — the list it is
/// scrolling, the metadata menu it dips into, and the preview pane — but the
/// key includes the item count, so a DJ scrolling through albums of every size
/// mints a new key per album. Without a bound the table grows for the life of
/// the connection; with one this size, nothing a deck has been observed to do
/// comes close to evicting a set it still wants.
pub const MAX_PENDING_MENUS: usize = 32;

/// How much of a connection is read at once.
const READ_CHUNK: usize = 16 * 1024;

/// A DJ may leave a complete browsing session idle. Only incomplete reads
/// and blocked writes have a deadline.
const IO_DEADLINE: Duration = Duration::from_secs(10);

/// Enough for all decks and their port lookups, without leaving an unbounded
/// set of detached sockets after repeated disconnects.
///
/// At the limit the session that has been idle longest is closed to make room
/// (see `spawn_connections`): a deck that lost power leaves a half-open
/// connection behind, and refusing the deck's own reconnection in favour of
/// its ghost would end browsing until keepalive noticed.
const MAX_CONNECTIONS_PER_LISTENER: usize = 32;

/// The most a dbserver client may have sent us without completing a message.
///
/// A request is a few hundred bytes; the largest a deck sends is well under a
/// kilobyte. The decoder will accept up to twelve 16 MiB blobs, so without a
/// cap one connection could pin about 200 MB by never finishing its message.
/// Past this the session is dropped — there is no frame boundary to recover
/// at — and the deck reconnects. The client side has its own, larger cap for
/// replies, which really can be megabytes.
const MAX_REQUEST_BUFFER: usize = 1024 * 1024;

/// How long a listener waits after an accept error that is not the client's
/// doing (out of descriptors, say) before trying again.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// How to present the dbserver.
#[derive(Clone, Debug)]
pub struct DbServerConfig {
    /// The number we announce ourselves as, which is what the reply to
    /// `INTRODUCE` carries.
    ///
    /// A [`BrowsableDeviceNumber`] because a device outside 1–4 is never
    /// offered as a browse source and so is never asked for a dbserver
    /// connection at all (F45); serving from one is not a thing that can go
    /// wrong, it is a thing that never happens.
    pub device: BrowsableDeviceNumber,
    /// The address to listen on.
    pub address: Ipv4Addr,
    /// The interface to take connections from, or `None` for every one.
    ///
    /// A player's own, the one it announces on, as its NFS sockets are
    /// pinned to it: a deck is often on a Wi-Fi network too, which has no
    /// business browsing its sticks. `None` is for tests on the loopback.
    pub interface: Option<Interface>,
    /// The port to serve dbserver on, or 0 for an ephemeral one.
    ///
    /// [`PORT`] by default, which is what every deck we have seen answers the
    /// port query with. If it is taken, an ephemeral port is used instead and
    /// the port query announces that — which is the whole reason the port query
    /// exists.
    pub port: u16,
    /// The port to answer the port query on, or `None` not to.
    ///
    /// Fixed at [`PORT_QUERY_PORT`]. Without it a deck never learns where our
    /// dbserver is and never connects, so this is only optional for tests.
    pub query_port: Option<u16>,
}

impl Default for DbServerConfig {
    #[expect(
        clippy::unwrap_used,
        reason = "1 is a browsable device number by inspection, and `Option` has no const unwrap \
                  to prove it with instead"
    )]
    fn default() -> Self {
        Self {
            device: BrowsableDeviceNumber::new(1).unwrap(),
            address: Ipv4Addr::UNSPECIFIED,
            interface: None,
            port: PORT,
            query_port: Some(PORT_QUERY_PORT),
        }
    }
}

/// A dbserver serving one medium per slot.
#[derive(Debug)]
pub struct DbServer {
    shared: Arc<Shared>,
    port: u16,
    query_port: Option<u16>,
    tasks: Vec<JoinHandle<()>>,
}

/// The tracks each deck has tagged, per medium.
///
/// Lives here rather than on a [`Session`] because a deck tags on one
/// connection and opens the TAG LIST on another — a per-connection list would
/// be empty every time it was asked for.
///
/// In memory only, and deliberately: a real deck writes its tag list back to
/// the medium, and this server treats the medium as read-only. The list is
/// therefore lost when the server stops, which is the documented behaviour
/// rather than an omission.
#[derive(Debug, Default)]
struct TagLists {
    /// `(requesting device, slot)` → the track ids it tagged, in tag order.
    by_device: Mutex<BTreeMap<(u8, Slot), Vec<u32>>>,
}

impl TagLists {
    /// Add a track, or remove it when `add` is false. Returns nothing: the
    /// deck's reply is a bare acknowledgement either way.
    fn set(&self, device: u8, slot: Slot, track: u32, add: bool) {
        let Ok(mut lists) = self.by_device.lock() else {
            return;
        };
        let list = lists.entry((device, slot)).or_default();
        match (add, list.iter().position(|&id| id == track)) {
            // Tagging a track already tagged leaves the order alone, so a deck
            // that repeats the request does not shuffle its own list.
            (true, None) => list.push(track),
            (false, Some(at)) => {
                list.remove(at);
            }
            _ => {}
        }
    }

    /// Empty one deck's tag list on one medium.
    fn clear(&self, device: u8, slot: Slot) {
        if let Ok(mut lists) = self.by_device.lock() {
            lists.remove(&(device, slot));
        }
    }

    /// One deck's tagged track ids on one medium.
    fn get(&self, device: u8, slot: Slot) -> Vec<u32> {
        self.by_device
            .lock()
            .ok()
            .and_then(|lists| lists.get(&(device, slot)).cloned())
            .unwrap_or_default()
    }
}

/// A player retains its number. A computer binds before joining, and can
/// lose or change its number while the sockets are still open.
#[derive(Debug)]
enum Identity {
    Player(BrowsableDeviceNumber),
    Computer {
        device: Arc<AtomicU8>,
        peer: Arc<AtomicU32>,
    },
}

impl Identity {
    fn number(&self) -> Option<DeviceNumber> {
        match self {
            Self::Player(number) => Some(number.number()),
            Self::Computer { device, .. } => DeviceNumber::new(device.load(Ordering::Acquire)),
        }
    }

    fn allows(&self, address: SocketAddr) -> bool {
        match self {
            Self::Player(_) => true,
            Self::Computer { peer, .. } => {
                let SocketAddr::V4(address) = address else {
                    return false;
                };
                !address.ip().is_unspecified()
                    && peer.load(Ordering::Acquire) == u32::from(*address.ip())
                    && self.number().is_some()
            }
        }
    }
}

/// Everything a connection task needs, and nothing it may mutate.
#[derive(Debug)]
struct Shared {
    device: Identity,
    /// What each deck has tagged. The one piece of mutable server state, and
    /// the reason it is behind a lock rather than owned by a connection.
    tags: TagLists,
    /// What each deck has loaded from us, so its row can be marked (F55).
    /// Shared with the [`crate::virtual_cdj::VirtualCdj`] that fills it; a
    /// dbserver started without one simply marks nothing.
    loaded: Arc<LoadedTracks>,
    /// What we are serving. The registry itself, not a copy of it: media are
    /// mounted and unmounted while the server runs, and a snapshot taken at
    /// start would answer for a stick that has since been pulled.
    ///
    /// Resolved per *message* and never cached on a connection (F37).
    media: Arc<MediaSet>,
    /// When the server started, for the prefix word the beat grid and detail
    /// waveform carry — which must be non-zero and must not go backwards (F33).
    started: Instant,
}

impl Shared {
    fn computer(&self) -> bool {
        matches!(self.device, Identity::Computer { .. })
    }

    fn push(&self, out: &mut Vec<u8>, message: &Message) {
        let frame = if self.computer() {
            message.encode_link_reply()
        } else {
            message.encode()
        };
        out.extend_from_slice(&frame);
    }

    /// The medium a request is about, from its descriptor's slot byte.
    ///
    /// Falls back to the only medium we have when the slot names something
    /// else, which keeps a single-slot server answering a request that names
    /// any slot — a deck asks about the slot it thinks it is browsing, and a
    /// unit with one medium has nothing else to offer. With two media there is
    /// no such licence: the slot byte is the only thing distinguishing them.
    fn medium(&self, slot: Slot) -> Option<Arc<Medium>> {
        if let Some(medium) = self.media.get(slot) {
            return Some(medium);
        }
        let mut media = self.media.all().into_iter();
        match (media.next(), media.next()) {
            (Some(only), None) => Some(only),
            _ => None,
        }
    }
}

impl DbServer {
    /// Start a computer-role server on just the selected USB adapter. The
    /// join owns `device` and `peer` (IPv4 as a `u32`). Both must be nonzero
    /// to accept queries. Failing to bind the fixed port query is fatal.
    #[expect(
        clippy::unused_async,
        reason = "listener setup requires a Tokio runtime, as in start_watching"
    )]
    pub(super) async fn start_link_export(
        medium: Arc<Medium>,
        interface: &Interface,
        device: Arc<AtomicU8>,
        peer: Arc<AtomicU32>,
    ) -> Result<Self> {
        let query = socket::listen(
            interface.ip,
            PORT_QUERY_PORT,
            Some(interface),
            "binding the Link Export port query",
        )?;
        let listener = bind(interface.ip, PORT, Some(interface))?;
        let port = local_port(&listener)?;
        let shared = Arc::new(Shared {
            device: Identity::Computer { device, peer },
            tags: TagLists::default(),
            loaded: Arc::new(LoadedTracks::default()),
            media: Arc::new(MediaSet::new([medium])),
            started: Instant::now(),
        });
        let tasks = vec![
            spawn_dbserver(listener, Arc::clone(&shared)),
            spawn_port_query(query, port, Arc::clone(&shared)),
        ];
        Ok(Self {
            shared,
            port,
            query_port: Some(PORT_QUERY_PORT),
            tasks,
        })
    }

    /// Bind both listeners and start serving.
    ///
    /// Two media on one server rather than two servers: a player browsing both
    /// opens a single connection and names the slot in every request (F37).
    /// A second medium in a slot already given one replaces it.
    pub async fn start(
        config: DbServerConfig,
        media: impl IntoIterator<Item = Arc<Medium>>,
    ) -> Result<Self> {
        Self::start_watching(
            config,
            Arc::new(MediaSet::new(media)),
            Arc::new(LoadedTracks::default()),
        )
        .await
    }

    /// Start one that marks the loaded track's row.
    ///
    /// `loaded` comes from the [`crate::virtual_cdj::VirtualCdj`] announcing
    /// for this server. Without it no row is marked, and a browsing deck has
    /// no reference key — the key-matching indicator stays dark on every row
    /// (F55).
    #[expect(
        clippy::unused_async,
        reason = "spawns tasks and registers its listeners with tokio, so it needs a runtime; \
                  async is how that is documented at the call site, as for the NFS server"
    )]
    pub async fn start_watching(
        config: DbServerConfig,
        media: Arc<MediaSet>,
        loaded: Arc<LoadedTracks>,
    ) -> Result<Self> {
        let interface = config.interface.as_ref();
        let listener = bind(config.address, config.port, interface)?;
        let port = local_port(&listener)?;
        let shared = Arc::new(Shared {
            device: Identity::Player(config.device),
            tags: TagLists::default(),
            loaded: Arc::clone(&loaded),
            media,
            started: Instant::now(),
        });

        let mut tasks = vec![spawn_dbserver(listener, Arc::clone(&shared))];
        let query_port = match config.query_port {
            None => None,
            Some(wanted) => match socket::listen(
                config.address,
                wanted,
                interface,
                "binding the dbserver port-query port",
            ) {
                Ok(listener) => {
                    let bound = local_port(&listener)?;
                    tasks.push(spawn_port_query(listener, port, Arc::clone(&shared)));
                    Some(bound)
                }
                Err(error) => {
                    // Fatal in practice, and worth saying so: a deck that
                    // cannot ask where our dbserver is will never connect to
                    // it. Not an error, because everything else still works and
                    // another tool holding 12523 is a situation a DJ can fix.
                    warn!(
                        %error,
                        port = wanted,
                        "could not answer the dbserver port query; players will not find us"
                    );
                    None
                }
            },
        };

        info!(
            port,
            query_port,
            device = %config.device,
            slots = shared.media.len(),
            "dbserver listening"
        );
        Ok(Self {
            shared,
            port,
            query_port,
            tasks,
        })
    }

    /// The port dbserver connections are accepted on.
    ///
    /// Not necessarily [`PORT`]: if that was taken we bound an ephemeral port,
    /// and this is what the port query announces.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The port the port query is answered on, or `None` if it could not be
    /// bound.
    pub fn query_port(&self) -> Option<u16> {
        self.query_port
    }

    /// The slots this server has a medium for, as of now.
    pub fn slots(&self) -> Vec<ServedSlot> {
        self.shared
            .media
            .all()
            .iter()
            .map(|medium| medium.slot())
            .collect()
    }

    /// Abort active client tasks and wait for both listening sockets to close.
    pub async fn shutdown(mut self) {
        for task in &self.tasks {
            task.abort();
        }
        for task in self.tasks.drain(..) {
            let _ = task.await;
        }
    }
}

impl Drop for DbServer {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// Bind the dbserver listener, falling back to an ephemeral port.
///
/// The dbserver port is nominally dynamic — that is what the port query is for
/// — so failing to take 1051 because rekordbox or a second copy of this library
/// already holds it is not a reason to refuse to serve.
///
/// The port query has none: a query listener on a port nobody asks about
/// answers nothing.
fn bind(address: Ipv4Addr, port: u16, interface: Option<&Interface>) -> Result<TcpListener> {
    match socket::listen(address, port, interface, "binding the dbserver port") {
        Ok(listener) => Ok(listener),
        Err(_) if port != 0 => {
            debug!(port, "port taken; falling back to an ephemeral one");
            socket::listen(address, 0, interface, "binding an ephemeral dbserver port")
        }
        Err(error) => Err(error),
    }
}

fn local_port(listener: &TcpListener) -> Result<u16> {
    match listener
        .local_addr()
        .map_err(Error::io("reading a listener's address"))?
    {
        SocketAddr::V4(address) => Ok(address.port()),
        SocketAddr::V6(address) => Ok(address.port()),
    }
}

/// Answer the fixed nineteen-byte port query with the port we are serving on.
///
/// The player role accepts any nonempty query. The computer role requires
/// the complete request from the joined RX3, even across TCP segments.
fn spawn_port_query(listener: TcpListener, port: u16, shared: Arc<Shared>) -> JoinHandle<()> {
    // Never marked idle, so never evicted: a lookup is answered or abandoned
    // within one I/O deadline anyway.
    spawn_connections(
        listener,
        MAX_CONNECTIONS_PER_LISTENER,
        Some(Arc::clone(&shared)),
        move |mut stream, peer, _| {
            let shared = Arc::clone(&shared);
            async move {
                let mut request = [0u8; dbserver::PORT_QUERY.len()];
                let valid = if shared.computer() {
                    bounded_io(
                        stream.read_exact(&mut request),
                        "reading a Link Export port query",
                    )
                    .await
                    .is_ok()
                        && request == dbserver::PORT_QUERY
                        && shared.device.allows(peer)
                } else {
                    matches!(bounded_io(stream.read(&mut request), "reading a dbserver port query").await, Ok(n) if n != 0)
                };
                if valid
                    && bounded_io(
                        stream.write_all(&dbserver::encode_port_reply(port)),
                        "answering a dbserver port query",
                    )
                    .await
                    .is_ok()
                {
                    debug!(%peer, port, "told a peer where our dbserver is");
                }
            }
        },
    )
}

/// Accept dbserver connections, one task each.
fn spawn_dbserver(listener: TcpListener, shared: Arc<Shared>) -> JoinHandle<()> {
    spawn_connections(
        listener,
        MAX_CONNECTIONS_PER_LISTENER,
        Some(Arc::clone(&shared)),
        move |stream, peer, activity| {
            let shared = Arc::clone(&shared);
            async move {
                info!(%peer, "dbserver client connected");
                if let Err(error) = serve(stream, peer, &shared, &activity).await {
                    debug!(%peer, %error, "dbserver connection ended");
                }
                info!(%peer, "dbserver client disconnected");
            }
        },
    )
}

/// Whether a session is waiting for its client's next request, and since when.
///
/// Only an idle session can be a ghost. A busy one — mid-handshake, part-way
/// through a request, or writing a reply — has [`IO_DEADLINE`] on every read and
/// write, so it ends by itself; an idle one waits as long as the DJ does.
#[derive(Debug, Default)]
struct Activity {
    idle_since: Mutex<Option<Instant>>,
}

impl Activity {
    /// The session is about to wait for a new request.
    fn idle(&self) {
        if let Ok(mut since) = self.idle_since.lock() {
            *since = Some(Instant::now());
        }
    }

    /// The session has something to do.
    fn busy(&self) {
        if let Ok(mut since) = self.idle_since.lock() {
            *since = None;
        }
    }

    fn idle_since(&self) -> Option<Instant> {
        self.idle_since.lock().ok().and_then(|since| *since)
    }
}

/// An accepted connection, as the accept loop keeps track of it.
#[derive(Debug)]
struct Tracked {
    peer: SocketAddr,
    task: AbortHandle,
    activity: Arc<Activity>,
}

/// The session to close for a newcomer: the one idle longest, or none if every
/// session is busy. Ties go to the earliest accepted.
fn longest_idle(sessions: &[Tracked]) -> Option<usize> {
    sessions
        .iter()
        .enumerate()
        .filter_map(|(at, session)| session.activity.idle_since().map(|since| (at, since)))
        .min_by_key(|&(_, since)| since)
        .map(|(at, _)| at)
}

/// Accept connections, one task each, at most `limit` at a time.
///
/// At the limit the session idle longest is closed to make room, with a
/// warning; if every session is busy the newcomer is refused instead, since a
/// busy session ends by itself within an I/O deadline.
fn spawn_connections<F, Fut>(
    listener: TcpListener,
    limit: usize,
    access: Option<Arc<Shared>>,
    handle: F,
) -> JoinHandle<()>
where
    F: Fn(TcpStream, SocketAddr, Arc<Activity>) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    tokio::spawn(async move {
        // Dropping the listener task drops this JoinSet, aborting accepted
        // sessions as well as the accept loop during eject or startup failure.
        let mut clients = JoinSet::new();
        // What counts towards the limit. Not `clients.len()`: an evicted task
        // stays in the set until it is reaped, and counting it would evict a
        // second session for one newcomer.
        let mut sessions: Vec<Tracked> = Vec::new();
        let mut failures: u32 = 0;
        loop {
            tokio::select! {
                _ = clients.join_next(), if !clients.is_empty() => {}
                accepted = listener.accept() => {
                    // A failed accept used to end browsing for the session. A
                    // client that reset before we took it is routine; running
                    // out of descriptors passes once sessions close, so wait
                    // a little and keep listening.
                    let (stream, peer) = match accepted {
                        Ok(accepted) => accepted,
                        Err(error) if socket::is_transient(&error) => {
                            debug!(%error, "dbserver accept: client went away");
                            continue;
                        }
                        Err(error) => {
                            failures = failures.saturating_add(1);
                            if failures == 1 || failures.is_multiple_of(100) {
                                warn!(%error, failures, "dbserver accept failed; retrying");
                            }
                            tokio::time::sleep(ACCEPT_BACKOFF).await;
                            continue;
                        }
                    };
                    failures = 0;
                    if access.as_ref().is_some_and(|shared| !shared.device.allows(peer)) {
                        continue;
                    }
                    sessions.retain(|session| !session.task.is_finished());
                    if sessions.len() >= limit {
                        let Some(at) = longest_idle(&sessions) else {
                            warn!(%peer, limit, "dbserver listener full of busy sessions; refused a connection");
                            continue;
                        };
                        let evicted = sessions.remove(at);
                        evicted.task.abort();
                        warn!(
                            %peer,
                            evicted = %evicted.peer,
                            idle = ?evicted.activity.idle_since().map(|since| since.elapsed()),
                            limit,
                            "dbserver listener full; closed the longest-idle session to make room"
                        );
                    }
                    let activity = Arc::new(Activity::default());
                    let connection = handle(stream, peer, Arc::clone(&activity));
                    let task = if let Some(shared) = access.as_ref().filter(|s| s.computer()) {
                        clients.spawn(while_joined(Arc::clone(shared), peer, connection))
                    } else {
                        clients.spawn(connection)
                    };
                    sessions.push(Tracked { peer, task, activity });
                }
            }
        }
    })
}

// The listeners can outlive a borrowed Link Export run. Close even an idle
// session or a partial port query without waiting for the next request.
async fn while_joined(shared: Arc<Shared>, peer: SocketAddr, connection: impl Future<Output = ()>) {
    let revoked = async {
        while shared.device.allows(peer) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::select! {
        biased;
        () = revoked => {}
        () = connection => {}
    }
}

async fn bounded_io<T>(
    operation: impl Future<Output = std::io::Result<T>>,
    context: &'static str,
) -> Result<T> {
    tokio::time::timeout(IO_DEADLINE, operation)
        .await
        .map_err(|_| Error::io(context)(std::io::ErrorKind::TimedOut.into()))?
        .map_err(Error::io(context))
}

/// One client conversation, from the preamble to the disconnect.
async fn serve(
    mut stream: TcpStream,
    peer: SocketAddr,
    shared: &Shared,
    activity: &Activity,
) -> Result<()> {
    // Small messages, and a render is sixty-six of them; the delay Nagle adds
    // is the difference between a menu that appears and one that crawls.
    let _ = stream.set_nodelay(true);
    // An idle session has no deadline, so a deck that lost power would hold
    // its slot until evicted; keepalive lets the kernel find out first.
    if let Err(error) = socket::keep_alive(&stream) {
        debug!(%error, "could not turn on TCP keepalive for a dbserver client");
    }

    let mut buffer = Vec::with_capacity(READ_CHUNK);
    // The five-byte preamble, exchanged in both directions before any message.
    // A decoder that goes straight for the first magic fails on byte zero.
    while buffer.len() < PREAMBLE.len() {
        if read_more(&mut stream, &mut buffer, true).await? == 0 {
            return Ok(());
        }
    }
    if dbserver::skip_preamble(&buffer).len() == buffer.len() {
        return Err(Error::Protocol(prolink_proto::Error::BadMagic {
            expected: PREAMBLE.as_slice().into(),
            got: buffer.get(..PREAMBLE.len()).unwrap_or_default().into(),
        }));
    }
    buffer.drain(..PREAMBLE.len());
    if !shared.device.allows(peer) {
        return Ok(());
    }
    bounded_io(
        stream.write_all(&PREAMBLE),
        "answering the dbserver preamble",
    )
    .await?;

    let mut session = Session::default();
    let mut out = Vec::new();
    let decode = if shared.computer() {
        Message::decode_link_request
    } else {
        Message::decode
    };
    loop {
        if !shared.device.allows(peer) {
            return Ok(());
        }
        let mut consumed = 0;
        let mut closing = false;
        loop {
            let rest = buffer.get(consumed..).unwrap_or_default();
            match decode(rest) {
                Ok((message, used)) => {
                    consumed += used;
                    debug!(?message, "dbserver request");
                    if session.handle(shared, &message, &mut out) == Flow::Close {
                        closing = true;
                        break;
                    }
                }
                // Running off the end is the expected outcome of trying too
                // early: a dbserver message carries no length prefix, so the
                // only way to know a whole one has arrived is to try.
                Err(error) if error.is_truncated() => break,
                // Anything else means this peer is not speaking the protocol,
                // and since there is no frame boundary to resynchronise on, the
                // only remedy is to drop the connection. The deck reconnects.
                Err(error) => {
                    buffer.drain(..consumed);
                    if shared.device.allows(peer) {
                        flush(&mut stream, &mut out).await?;
                    }
                    return Err(error.into());
                }
            }
        }
        buffer.drain(..consumed);
        if !shared.device.allows(peer) {
            return Ok(());
        }
        flush(&mut stream, &mut out).await?;
        if closing {
            return Ok(());
        }
        if buffer.len() >= MAX_REQUEST_BUFFER {
            warn!(
                peer = ?stream.peer_addr().ok(),
                buffered = buffer.len(),
                "dbserver client sent too much without completing a request; dropping it"
            );
            return Err(Error::Refused {
                what: "a dbserver request",
                detail: format!(
                    "{MAX_REQUEST_BUFFER} bytes arrived without completing one message"
                ),
            });
        }
        let partial = !buffer.is_empty();
        if !partial {
            activity.idle();
        }
        let read = read_more(&mut stream, &mut buffer, partial).await;
        activity.busy();
        if read? == 0 {
            return Ok(());
        }
    }
}

async fn flush(stream: &mut TcpStream, out: &mut Vec<u8>) -> Result<()> {
    if out.is_empty() {
        return Ok(());
    }
    let result = bounded_io(stream.write_all(out), "writing a dbserver reply").await;
    out.clear();
    result
}

/// Append whatever arrived, returning how many bytes that was.
async fn read_more(stream: &mut TcpStream, buffer: &mut Vec<u8>, partial: bool) -> Result<usize> {
    let start = buffer.len();
    buffer.resize(start + READ_CHUNK, 0);
    let read = stream.read(buffer.get_mut(start..).unwrap_or_default());
    let read = if partial {
        bounded_io(read, "finishing a dbserver request").await
    } else {
        read.await
            .map_err(Error::io("reading from a dbserver client"))
    };
    let read = match read {
        Ok(read) => read,
        Err(error) => {
            buffer.truncate(start);
            return Err(error);
        }
    };
    buffer.truncate(start + read);
    Ok(read)
}

/// Whether the connection continues after a message.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Flow {
    Continue,
    Close,
}

/// One connection's menu state.
#[derive(Debug, Default)]
struct Session {
    /// The computer's two-argument handshake selects sixteen-field menu rows.
    extended: bool,
    /// Result sets awaiting render, keyed on `(descriptor, item count)` — see
    /// the module documentation for why the count alone is not enough (F41).
    menus: BTreeMap<(u32, u32), Arc<Vec<MenuItem>>>,
    /// Insertion order, so the bound on [`Session::menus`] can evict the oldest.
    order: VecDeque<(u32, u32)>,
    /// The most recent result set per descriptor, and the most recent of all,
    /// for a client that pages a set we never established. An empty page would
    /// look like a menu that vanished, which is worse than the wrong menu.
    recent: BTreeMap<u32, Arc<Vec<MenuItem>>>,
    last: Arc<Vec<MenuItem>>,
}

impl Session {
    fn handle(&mut self, shared: &Shared, message: &Message, out: &mut Vec<u8>) -> Flow {
        let transaction = message.transaction_id;
        let kind = message.kind;
        // Argument 0 is the descriptor on nearly every request, and its slot
        // byte decides which library answers — per message, never per
        // connection (F37).
        let descriptor = message.descriptor();
        let slot = descriptor.map_or(Slot::NONE, |descriptor| descriptor.slot);
        // Held as an owned handle rather than a borrow: the registry it comes
        // from can change under us between messages, and a request must be
        // answered from the medium it started against.
        let medium = shared.medium(slot);
        let medium = medium.as_deref();
        let Some(number) = shared.device.number() else {
            return Flow::Close;
        };
        if shared.computer() {
            if matches!(kind.0, 0x3201 | 0x3203) {
                // On-air and playback notifications have no reply.
                return Flow::Continue;
            }
            if let Some(reply) = link_export::reply(message, medium) {
                shared.push(out, &reply);
                return Flow::Continue;
            }
        }

        match kind {
            MessageKind::INTRODUCE => {
                // Argument 1 of this one `SUCCESS` is our own player number
                // rather than an item count (F7).
                self.extended = shared.computer() && message.args.len() > 1;
                let reply = if self.extended {
                    Message::new(
                        transaction,
                        kind,
                        [Field::U32(number.get().into()), Field::U32(0x14)],
                    )
                } else {
                    Message::success(transaction, kind, number.get().into())
                };
                shared.push(out, &reply);
                return Flow::Continue;
            }
            MessageKind::DISCONNECT => return Flow::Close,
            // No reply at all, and **no state discarded**: a deck sends
            // `MENU_CLOSE` while still scrolling the list it is supposedly
            // finished with (F16, F27).
            // `0x3001` is the more expensive one to get wrong. A deck sends it
            // about a minute after a load and a real server answers it with
            // nothing; a reply nobody asked for becomes the answer to the
            // `GET_METADATA` that follows, and every reply after that is one
            // behind. See `MessageKind::UNKNOWN_3001`. The three a player sends
            // about a plain file it played are answered the same way, by a CDJ
            // as by us (PLAIN-STICKS.md §7.7).
            kind if kind.expects_no_reply() => return Flow::Continue,
            MessageKind::UNKNOWN_3E03 => {
                shared.push(out, &Message::unknown_3e03_reply(transaction, number));
                return Flow::Continue;
            }
            MessageKind::RENDER_MENU => {
                self.render(shared, message, out);
                return Flow::Continue;
            }
            // A plain file's place among its folder's files, which a player
            // shows as `TRACK 003/007` (PLAIN-STICKS.md §7.1); a bare `SUCCESS`
            // for anything else, as a real deck answers a rekordbox track.
            MessageKind::UNKNOWN_3100 => {
                let place = medium
                    .and_then(Medium::folders)
                    .and_then(|folders| folders.index_in_folder(message.number(1).unwrap_or(0)))
                    .unwrap_or(0);
                shared.push(out, &Message::success(transaction, kind, place));
                return Flow::Continue;
            }
            // Tagging is the one request that changes server state. The reply
            // is a bare acknowledgement carrying zero, exactly as a real deck
            // answers it (F53).
            // "REMOVE ALL TRACKS". Its twin `0x3402` looks identical on the
            // wire and must *not* clear anything (F54).
            MessageKind::TAG_LIST_CLEAR => {
                if let Some(descriptor) = descriptor {
                    shared.tags.clear(descriptor.device.get(), descriptor.slot);
                }
                shared.push(out, &Message::success(transaction, kind, 0));
                return Flow::Continue;
            }
            MessageKind::TAG_LIST_ADD => {
                if let (Some(descriptor), Some(track)) = (descriptor, message.number(1)) {
                    // Argument 2 is `1` in every observed request. Anything
                    // else is read as "untag", which is a guess — see
                    // `MessageKind::TAG_LIST_ADD`.
                    let add = message.number(2) != Some(0);
                    shared
                        .tags
                        .set(descriptor.device.get(), descriptor.slot, track, add);
                }
                shared.push(out, &Message::success(transaction, kind, 0));
                return Flow::Continue;
            }
            _ => {}
        }

        if analysis::is_binary_request(kind)
            && let Some(reply) = analysis::reply(message, medium, shared.started.elapsed())
        {
            shared.push(out, &reply);
            return Flow::Continue;
        }

        // The requesting deck's tag list, so a tagged row can carry its
        // marker in whatever menu it turns up in.
        let tags = descriptor.map_or_else(Vec::new, |descriptor| {
            shared.tags.get(descriptor.device.get(), descriptor.slot)
        });
        let items = if shared.computer() {
            medium.and_then(|m| menu::link_items(message, m.library(), self.extended))
        } else {
            None
        };
        if let Some(items) = items.or_else(|| menu::build(kind, &message.args, medium, &tags)) {
            let count = u32::try_from(items.len()).unwrap_or(u32::MAX);
            let raw = descriptor.map_or(0, Descriptor::to_raw);
            self.remember(raw, count, items);
            shared.push(out, &Message::success(transaction, kind, count));
        } else {
            // Not a menu, and not a request this module understands. A bare
            // acknowledgement, never an error: `0x3100` is answered exactly
            // this way by a real deck, `0x3d03` likewise by inference, and F25
            // is what erroring on the third one cost.
            debug!(?kind, "acknowledged a request we do not implement");
            shared.push(out, &Message::success(transaction, kind, 0));
        }
        Flow::Continue
    }

    /// Remember a result set, evicting the **least recently used** once the
    /// table is full.
    ///
    /// Least recently *used*, not least recently inserted, and the difference
    /// is the whole point. A deck polls a loaded track's metadata every couple
    /// of seconds while it plays, and every poll mints a fresh set. Evicting by
    /// insertion order therefore throws away the long-lived list the DJ is
    /// scrolling — the one set that is certainly still wanted — after a fixed
    /// number of polls, which on hardware showed up as every menu going blank
    /// about a minute into any track, and staying blank until the DJ left LINK
    /// and came back. Measured on that capture: one connection minted 44 sets
    /// against a bound of 32.
    ///
    /// Touching on render (see [`Self::render`]) makes the set being paged the
    /// *newest* rather than the oldest, so the eviction candidates are the
    /// transient metadata menus, which is what a bound is for.
    fn remember(&mut self, descriptor: u32, count: u32, items: Vec<MenuItem>) {
        let key = (descriptor, count);
        let items = Arc::new(items);
        self.last = Arc::clone(&items);
        self.recent.insert(descriptor, Arc::clone(&items));
        self.menus.insert(key, items);
        self.touch(key);
        self.evict();
    }

    /// Move a key to the back of the eviction order.
    fn touch(&mut self, key: (u32, u32)) {
        if let Some(position) = self.order.iter().position(|existing| *existing == key) {
            self.order.remove(position);
        }
        self.order.push_back(key);
    }

    /// Drop the least recently used sets until the table is inside its bound.
    fn evict(&mut self) {
        while self.order.len() > MAX_PENDING_MENUS {
            if let Some(oldest) = self.order.pop_front() {
                self.menus.remove(&oldest);
                // `recent` maps a descriptor to its newest set. Only drop the
                // entry if it is the set being evicted; a later set for the
                // same descriptor must survive.
                if self
                    .recent
                    .get(&oldest.0)
                    .is_some_and(|items| u32::try_from(items.len()).unwrap_or(u32::MAX) == oldest.1)
                    && !self.order.iter().any(|key| key.0 == oldest.0)
                {
                    self.recent.remove(&oldest.0);
                }
            }
        }
    }

    /// `MENU_HEADER`, a window of items, `MENU_FOOTER`.
    ///
    /// The client names the set it is paging by echoing the descriptor and the
    /// size it was answered with. When that names nothing — which cannot happen
    /// to a client that took the count from us, but does happen to one whose
    /// idea of the library is stale — we fall back to the most recent set for
    /// that *descriptor*, and only then to the most recent of all. An empty
    /// page reads as a menu that vanished, which is worse than the wrong menu.
    ///
    /// The window is capped at [`MAX_RENDER_BATCH`]: sixty-four rows is
    /// documented safe on a Nexus 2 and thousands demonstrably fail. A deck
    /// asks for six at a time anyway, so the cap only ever bites a client of
    /// our own.
    fn render(&mut self, shared: &Shared, message: &Message, out: &mut Vec<u8>) {
        let transaction = message.transaction_id;
        let parsed = message.descriptor();
        let descriptor = parsed.map_or(0, Descriptor::to_raw);
        let offset = usize::try_from(message.number(1).unwrap_or(0)).unwrap_or(usize::MAX);
        let limit = message
            .number(2)
            .unwrap_or(MAX_RENDER_BATCH)
            .min(MAX_RENDER_BATCH);
        let limit = usize::try_from(limit).unwrap_or(0);
        let total = message.number(4).unwrap_or(0);

        let key = (descriptor, total);
        let items = self
            .menus
            .get(&key)
            .or_else(|| self.recent.get(&descriptor))
            .unwrap_or(&self.last)
            .clone();
        // Paging a set is using it, so it must not become the eviction
        // candidate. Without this, the list a DJ scrolls for a minute is
        // exactly the set the bound throws away.
        if self.menus.contains_key(&key) {
            self.touch(key);
        }

        // The two live marks, applied now rather than when the set was built:
        // a deck loads and tags while still paging through a list it will not
        // re-request (F27, F55).
        let (tags, playing) = parsed.map_or_else(
            || (Vec::new(), None),
            |descriptor| {
                let device = descriptor.device.get();
                (
                    shared.tags.get(device, descriptor.slot),
                    shared.loaded.track_on(device, descriptor.slot),
                )
            },
        );

        let medium = if self.extended {
            shared.medium(Slot::REKORDBOX)
        } else {
            None
        };
        let header = if shared.computer() {
            Message::new(
                transaction,
                MessageKind::MENU_HEADER,
                [Field::U32(1), Field::U32(message.number(1).unwrap_or(0))],
            )
        } else {
            Message::menu_header(transaction)
        };
        shared.push(out, &header);
        for item in items.iter().skip(offset).take(limit) {
            // Items are built without a transaction id; stamp them with the
            // render's so the client can correlate the whole page.
            let mut row = menu::mark(item, &tags, playing);
            if shared.computer() && row.flags & MenuItem::TRACK_FLAGS != 0 {
                // A computer advertises content IDs for GetImage2. The
                // player's PDB artwork table has its own, unrelated IDs.
                row.artwork_id = row.id;
            }
            if let Some(medium) = &medium {
                out.extend_from_slice(&link_export::row(&row, medium, transaction));
            } else {
                shared.push(out, &row.to_message(transaction));
            }
        }
        shared.push(out, &Message::menu_footer(transaction));
    }
}

#[cfg(test)]
mod tests;
