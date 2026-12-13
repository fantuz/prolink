// SPDX-License-Identifier: GPL-3.0-only

//! Building the UDP sockets Pro DJ Link needs.
//!
//! Three details make these different from a plain `UdpSocket::bind`.
//!
//! **Address reuse.** Another tool — rekordbox, a reference implementation, a
//! second copy of this one — may already hold port 50000 or 50002. Without
//! `SO_REUSEADDR` and `SO_REUSEPORT` the bind simply fails, and a library that
//! cannot coexist with the tools a DJ already has open is a library nobody can
//! debug with.
//!
//! **Binding the interface, not the address.** The socket has to stay bound to
//! `0.0.0.0` to *receive* subnet broadcasts, but a socket bound that way has no
//! route for `169.254.255.255` and every send fails with `No route to host` —
//! link-local has no default route, so the kernel cannot choose for us. Pinning
//! the *interface* resolves both halves at once: broadcast reception keeps
//! working and transmission goes out the interface we mean. It also makes
//! multi-homed behaviour explicit rather than leaving it to the routing table.
//!
//! **Sending from the port we listen on.** Replies to a device-number claim —
//! conflicts, and mixer assignments — are unicast *to port 50000*, so a virtual
//! CDJ must transmit from the socket it is listening on. Two sockets would mean
//! never hearing the answer.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use socket2::{Domain, Protocol, SockRef, Socket, Type};
use tokio::net::{TcpListener, TcpSocket, TcpStream, UdpSocket};

use tracing::{trace, warn};

use crate::interface::Interface;
use crate::{Error, Result};

/// Comfortably above the largest datagram this protocol carries.
///
/// An NFSv2 `READ` maxes out at 8192 bytes of payload — real CDJs use exactly
/// that, relying on IP fragmentation — and a portmap `DUMP` of a busy host can
/// be a few kilobytes.
pub(crate) const MAX_DATAGRAM: usize = 65535;

/// Whether a port may be shared with another process.
///
/// The two cases are opposites and getting them the wrong way round fails
/// differently in each direction.
///
/// On the **Pro DJ Link ports** sharing is the point: a DJ will have rekordbox
/// or another tool open, both of us only ever *receive* broadcasts there, and a
/// library that cannot bind beside the tools already running is a library nobody
/// can debug with.
///
/// On the **ONC RPC ports** sharing is silent corruption. With `SO_REUSEPORT` a
/// bind of 111 or 2049 succeeds beside a real `rpcbind` or `nfsd`, and the
/// kernel then splits arriving datagrams between the two of us — so a deck's
/// `GETPORT` is answered by whichever process happened to receive it, and the
/// mount that follows goes to the wrong server. There is no way to detect that
/// afterwards, so those binds must be exclusive and a clash must be an error the
/// caller can report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sharing {
    /// Take the port even if another process holds it.
    Shared,
    /// Fail if another process holds it.
    Exclusive,
}

/// Bind a UDP socket for a Pro DJ Link port.
///
/// Binds `0.0.0.0:port` so subnet broadcasts arrive, enables address reuse so it
/// can coexist with other tools, enables broadcast transmission, and pins the
/// outgoing interface.
pub(crate) fn bind(port: u16, interface: Option<&Interface>) -> Result<UdpSocket> {
    bind_at(Ipv4Addr::UNSPECIFIED, port, interface)
}

/// Send one datagram, right now, from a socket that lives no longer than the
/// call.
///
/// For answers that have to leave from a synchronous context: a tokio
/// `UdpSocket` starts out with its readiness state unknown, so `try_send_to` on
/// a freshly bound one returns `WouldBlock` and the datagram is simply never
/// sent — which is what silently swallowed every answer to a CDJ's MASTER
/// button. Awaiting `send_to` would fix it and would also mean holding the
/// session lock across an await, which the guard's type forbids. A blocking
/// socket sends immediately: there is no queue to fill with a single datagram.
pub(crate) fn send_once(interface: &Interface, to: SocketAddr, datagram: &[u8]) -> Result<()> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
        .map_err(Error::io("creating a UDP socket"))?;
    socket
        .set_broadcast(true)
        .map_err(Error::io("SO_BROADCAST"))?;
    socket
        .bind(&SocketAddr::V4(SocketAddrV4::new(interface.ip, 0)).into())
        .map_err(Error::io("binding a UDP socket"))?;
    pin_to_interface(&socket, interface, true)?;
    socket
        .send_to(datagram, &to.into())
        .map_err(Error::io("sending a datagram"))?;
    Ok(())
}

