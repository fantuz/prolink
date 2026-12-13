// SPDX-License-Identifier: GPL-3.0-only
#![no_main]

use libfuzzer_sys::fuzz_target;

// UDP 50001: beats, fader start, on-air, absolute position, sync control.
// The CDJ-3000 absolute position packet is decoded beside `decode`, which
// leaves it as `Packet::Other`, so both paths are driven.
fuzz_target!(|data: &[u8]| {
    if let Ok(packet) = prolink_proto::beat::decode(data) {
        let _ = prolink_proto::beat::AbsolutePosition::from_packet(&packet);
    }
    let _ = prolink_proto::beat::AbsolutePosition::parse(data);
});
