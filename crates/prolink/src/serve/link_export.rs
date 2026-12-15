// SPDX-License-Identifier: GPL-3.0-only

//! Experimental computer-source role for an XDJ-RX3 on a dedicated
//! USB Ethernet interface. The owner supplies the USB MIDI activation
//! after startup and keeps it alive only for the lifetime of the share.
//! This module never opens a MIDI port or assigns an IP address.

mod join;
mod wire;

use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use prolink_proto::{DISCOVERY_PORT, STATUS_PORT};
use tokio::net::UdpSocket;
use tokio::time::{Instant, MissedTickBehavior, interval};

use crate::adapters::{self, Policy};
use crate::serve::dbserver::DbServer;
use crate::serve::nfs::NfsServer;
use crate::serve::{Medium, ServedSlot};
use crate::{Error, Interface, Result, socket};

use self::join::{Action, Join};

/// Bound services. No announcement or file access until an RX3 joins.
/// Dropping the owner closes the servers. Prefer [Self::shutdown].
#[derive(Debug)]
pub struct LinkExport {
    db: DbServer,
    nfs: NfsServer,
    transport: Transport,
}

/// One owner for both UDP timers and the identity visible to DB and NFS.
/// Local UDP traffic can be replayed against this layer without sharing files.
#[derive(Debug)]
struct Transport {
    interface: Interface,
    announce: UdpSocket,
    status: UdpSocket,
    join: Join,
    device: Arc<AtomicU8>,
    peer: Arc<AtomicU32>,
    catalog: wire::Catalog,
}

impl LinkExport {
    /// Bind every service before signalling readiness to the USB-MIDI owner.
    /// Only a named, unambiguous wired interface and a classic export qualify.
    pub async fn start(adapter: &str, export: &Path) -> Result<Self> {
        let interface = adapters::choose(Some(adapter), Policy::StrictWired)?;
        if !interface.is_link_local() || interface.netmask != Ipv4Addr::new(255, 255, 0, 0) {
            return Err(Error::LinkExport(
                "select the dedicated RX3 USB adapter with a 169.254.x.x/16 address",
            ));
        }
        #[cfg(windows)]
        prolink_win_net::require_local_export(export)
            .map_err(Error::io("validating the Windows export folder"))?;
        let medium = Arc::new(Medium::from_volume(export, ServedSlot::USB)?);
        let catalog = wire::Catalog {
            tracks: u32::try_from(medium.track_count()).unwrap_or(u32::MAX),
            playlists: u32::try_from(medium.library().summary().playlists).unwrap_or(u32::MAX),
        };
        let device = Arc::new(AtomicU8::new(0));
        let peer = Arc::new(AtomicU32::new(0));
        let nfs = NfsServer::start_link_export(&medium, &interface, Arc::clone(&peer))?;
        let db =
            DbServer::start_link_export(medium, &interface, Arc::clone(&device), Arc::clone(&peer))
                .await?;
        let announce = socket::bind(DISCOVERY_PORT, Some(&interface))?;
        let status = socket::bind(STATUS_PORT, Some(&interface))?;
        let join = Join::new(host(&interface), Instant::now());
        let transport = Transport {
            interface,
            announce,
            status,
            join,
            device,
            peer,
            catalog,
        };
        Ok(Self { db, nfs, transport })
    }

    /// Run until a connection error, timeout or cancellation by the owner.
    pub async fn run(&mut self) -> Result<()> {
        self.transport.run().await
    }

    /// Revoke access first, signal departure and release the listeners.
    pub async fn shutdown(self) {
        self.transport.revoke();
        if let Some((peer, number)) = self.transport.join.joined() {
            let leave = host(&self.transport.interface).leave(number).encode();
            let _ = self
                .transport
                .announce
                .send_to(&leave, (peer, DISCOVERY_PORT))
                .await;
        }
        self.db.shutdown().await;
        self.nfs.shutdown().await;
    }
}

fn host(interface: &Interface) -> wire::Host {
    wire::Host {
        ip: interface.ip,
        mac: interface.mac,
    }
}

impl Transport {
    fn revoke(&self) {
        self.peer.store(0, Ordering::Release);
        self.device.store(0, Ordering::Release);
    }

    async fn run(&mut self) -> Result<()> {
        let mut timer = interval(join::STEP);
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut announcements = [0; 2048];
        let mut requests = [0; 2048];
        let mut next_status = Instant::now();
        let mut next_heartbeat = next_status;

        loop {
            tokio::select! {
                _ = timer.tick() => {
                    let now = Instant::now();
                    match self.join.tick(now)? {
                        Action::Wait => {}
                        Action::Broadcast(packet) => {
                            self.broadcast(&self.announce, DISCOVERY_PORT, &packet.encode()).await?;
                        }
                        Action::Joined { peer, number } => {
                            self.device.store(number, Ordering::Release);
                            self.peer.store(u32::from(peer), Ordering::Release);
                            self.reply(peer, &wire::greeting(number)).await?;
                            tracing::info!(%peer, number, "XDJ-RX3 joined USB Link Export");
                        }
                    }
                    if let Some((_, number)) = self.join.joined() {
                        if now >= next_heartbeat {
                            let bytes = host(&self.interface).heartbeat(number).encode();
                            self.broadcast(&self.announce, DISCOVERY_PORT, &bytes).await?;
                            next_heartbeat = now + prolink_proto::djl::KEEPALIVE_INTERVAL;
                        }
                        if now >= next_status {
                            self.broadcast(&self.status, STATUS_PORT, &wire::idle(number)).await?;
                            next_status = now + prolink_proto::status::STATUS_INTERVAL;
                        }
                    }
                }
                (len, from) = socket::recv_from(&self.announce, &mut announcements, "USB discovery") => {
                    if let SocketAddr::V4(addr) = from
                        && let Some(data) = announcements.get(..len)
                        && let Some(reply) = self.join.hear(Instant::now(), *addr.ip(), data)?
                    {
                        self.announce.send_to(&reply.encode(), (*addr.ip(), DISCOVERY_PORT)).await
                            .map_err(Error::io("answering a computer number probe"))?;
                    }
                }
                (len, from) = socket::recv_from(&self.status, &mut requests, "USB status") => {
                    if let Some((peer, number)) = self.join.joined()
                        && from.ip() == peer
                        && let Some(data) = requests.get(..len)
                        && let Some(reply) = self.catalog.answer(number, peer, data)
                    {
                        self.reply(peer, &reply).await?;
                    }
                }
            }
        }
    }

    async fn broadcast(&self, socket: &UdpSocket, port: u16, packet: &[u8]) -> Result<()> {
        socket
            .send_to(packet, (self.interface.broadcast(), port))
            .await
            .map_err(Error::io("broadcasting on the RX3 USB adapter"))?;
        Ok(())
    }

    async fn reply(&self, peer: Ipv4Addr, packet: &[u8]) -> Result<()> {
        self.status
            .send_to(packet, (peer, STATUS_PORT))
            .await
            .map_err(Error::io("sending RX3 source details"))?;
        Ok(())
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        self.revoke();
    }
}