/// Bind a UDP socket at a specific local address.
///
/// Used for the ephemeral sockets that carry ONC RPC, where the source address
/// must be ours on the CDJ-facing interface so the reply comes back.
pub(crate) fn bind_at(
    address: Ipv4Addr,
    port: u16,
    interface: Option<&Interface>,
) -> Result<UdpSocket> {
    bind_sharing(address, port, interface, Sharing::Shared)
}

/// Bind a UDP socket, refusing to share the port with another process.
///
/// For the ONC RPC servers. See [`Sharing`] for why they are different.
pub(crate) fn bind_exclusive(
    address: Ipv4Addr,
    port: u16,
    interface: Option<&Interface>,
) -> Result<UdpSocket> {
    bind_sharing(address, port, interface, Sharing::Exclusive)
}

fn bind_sharing(
    address: Ipv4Addr,
    port: u16,
    interface: Option<&Interface>,
    sharing: Sharing,
) -> Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
        .map_err(Error::io("creating a UDP socket"))?;

    #[cfg(windows)]
    if sharing == Sharing::Exclusive {
        prolink_win_net::exclusive(&socket).map_err(Error::io("SO_EXCLUSIVEADDRUSE"))?;
    }
    if sharing == Sharing::Shared {
        socket
            .set_reuse_address(true)
            .map_err(Error::io("SO_REUSEADDR"))?;
        #[cfg(all(unix, not(target_os = "solaris"), not(target_os = "illumos")))]
        socket
            .set_reuse_port(true)
            .map_err(Error::io("SO_REUSEPORT"))?;
    }
    socket
        .set_broadcast(true)
        .map_err(Error::io("SO_BROADCAST"))?;
    socket
        .set_nonblocking(true)
        .map_err(Error::io("O_NONBLOCK"))?;

    if let Some(interface) = interface {
        pin_to_interface(&socket, interface, true)?;
    }
    #[cfg(windows)]
    let address = if sharing == Sharing::Exclusive && address.is_unspecified() {
        interface.map_or(address, |interface| interface.ip)
    } else {
        address
    };

    socket
        .bind(&SocketAddr::V4(SocketAddrV4::new(address, port)).into())
        .map_err(Error::io("binding a UDP socket"))?;

    UdpSocket::from_std(socket.into()).map_err(Error::io("registering a UDP socket with tokio"))
}

/// Connect from the selected source address and interface, not the host's
/// default route. This applies both to the dbserver port query and its session.
pub(crate) async fn connect_tcp(
    peer: SocketAddrV4,
    interface: Option<&Interface>,
) -> Result<TcpStream> {
    const CONNECT: &str = "connecting to the dbserver peer";
    let Some(interface) = interface else {
        return TcpStream::connect(peer).await.map_err(Error::io(CONNECT));
    };
    let socket = TcpSocket::new_v4().map_err(Error::io("creating a TCP client socket"))?;
    pin_to_interface(&SockRef::from(&socket), interface, false)?;
    socket
        .bind(SocketAddrV4::new(interface.ip, 0).into())
        .map_err(Error::io(
            "binding the dbserver client to the selected IPv4 address",
        ))?;
    socket
        .connect(peer.into())
        .await
        .map_err(Error::io(CONNECT))
}

/// Listen on a TCP port, taking connections only from `interface` when one is
/// given.
///
/// For the dbserver. Bound to `0.0.0.0` alone it took connections from every
/// interface the host has, and a deck on the players' link is often on a
/// Wi-Fi network as well, which has no business browsing its sticks: pinned,
/// it answers where its player announces and its NFS sockets answer, and
/// nowhere else. `None` takes every interface, which is what tests on the
/// loopback want.
pub(crate) fn listen(
    address: Ipv4Addr,
    port: u16,
    interface: Option<&Interface>,
    what: &'static str,
) -> Result<TcpListener> {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))
        .map_err(Error::io("creating a TCP socket"))?;
    // As tokio's own bind does: a listener rebuilt when the network moves
    // finds its port free, whatever its old connections left in TIME_WAIT.
    #[cfg(unix)]
    socket
        .set_reuse_address(true)
        .map_err(Error::io("SO_REUSEADDR"))?;
    // Before the bind, so it is the interface's port that is taken, not every
    // interface's.
    #[cfg(windows)]
    prolink_win_net::exclusive(&socket).map_err(Error::io("SO_EXCLUSIVEADDRUSE"))?;
    if let Some(interface) = interface {
        pin_to_interface(&socket, interface, false)?;
    }
    #[cfg(windows)]
    let address = interface.map_or(address, |interface| interface.ip);
    socket
        .bind(&SocketAddr::V4(SocketAddrV4::new(address, port)).into())
        .map_err(Error::io(what))?;
    socket.listen(1024).map_err(Error::io(what))?;
    socket
        .set_nonblocking(true)
        .map_err(Error::io("O_NONBLOCK"))?;
    TcpListener::from_std(socket.into()).map_err(Error::io("registering a TCP listener with tokio"))
}

