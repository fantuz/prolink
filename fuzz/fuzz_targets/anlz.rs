// SPDX-License-Identifier: GPL-3.0-only
#![no_main]

use libfuzzer_sys::fuzz_target;

// ANLZ0000.DAT / .EXT / .2EX analysis files: beat grids, cues, waveforms, PSSI.
fuzz_target!(|data: &[u8]| {
    let _ = prolink_rekordbox::AnlzFile::parse(data);
});
