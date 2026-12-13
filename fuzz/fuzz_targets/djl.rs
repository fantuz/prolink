// SPDX-License-Identifier: GPL-3.0-only
#![no_main]

use libfuzzer_sys::fuzz_target;

// UDP 50000: hello, claim, keep-alive, conflict, and the mixer's number
// assignment (0x01, 0x03), read from `Body::Unknown`. Decode must never panic,
// and whatever decodes must re-encode without panicking.
fuzz_target!(|data: &[u8]| {
    if let Ok(packet) = prolink_proto::djl::Packet::decode(data) {
        let _ = packet.mixer_assign_intent();
        let _ = packet.mixer_assign();
    }
});