/// How long an accepted connection may sit silent before the kernel starts
/// probing whether the peer is still there.
///
/// A deck that loses power mid-session never sends a FIN, and an idle dbserver
/// session has no read deadline (a DJ may leave a browse open), so without
/// probes the half-open connection would hold its slot forever.
pub(crate) const KEEPALIVE_IDLE: Duration = Duration::from_secs(30);

/// Turn on TCP keepalive for an accepted connection: probing after
/// [`KEEPALIVE_IDLE`] of silence, every ten seconds, three times, so a peer
/// that vanished is noticed after roughly a minute.
///
/// Where the platform has no per-socket probe interval or count, only the idle
/// time is set and the system defaults apply to the rest. Probes are empty ACKs
/// below the application: no Pro DJ Link byte is sent.
pub(crate) fn keep_alive(stream: &TcpStream) -> io::Result<()> {
    SockRef::from(stream).set_tcp_keepalive(&keepalive_parameters())
}

#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "windows",
))]
fn keepalive_parameters() -> socket2::TcpKeepalive {
    socket2::TcpKeepalive::new()
        .with_time(KEEPALIVE_IDLE)
        .with_interval(Duration::from_secs(10))
        .with_retries(3)
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "windows",
)))]
fn keepalive_parameters() -> socket2::TcpKeepalive {
    socket2::TcpKeepalive::new().with_time(KEEPALIVE_IDLE)
}

/// Pin a socket's outgoing interface.
///
/// Linux takes a name through `SO_BINDTODEVICE`; the BSDs and macOS take an
/// index through `IP_BOUND_IF`. `socket2` exposes both, and which one is
/// available is a compile-time fact, so this is a `cfg` rather than a runtime
/// probe.
fn pin_to_interface(socket: &Socket, interface: &Interface, datagram: bool) -> Result<()> {
    #[cfg(not(windows))]
    let _ = datagram;
    #[cfg(windows)]
    {
        if datagram {
            prolink_win_net::restrict_udp(socket, interface.index)
        } else {
            prolink_win_net::restrict_outgoing(socket, interface.index)
        }
        .map_err(Error::io("enforcing the selected Windows IPv4 interface"))?;
    }
    #[cfg(any(target_os = "android", target_os = "fuchsia", target_os = "linux"))]
    {
        socket
            .bind_device(Some(interface.name.as_bytes()))
            .map_err(Error::io("SO_BINDTODEVICE"))?;
    }
    #[cfg(any(
        target_os = "ios",
        target_os = "macos",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
    ))]
    {
        socket
            .bind_device_by_index_v4(std::num::NonZeroU32::new(interface.index))
            .map_err(Error::io("IP_BOUND_IF"))?;
    }
    #[cfg(not(any(
        windows,
        target_os = "android",
        target_os = "fuchsia",
        target_os = "linux",
        target_os = "ios",
        target_os = "macos",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
    )))]
    {
        // Nothing to do; the routing table decides. Named so the silence is
        // deliberate rather than an oversight.
        let _ = interface;
    }
    Ok(())
}

/// Receive one datagram, riding out the errors a long-lived receive loop has
/// to survive.
///
/// Every receive loop in this crate used to end on its first socket error. On
/// Windows that is routine: after a socket sends to a port that is closed (a
/// deck rebooting mid-share, a requester that has gone), the ICMP reply makes
/// the *next* `recv_from` fail with `WSAECONNRESET`. The NFS server, the
/// status responder and discovery would stop for the rest of the session with
/// one warning. So: a transient error is skipped at once; anything else is
/// logged (first, then every hundredth) and retried after a backoff capped at
/// one second. The loop ends only when its task is aborted.
pub(crate) async fn recv_from(
    socket: &UdpSocket,
    buffer: &mut [u8],
    what: &'static str,
) -> (usize, SocketAddr) {
    recv_from_watched(socket, buffer, what, &AtomicU32::new(0)).await
}

