// SPDX-License-Identifier: GPL-3.0-only
#![no_main]

use libfuzzer_sys::fuzz_target;

// UDP 50002: CDJ and mixer status, media and settings queries.
fuzz_target!(|data: &[u8]| {
    let _ = prolink_proto::status::decode(data);
});
