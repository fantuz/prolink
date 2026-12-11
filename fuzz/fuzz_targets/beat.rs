// SPDX-License-Identifier: GPL-3.0-only
#![no_main]

use libfuzzer_sys::fuzz_target;

// UDP 50001: beats, fader start, on-air, absolute position, sync control.
fuzz_target!(|data: &[u8]| {
    let _ = prolink_proto::beat::decode(data);
});
