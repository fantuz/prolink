// SPDX-License-Identifier: GPL-3.0-only
#![no_main]

use libfuzzer_sys::fuzz_target;

// UDP 50002: CDJ and mixer status, media and settings queries. Mixer status
// is decoded beside `decode`, which leaves it as `Packet::Other`.
fuzz_target!(|data: &[u8]| {
    if let Ok(packet) = prolink_proto::status::decode(data) {
        let _ = prolink_proto::status::MixerStatus::from_packet(&packet);
    }
    let _ = prolink_proto::status::MixerStatus::parse(data);
});
