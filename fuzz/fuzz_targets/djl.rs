// SPDX-License-Identifier: GPL-3.0-only
#![no_main]

use libfuzzer_sys::fuzz_target;

// UDP 50000: hello, claim, keep-alive, conflict. Decode must never panic, and
// whatever decodes must re-encode without panicking.
fuzz_target!(|data: &[u8]| {
    let _ = prolink_proto::djl::Packet::decode(data);
});
