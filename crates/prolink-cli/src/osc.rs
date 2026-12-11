// SPDX-License-Identifier: GPL-3.0-only

//! Forward what the monitor sees as OSC 1.0 messages over UDP.
//!
//! Every message is self-contained so a receiver (TouchDesigner, Resolume,
//! QLab, Max, a lighting desk) can bind addresses without state:
//!
//! | Address                          | Arguments                         | When |
//! |----------------------------------|-----------------------------------|------|
//! | `/prolink/player/<n>/beat`       | `i` beat in bar (1–4, 0 unknown), `f` BPM | every beat packet |
//! | `/prolink/player/<n>/status`     | `f` BPM, `s` play state, `i` master, `i` sync | status change (needs `--announce`) |
//! | `/prolink/player/<n>/stopped`    | —                                 | beats stopped |
//! | `/prolink/player/<n>/gone`       | —                                 | device left |
//! | `/prolink/master`                | `i` device (0 = none)             | tempo master moved |
//! | `/prolink/master/beat`           | `i` beat in bar, `f` BPM, `i` device | beat from the tempo master |
//!
//! Unknown values are sent as `0` / `0.0` / `"unknown"`, never omitted, so the
//! type tag of an address never changes. `i` booleans are `1`, `0`, or `-1`
//! for "not known" (status not received).

use std::net::SocketAddr;

use prolink::{Monitor, MonitorEvent, PlayerState};
use tokio::net::UdpSocket;
use tokio::sync::broadcast::error::RecvError;

use crate::offline::BoxedError;

/// One OSC argument.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Arg<'a> {
    Int(i32),
    Float(f32),
    Str(&'a str),
}

/// Encode one OSC 1.0 message: padded address, padded type tags, big-endian
/// arguments.
pub(crate) fn message(address: &str, args: &[Arg<'_>]) -> Vec<u8> {
    let mut out = Vec::with_capacity(address.len() + 8 + args.len() * 8);
    push_padded(&mut out, address.as_bytes());
    let mut tags = String::from(",");
    for arg in args {
        tags.push(match arg {
            Arg::Int(_) => 'i',
            Arg::Float(_) => 'f',
            Arg::Str(_) => 's',
        });
    }
    push_padded(&mut out, tags.as_bytes());
    for arg in args {
        match arg {
            Arg::Int(value) => out.extend_from_slice(&value.to_be_bytes()),
            Arg::Float(value) => out.extend_from_slice(&value.to_be_bytes()),
            Arg::Str(value) => push_padded(&mut out, value.as_bytes()),
        }
    }
    out
}

/// An OSC string: the bytes, at least one NUL, padded to a multiple of four.
fn push_padded(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(bytes);
    out.push(0);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "OSC floats are 32-bit; BPM needs far less precision than f32 has"
)]
fn bpm(value: Option<f64>) -> f32 {
    value.unwrap_or(0.0) as f32
}

fn flag(value: Option<bool>) -> i32 {
    match value {
        Some(true) => 1,
        Some(false) => 0,
        None => -1,
    }
}

fn beat_number(state: &PlayerState) -> i32 {
    state.beat_in_bar().map_or(0, |beat| i32::from(beat.get()))
}

/// The messages one monitor event becomes.
pub(crate) fn encode(event: &MonitorEvent) -> Vec<Vec<u8>> {
    match event {
        MonitorEvent::Beat(state) => {
            let device = i32::from(state.device.get());
            let beat = beat_number(state);
            let tempo = bpm(state.effective_bpm());
            let mut out = vec![message(
                &format!("/prolink/player/{device}/beat"),
                &[Arg::Int(beat), Arg::Float(tempo)],
            )];
            if state.is_tempo_master() == Some(true) {
                out.push(message(
                    "/prolink/master/beat",
                    &[Arg::Int(beat), Arg::Float(tempo), Arg::Int(device)],
                ));
            }
            out
        }
        MonitorEvent::Status(state) => {
            let device = state.device.get();
            let play = state
                .play_state()
                .map_or_else(|| String::from("unknown"), |play| play.to_string());
            vec![message(
                &format!("/prolink/player/{device}/status"),
                &[
                    Arg::Float(bpm(state.effective_bpm())),
                    Arg::Str(&play),
                    Arg::Int(flag(state.is_tempo_master())),
                    Arg::Int(flag(state.is_synced())),
                ],
            )]
        }
        MonitorEvent::TempoMaster(device) => vec![message(
            "/prolink/master",
            &[Arg::Int(device.map_or(0, |device| i32::from(device.get())))],
        )],
        MonitorEvent::Stopped(device) => vec![message(
            &format!("/prolink/player/{}/stopped", device.get()),
            &[],
        )],
        MonitorEvent::Gone(device) => vec![message(
            &format!("/prolink/player/{}/gone", device.get()),
            &[],
        )],
        MonitorEvent::MasterRequested(_) => Vec::new(),
    }
}

/// Forward monitor events to `target` until interrupted.
pub(crate) async fn bridge(monitor: &Monitor, target: SocketAddr) -> Result<(), BoxedError> {
    let bind: SocketAddr = if target.is_ipv4() {
        SocketAddr::from(([0, 0, 0, 0], 0))
    } else {
        SocketAddr::from(([0u16; 8], 0))
    };
    let socket = UdpSocket::bind(bind).await?;
    socket.connect(target).await?;
    let mut events = monitor.subscribe();
    eprintln!("forwarding OSC to {target}; Ctrl-C to stop");
    loop {
        tokio::select! {
            received = events.recv() => match received {
                Ok(event) => {
                    for datagram in encode(&event) {
                        // A receiver that is not up yet is not an error worth
                        // stopping for; the next beat will try again.
                        if let Err(error) = socket.send(&datagram).await {
                            tracing::debug!("OSC send to {target} failed: {error}");
                        }
                    }
                }
                Err(RecvError::Lagged(skipped)) => {
                    tracing::warn!("OSC bridge fell behind and skipped {skipped} events");
                }
                Err(RecvError::Closed) => return Ok(()),
            },
            result = tokio::signal::ctrl_c() => {
                result?;
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_and_tags_are_nul_terminated_and_padded() {
        // "/a" + NUL pads to 4; ",i" + NUL pads to 4; one big-endian int.
        assert_eq!(
            message("/a", &[Arg::Int(1)]),
            [b'/', b'a', 0, 0, b',', b'i', 0, 0, 0, 0, 0, 1]
        );
        // A four-byte string still gets a full word of NULs.
        assert_eq!(message("/abc", &[]).get(..8), Some(&b"/abc\0\0\0\0"[..]));
    }

    #[test]
    fn floats_and_strings_follow_the_osc_1_0_layout() {
        let packet = message("/x", &[Arg::Float(128.0), Arg::Str("playing")]);
        let mut expected = b"/x\0\0,fs\0".to_vec();
        expected.extend_from_slice(&128.0f32.to_be_bytes());
        expected.extend_from_slice(b"playing\0");
        assert_eq!(packet, expected);
        assert!(packet.len().is_multiple_of(4));
    }

    #[test]
    fn unknown_values_keep_their_type() {
        assert_eq!(bpm(None).to_bits(), 0.0f32.to_bits());
        assert_eq!(flag(None), -1);
        assert_eq!(flag(Some(true)), 1);
    }
}
