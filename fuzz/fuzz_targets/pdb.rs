// SPDX-License-Identifier: GPL-3.0-only
#![no_main]

use libfuzzer_sys::fuzz_target;

// export.pdb from a USB stick or pulled over NFS: page walker and the
// library built on top of it.
fuzz_target!(|data: &[u8]| {
    if let Ok(pdb) = prolink_rekordbox::Pdb::new(data) {
        let _ = pdb;
    }
    let _ = prolink_rekordbox::Library::parse(data);
});