/// [`recv_from`], publishing its run of consecutive non-transient failures in
/// `streak`: incremented on each one, reset to zero by the next datagram. A
/// loop that never gives up is otherwise indistinguishable from a working one,
/// so this is how its owner can tell that a socket has stopped delivering.
pub(crate) async fn recv_from_watched(
    socket: &UdpSocket,
    buffer: &mut [u8],
    what: &'static str,
    streak: &AtomicU32,
) -> (usize, SocketAddr) {
    loop {
        match socket.recv_from(buffer).await {
            Ok(received) => {
                streak.store(0, Ordering::Relaxed);
                return received;
            }
            Err(error) if is_transient(&error) => {
                trace!(%error, what, "transient receive error; continuing");
                tokio::task::yield_now().await;
            }
            Err(error) => {
                let failures = streak.fetch_add(1, Ordering::Relaxed).saturating_add(1);
                if failures == 1 || failures.is_multiple_of(100) {
                    warn!(%error, what, failures, "receive failed; retrying");
                }
                tokio::time::sleep(backoff(failures)).await;
            }
        }
    }
}

/// Errors that say something about a past send or an interrupted call, not
/// about the socket: the next receive can succeed.
pub(crate) fn is_transient(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::Interrupted
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::TimedOut
    )
}

/// 20 ms, doubling, at most one second.
fn backoff(failures: u32) -> Duration {
    let millis = 10_u64.saturating_mul(1_u64 << failures.min(7));
    Duration::from_millis(millis).min(Duration::from_secs(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_from_twenty_milliseconds_and_stops_at_one_second() {
        assert_eq!(backoff(1), Duration::from_millis(20));
        assert_eq!(backoff(2), Duration::from_millis(40));
        assert_eq!(backoff(6), Duration::from_millis(640));
        assert_eq!(backoff(7), Duration::from_secs(1));
        assert_eq!(backoff(u32::MAX), Duration::from_secs(1));
    }

    #[tokio::test]
    async fn keep_alive_turns_on_probing_for_an_accepted_stream() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind");
        let address = listener.local_addr().expect("address");
        let _client = TcpStream::connect(address).await.expect("connect");
        let (accepted, _) = listener.accept().await.expect("accept");
        assert!(
            !SockRef::from(&accepted)
                .keepalive()
                .expect("read SO_KEEPALIVE")
        );
        keep_alive(&accepted).expect("set keepalive");
        assert!(
            SockRef::from(&accepted)
                .keepalive()
                .expect("read SO_KEEPALIVE")
        );
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let socket = SockRef::from(&accepted);
            assert_eq!(
                socket.tcp_keepalive_time().expect("read the idle time"),
                KEEPALIVE_IDLE
            );
            assert_eq!(
                socket.tcp_keepalive_interval().expect("read the interval"),
                Duration::from_secs(10)
            );
            assert_eq!(
                socket
                    .tcp_keepalive_retries()
                    .expect("read the probe count"),
                3
            );
        }
    }

    #[test]
    fn a_reset_is_transient_and_a_bad_descriptor_is_not() {
        assert!(is_transient(&io::ErrorKind::ConnectionReset.into()));
        assert!(is_transient(&io::ErrorKind::Interrupted.into()));
        assert!(!is_transient(&io::ErrorKind::InvalidInput.into()));
    }

    /// On Windows, sending to a closed port makes the next receive fail with
    /// `WSAECONNRESET`; the loop must ride over it to the next real datagram.
    #[tokio::test]
    async fn a_send_to_a_closed_port_does_not_end_the_receive_loop() {
        let closed = {
            let gone = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
                .await
                .expect("bind");
            gone.local_addr().expect("address")
        };
        let listener = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind");
        listener.send_to(b"nobody", closed).await.expect("send");
        let sender = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind");
        sender
            .send_to(b"hello", listener.local_addr().expect("address"))
            .await
            .expect("send");
        let mut buffer = [0_u8; 16];
        let (len, _) = tokio::time::timeout(
            Duration::from_secs(2),
            recv_from(&listener, &mut buffer, "test"),
        )
        .await
        .expect("the loop gave up instead of receiving");
        assert_eq!(buffer.get(..len), Some(&b"hello"[..]));
    }

    #[tokio::test]
    async fn a_received_datagram_ends_the_failure_streak() {
        let listener = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind");
        let sender = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind");
        sender
            .send_to(b"beat", listener.local_addr().expect("address"))
            .await
            .expect("send");
        let streak = AtomicU32::new(7);
        let mut buffer = [0_u8; 16];
        let (len, _) = tokio::time::timeout(
            Duration::from_secs(2),
            recv_from_watched(&listener, &mut buffer, "test", &streak),
        )
        .await
        .expect("nothing received");
        assert_eq!(buffer.get(..len), Some(&b"beat"[..]));
        assert_eq!(streak.load(Ordering::Relaxed), 0);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn tcp_client_uses_the_selected_source_address() {
        let local_source = Ipv4Addr::new(127, 0, 0, 2);
        let interface = Interface {
            name: "lo".to_owned(),
            index: 1,
            ip: local_source,
            netmask: Ipv4Addr::new(255, 0, 0, 0),
            mac: prolink_proto::MacAddress::default(),
        };
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("loopback listener");
        let SocketAddr::V4(destination) = listener.local_addr().expect("listener address") else {
            unreachable!("only IPv4 was bound");
        };
        let _bound = connect_tcp(destination, Some(&interface))
            .await
            .expect("pinned TCP client");
        let (_, peer) = listener.accept().await.expect("accepted client");
        assert_eq!(peer.ip(), local_source);
    }

    #[tokio::test]
    async fn two_sockets_can_hold_the_same_port() {
        // A DJ will have rekordbox or another tool open. Failing to bind
        // because of that would make this library undebuggable in the field.
        let first = bind(0, None).expect("first bind");
        let port = match first.local_addr().expect("local address") {
            SocketAddr::V4(address) => address.port(),
            SocketAddr::V6(_) => unreachable!("bound as IPv4"),
        };
        let second = bind(port, None);
        assert!(
            second.is_ok(),
            "address reuse must be enabled: {:?}",
            second.err()
        );
    }

    #[tokio::test]
    async fn an_rpc_port_is_not_shared() {
        // The opposite case, and it fails silently rather than loudly: with
        // SO_REUSEPORT a bind of 111 succeeds beside a real rpcbind and the
        // kernel then splits arriving datagrams between the two of us.
        let first = bind_exclusive(Ipv4Addr::LOCALHOST, 0, None).expect("first bind");
        let port = match first.local_addr().expect("local address") {
            SocketAddr::V4(address) => address.port(),
            SocketAddr::V6(_) => unreachable!("bound as IPv4"),
        };
        assert!(
            bind_exclusive(Ipv4Addr::LOCALHOST, port, None).is_err(),
            "a second exclusive bind must fail so the caller can say whose port it is",
        );
    }

    #[tokio::test]
    async fn a_bound_socket_can_broadcast() {
        let socket = bind(0, None).expect("bind");
        assert!(socket.broadcast().expect("SO_BROADCAST readable"));
    }

    fn port_of(listener: &TcpListener) -> u16 {
        listener.local_addr().expect("local address").port()
    }

    #[tokio::test]
    async fn a_listener_pinned_to_an_interface_takes_nothing_from_another() {
        // The dbserver's, pinned to the players' link: a connection arriving
        // any other way finds no listener. Here the other way is the loopback,
        // as a Wi-Fi network would be on a deck.
        let Some(interface) = Interface::list()
            .ok()
            .and_then(|found| found.into_iter().next())
        else {
            // Nothing but the loopback here: nothing to pin to.
            return;
        };
        let listener =
            listen(Ipv4Addr::UNSPECIFIED, 0, Some(&interface), "listening").expect("listen");
        // Linux refuses it at once; macOS lets the connection wait unanswered.
        let connected = tokio::time::timeout(
            Duration::from_secs(1),
            TcpStream::connect((Ipv4Addr::LOCALHOST, port_of(&listener))),
        )
        .await;
        assert!(
            !matches!(connected, Ok(Ok(_))),
            "the loopback reached a listener pinned to {}",
            interface.name
        );
    }

    #[tokio::test]
    async fn a_listener_pinned_to_nothing_takes_every_interface() {
        let listener = listen(Ipv4Addr::UNSPECIFIED, 0, None, "listening").expect("listen");
        let (connected, accepted) = tokio::join!(
            TcpStream::connect((Ipv4Addr::LOCALHOST, port_of(&listener))),
            listener.accept()
        );
        assert!(connected.is_ok(), "{connected:?}");
        assert!(accepted.is_ok(), "{accepted:?}");
    }
}
