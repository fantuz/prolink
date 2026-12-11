// SPDX-License-Identifier: GPL-3.0-only
#![no_main]

use libfuzzer_sys::fuzz_target;

// pcap / pcapng captures, as replayed by the corpus tests and `prolink pcap`.
// Bounded so a capture claiming millions of records cannot stall the fuzzer.
fuzz_target!(|data: &[u8]| {
    if let Ok(capture) = prolink_capture::Capture::new(std::io::Cursor::new(data)) {
        for item in capture.take(256) {
            if item.is_err() {
                break;
            }
        }
    }
});
