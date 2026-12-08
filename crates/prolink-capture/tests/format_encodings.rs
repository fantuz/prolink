// SPDX-License-Identifier: GPL-3.0-only

//! Regression coverage for independent synthetic pcap and pcapng encodings.

#![allow(clippy::indexing_slicing, clippy::unwrap_used)]

use std::io::Cursor;
use std::time::Duration;

use prolink_capture::{Capture, DISCOVERY_PORT, Error, Packet};

const PAYLOAD: &[u8] = b"synthetic replay fixture";
const FRAME_LEN: u32 = 66;

// Ethernet -> IPv4 -> UDP using documentation-only addresses and a fixed
// literal payload. No bytes in the fixture are derived from network captures.
fn synthetic_frame() -> Vec<u8> {
    let mut frame = vec![0; 12];
    frame.extend([8, 0]); // EtherType: IPv4
    frame.extend([
        0x45, 0, 0, 52, 0, 0, 0, 0, 64, 17, 0, 0, 192, 0, 2, 1, 192, 0, 2, 2,
    ]);
    frame.extend(12345u16.to_be_bytes());
    frame.extend(DISCOVERY_PORT.to_be_bytes());
    frame.extend(32u16.to_be_bytes());
    frame.extend([0; 2]); // Optional IPv4 UDP checksum.
    frame.extend(PAYLOAD);
    assert_eq!(
        u32::try_from(frame.len()).unwrap(),
        FRAME_LEN,
        "capture headers depend on the synthetic frame length"
    );
    frame
}

fn read(bytes: &[u8]) -> Vec<Packet> {
    Capture::new(Cursor::new(bytes))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn append_u16(bytes: &mut Vec<u8>, value: u16, big: bool) {
    bytes.extend(if big {
        value.to_be_bytes()
    } else {
        value.to_le_bytes()
    });
}

fn append_u32(bytes: &mut Vec<u8>, value: u32, big: bool) {
    bytes.extend(if big {
        value.to_be_bytes()
    } else {
        value.to_le_bytes()
    });
}

fn classic_capture(big: bool, nano: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    append_u32(
        &mut bytes,
        if nano { 0xa1b2_3c4d } else { 0xa1b2_c3d4 },
        big,
    );
    append_u16(&mut bytes, 2, big);
    append_u16(&mut bytes, 4, big);
    for value in [0, 0, 65535, 1, 50, 123_456, FRAME_LEN, FRAME_LEN] {
        append_u32(&mut bytes, value, big);
    }
    bytes.extend_from_slice(&synthetic_frame());
    bytes
}

#[test]
fn classic_byte_orders_and_timestamp_resolutions_keep_the_same_payload() {
    for big in [false, true] {
        for nano in [false, true] {
            let packets = read(&classic_capture(big, nano));
            assert_eq!(packets.len(), 1);
            assert_eq!(
                packets[0].timestamp,
                Duration::new(50, if nano { 123_456 } else { 123_456_000 })
            );
            assert_eq!(packets[0].destination.port(), DISCOVERY_PORT);
            assert_eq!(packets[0].payload, PAYLOAD);
        }
    }
}

fn append_pcapng_block(bytes: &mut Vec<u8>, kind: u32, body: &[u8], big: bool) {
    let len = u32::try_from(body.len() + 12).unwrap();
    append_u32(bytes, kind, big);
    append_u32(bytes, len, big);
    bytes.extend_from_slice(body);
    append_u32(bytes, len, big);
}

fn append_pcapng_section(bytes: &mut Vec<u8>, big: bool, link: u16, resolution: u8, ticks: u32) {
    let mut body = Vec::new();
    append_u32(&mut body, 0x1a2b_3c4d, big);
    append_u16(&mut body, 1, big);
    append_u16(&mut body, 0, big);
    body.extend([0xff; 8]);
    append_pcapng_block(bytes, 0x0a0d_0d0a, &body, big);
    body.clear();
    append_u16(&mut body, link, big);
    append_u16(&mut body, 0, big);
    append_u32(&mut body, 65535, big);
    append_u16(&mut body, 9, big); // if_tsresol
    append_u16(&mut body, 1, big);
    body.extend([resolution, 0, 0, 0]);
    body.extend([0; 4]); // opt_endofopt
    append_pcapng_block(bytes, 1, &body, big);
    body.clear();
    for value in [0, 0, ticks, FRAME_LEN, FRAME_LEN] {
        append_u32(&mut body, value, big);
    }
    body.extend_from_slice(&synthetic_frame());
    body.extend([0; 2]); // 32-bit pcapng packet padding
    append_pcapng_block(bytes, 6, &body, big);
}

#[test]
fn pcapng_sections_reset_interface_identity_and_preserve_timestamp_units() {
    let mut bytes = Vec::new();
    append_pcapng_section(&mut bytes, false, 113, 6, 3);
    append_pcapng_section(&mut bytes, true, 1, 0x80 | 0x0a, 1536);
    append_pcapng_section(&mut bytes, false, 1, 9, 1_000_000_123);
    let mut capture = Capture::new(Cursor::new(bytes)).unwrap();
    assert!(matches!(
        capture.next(),
        Some(Err(Error::UnsupportedLinkType { link_type: 113 }))
    ));
    let binary = capture.next().unwrap().unwrap();
    assert_eq!(binary.timestamp, Duration::new(1, 500_000_000));
    assert_eq!(binary.interface, 0);
    assert_eq!(binary.index, 2);
    let decimal = capture.next().unwrap().unwrap();
    assert_eq!(decimal.timestamp, Duration::new(1, 123));
    assert_eq!(decimal.interface, 0);
    assert_eq!(decimal.index, 3);
    assert_eq!(binary.payload, decimal.payload);
    assert!(capture.next().is_none());
}

#[test]
fn pcapng_partial_tail_is_reported_after_intact_packets() {
    let mut bytes = Vec::new();
    append_pcapng_section(&mut bytes, false, 1, 6, 1_234);
    append_pcapng_section(&mut bytes, true, 1, 6, 2_345);
    bytes.truncate(bytes.len() - 2);
    let mut capture = Capture::new(Cursor::new(bytes)).unwrap();
    assert!(capture.next().unwrap().is_ok());
    assert!(capture.next().unwrap().unwrap_err().is_truncated());
    assert!(capture.next().is_none());
}
