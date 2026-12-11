// SPDX-License-Identifier: GPL-3.0-only
#![no_main]

use libfuzzer_sys::fuzz_target;

// PIONEER/*SETTING.DAT files served to decks over LINK.
fuzz_target!(|data: &[u8]| {
    let _ = prolink_rekordbox::SettingsFile::parse(data);
    let _ = prolink_rekordbox::settings::wire_settings(data);
});
