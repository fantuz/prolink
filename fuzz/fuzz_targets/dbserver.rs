// SPDX-License-Identifier: GPL-3.0-only
#![no_main]

use libfuzzer_sys::fuzz_target;

// TCP 1051 port query and 12523 dbserver messages. A stream reader calls
// `Message::decode` repeatedly on a growing buffer, so walk the input the same
// way: decode, advance by the consumed length, repeat.
fuzz_target!(|data: &[u8]| {
    let _ = prolink_proto::dbserver::decode_port_reply(data);
    let mut rest = data;
    while let Ok((_, used)) = prolink_proto::dbserver::Message::decode(rest) {
        if used == 0 || used > rest.len() {
            break;
        }
        rest = &rest[used..];
    }
});
