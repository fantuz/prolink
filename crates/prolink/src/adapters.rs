// SPDX-License-Identifier: GPL-3.0-only

//! Which adapters may carry Pro DJ Link, and the rules for choosing one.
//!
//! Two policies share one entry point so the command line and the desktop app
//! cannot drift apart:
//!
//! - [`Policy::Permissive`] is the command line's long-standing behaviour:
//!   any interface with an IPv4 address and a MAC is a candidate, and
//!   [`Interface::best_guess`] picks one when none is named.
//! - [`Policy::StrictWired`] is for a user clicking buttons next to a live
//!   rig: only a physical Ethernet adapter with carrier, and only a name that
//!   resolves to exactly one IPv4 identity, so a selection can never be
//!   silently re-routed.
//!
//! On Windows the strict rules are the only ones: `Interface::require_wired_link`
//! already enforces the physical-adapter, 169.254.0.0/16 and strong-host
//! checks, so [`Policy`] makes no difference there.

#[cfg(any(not(windows), test))]
use std::collections::BTreeSet;
#[cfg(any(target_os = "linux", test))]
use std::path::Path;

use crate::{Error, Interface, Result};

/// How strictly an adapter must look like the dedicated DJ network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    /// Any interface with an IPv4 address and a MAC (ignored on Windows).
    Permissive,
    /// Physical wired Ethernet with carrier and one unambiguous IPv4 address.
    StrictWired,
}

/// Explanation shown when no wired adapter has carrier.
#[cfg(not(windows))]
const NO_WIRED: &str =
    "No active wired Ethernet adapter. Connect to the dedicated DJ switch and refresh.";
/// Explanation shown when a wired adapter carries several IPv4 addresses.
#[cfg(not(windows))]
const SEVERAL_IPV4: &str =
    "Wired adapter has several IPv4 addresses. Choose an unambiguous adapter.";
/// Explanation shown when a wired adapter has no IPv4 address at all.
#[cfg(not(windows))]
const NO_IPV4: &str = "Wired Ethernet found, but it has no usable IPv4 address.";
/// Explanation shown on Windows when nothing passes the LINK checks.
#[cfg(windows)]
const NO_WINDOWS_LINK: &str = "No eligible Windows LINK address. Check for an active physical adapter with a 169.254.x.x/16 address and strong-host networking.";
/// Explanation for the permissive policy with nothing to choose from.
const NO_INTERFACE: &str = "no interface has both an IPv4 address and a MAC";

/// The interfaces that qualify under `policy`.
///
/// Under [`Policy::StrictWired`] a name that appears on more than one row (two
/// IPv4 addresses) is dropped entirely, because a name alone could not say
/// which address was meant. Windows is always strict.
pub fn eligible(policy: Policy) -> Result<Vec<Interface>> {
    let rows = Interface::list()?;
    if cfg!(windows) || policy == Policy::StrictWired {
        strict(rows)
    } else {
        Ok(rows)
    }
}

/// Windows: the LINK checks decide, then ambiguous names drop out.
#[cfg(windows)]
#[allow(clippy::unnecessary_wraps)]
fn strict(rows: Vec<Interface>) -> Result<Vec<Interface>> {
    Ok(unambiguous(
        rows.into_iter()
            .filter(|interface| interface.require_wired_link().is_ok())
            .collect(),
    ))
}

/// Unix: only wired names with carrier, then ambiguous names drop out.
#[cfg(not(windows))]
fn strict(rows: Vec<Interface>) -> Result<Vec<Interface>> {
    let wired = wired_names()?;
    Ok(unambiguous(
        rows.into_iter()
            .filter(|interface| wired.contains(&interface.name))
            .collect(),
    ))
}

/// The interface to use: the one called `name`, or the policy's pick.
///
/// Permissive: [`Interface::named`], or [`Interface::best_guess`] with no name.
/// Strict: the eligible interface called `name`, or the only eligible one when
/// no name is given. Anything else is [`Error::NoEligibleAdapter`], carrying
/// the same explanation [`diagnose`] gives.
pub fn choose(name: Option<&str>, policy: Policy) -> Result<Interface> {
    if policy == Policy::Permissive && !cfg!(windows) {
        return match name {
            Some(name) => Interface::named(name),
            None => Interface::best_guess(),
        };
    }
    let candidates = eligible(policy)?;
    pick(candidates, name, || diagnose(policy))
}

/// The decision of [`choose`] once the eligible interfaces are known: the one
/// called `name`, or the only one when no name is given.
fn pick(
    mut candidates: Vec<Interface>,
    name: Option<&str>,
    why_none: impl FnOnce() -> Option<&'static str>,
) -> Result<Interface> {
    if let Some(name) = name {
        candidates.retain(|interface| interface.name == name);
    }
    let mut candidates = candidates.into_iter();
    match (candidates.next(), candidates.next()) {
        (Some(only), None) => Ok(only),
        (Some(_), Some(_)) => Err(Error::NoEligibleAdapter {
            reason: "Several adapters are eligible. Choose one by name.".to_owned(),
        }),
        (None, _) => Err(Error::NoEligibleAdapter {
            reason: why_none()
                .unwrap_or("No eligible adapter matches the requested name.")
                .to_owned(),
        }),
    }
}

/// Why [`eligible`] came back empty, or `None` if it did not.
pub fn diagnose(policy: Policy) -> Option<&'static str> {
    let rows = Interface::list().unwrap_or_default();
    if policy == Policy::Permissive && !cfg!(windows) {
        return rows.is_empty().then_some(NO_INTERFACE);
    }
    explain_strict(&rows)
}

/// Windows has one explanation, whatever the cause.
#[cfg(windows)]
fn explain_strict(rows: &[Interface]) -> Option<&'static str> {
    strict(rows.to_vec()).map_or(Some(NO_WINDOWS_LINK), |found| {
        found.is_empty().then_some(NO_WINDOWS_LINK)
    })
}

/// Unix: say which of the three things is missing.
#[cfg(not(windows))]
fn explain_strict(rows: &[Interface]) -> Option<&'static str> {
    explain_with(rows, &wired_names().unwrap_or_default())
}

/// The decision of [`explain_strict`] once the wired adapter names are known.
#[cfg(not(windows))]
fn explain_with(rows: &[Interface], wired: &BTreeSet<String>) -> Option<&'static str> {
    let on_wired: Vec<_> = rows
        .iter()
        .filter(|interface| wired.contains(&interface.name))
        .cloned()
        .collect();
    if !unambiguous(on_wired.clone()).is_empty() {
        None
    } else if !on_wired.is_empty() {
        Some(SEVERAL_IPV4)
    } else if wired.is_empty() {
        Some(NO_WIRED)
    } else {
        Some(NO_IPV4)
    }
}

/// Keep only rows whose name occurs exactly once.
fn unambiguous(rows: Vec<Interface>) -> Vec<Interface> {
    let keep: Vec<bool> = rows
        .iter()
        .map(|row| rows.iter().filter(|other| other.name == row.name).count() == 1)
        .collect();
    rows.into_iter()
        .zip(keep)
        .filter_map(|(row, keep)| keep.then_some(row))
        .collect()
}

/// Names of physical wired adapters that currently have carrier.
#[cfg(not(windows))]
// Only Linux cannot fail; macOS runs a process and other platforms are refused.
#[allow(clippy::unnecessary_wraps)]
fn wired_names() -> Result<BTreeSet<String>> {
    #[cfg(target_os = "linux")]
    {
        Ok(wired_names_in(Path::new("/sys/class/net")))
    }
    #[cfg(target_os = "macos")]
    {
        let output = std::process::Command::new("/sbin/ifconfig")
            .arg("-a")
            .output()
            .map_err(Error::io("listing adapters with ifconfig"))?;
        Ok(wired_names_from_ifconfig(&String::from_utf8_lossy(
            &output.stdout,
        )))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Err(Error::NoEligibleAdapter {
            reason: "This platform has no supported wired adapter selector.".to_owned(),
        })
    }
}

/// Linux: sysfs entries that are real, non-wireless Ethernet with carrier.
///
/// An unreadable entry (unplugged or removed mid-listing) is skipped; a route
/// is never guessed.
#[cfg(any(target_os = "linux", test))]
fn wired_names_in(root: &Path) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return names;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.join("device").exists()
            || path.join("wireless").exists()
            || path.join("phy80211").exists()
        {
            continue;
        }
        let read = |file: &str| std::fs::read_to_string(path.join(file)).ok();
        let is_wired = read("type").is_some_and(|text| text.trim() == "1")
            && read("carrier").is_some_and(|text| text.trim() == "1");
        if is_wired && let Some(name) = entry.file_name().to_str() {
            names.insert(name.to_owned());
        }
    }
    names
}

/// macOS: `enN` blocks of `ifconfig -a` with a wired media line and an active
/// link. Wi-Fi reports `IEEE 802.11` media, which never contains `base`.
#[cfg(any(target_os = "macos", test))]
fn wired_names_from_ifconfig(text: &str) -> BTreeSet<String> {
    fn flush(name: Option<&str>, wired_media: bool, active: bool, out: &mut BTreeSet<String>) {
        if let Some(name) = name
            && wired_media
            && active
        {
            out.insert(name.to_owned());
        }
    }

    let mut names = BTreeSet::new();
    let mut current: Option<&str> = None;
    let (mut wired_media, mut active) = (false, false);
    for line in text.lines() {
        if let Some((head, _)) = line.split_once(": flags=")
            && !head.is_empty()
            && head.chars().all(|c| c.is_ascii_alphanumeric())
        {
            flush(current, wired_media, active, &mut names);
            let is_en = head
                .strip_prefix("en")
                .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()));
            current = is_en.then_some(head);
            (wired_media, active) = (false, false);
            continue;
        }
        let line = line.trim();
        if let Some(media) = line.strip_prefix("media:") {
            wired_media |= media
                .to_ascii_lowercase()
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                .any(|word| {
                    word.starts_with(|c: char| c.is_ascii_digit()) && word.contains("base")
                });
        } else if line == "status: active" {
            active = true;
        }
    }
    flush(current, wired_media, active, &mut names);
    names
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;
    use std::path::PathBuf;

    use prolink_proto::MacAddress;

    use super::*;

    /// A directory of this test's own, removed when it drops.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "prolink-adapters-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("scratch directory");
            Self(path)
        }

        /// Make `name` with the given sub-directories and files.
        fn adapter(&self, name: &str, dirs: &[&str], files: &[(&str, &str)]) {
            let base = self.0.join(name);
            std::fs::create_dir_all(&base).expect("adapter directory");
            for dir in dirs {
                std::fs::create_dir_all(base.join(dir)).expect("adapter subdirectory");
            }
            for (file, content) in files {
                std::fs::write(base.join(file), content).expect("adapter file");
            }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sysfs_keeps_wired_ethernet_with_carrier() {
        let root = Scratch::new();
        root.adapter("eth0", &["device"], &[("type", "1\n"), ("carrier", "1\n")]);
        root.adapter(
            "wlan0",
            &["device", "wireless"],
            &[("type", "1\n"), ("carrier", "1\n")],
        );
        root.adapter("eth1", &["device"], &[("type", "1\n"), ("carrier", "0\n")]);
        root.adapter("veth0", &[], &[("type", "1\n"), ("carrier", "1\n")]);

        let names = wired_names_in(&root.0);
        assert_eq!(names, BTreeSet::from(["eth0".to_owned()]));
    }

    #[test]
    fn ifconfig_keeps_active_wired_media_only() {
        let text = "\
lo0: flags=8049<UP,LOOPBACK,RUNNING,MULTICAST> mtu 16384
\tinet 127.0.0.1 netmask 0xff000000
en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tether aa:bb:cc:dd:ee:00
\tinet 169.254.1.2 netmask 0xffff0000 broadcast 169.254.255.255
\tmedia: autoselect (1000baseT <full-duplex>)
\tstatus: active
en1: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tether aa:bb:cc:dd:ee:01
\tmedia: autoselect
\tstatus: active
\tmedia: IEEE 802.11 Wi-Fi
en5: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tether aa:bb:cc:dd:ee:05
\tmedia: autoselect (none)
\tstatus: inactive
";
        let names = wired_names_from_ifconfig(text);
        assert_eq!(names, BTreeSet::from(["en0".to_owned()]));
    }

    #[test]
    fn a_name_with_two_ipv4s_is_not_strictly_eligible() {
        let row = |name: &str, last: u8| Interface {
            name: name.to_owned(),
            index: 1,
            ip: Ipv4Addr::new(169, 254, 1, last),
            netmask: Ipv4Addr::new(255, 255, 0, 0),
            mac: MacAddress([2, 0, 0, 0, 0, 1]),
        };
        let kept = unambiguous(vec![row("eth0", 1), row("eth0", 2), row("eth1", 3)]);
        let names: Vec<_> = kept.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["eth1"], "only the single-address name survives");
    }

    fn row(name: &str, last: u8) -> Interface {
        Interface {
            name: name.to_owned(),
            index: 1,
            ip: Ipv4Addr::new(169, 254, 1, last),
            netmask: Ipv4Addr::new(255, 255, 0, 0),
            mac: MacAddress([2, 0, 0, 0, 0, 1]),
        }
    }

    #[cfg(not(windows))]
    fn names(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[cfg(not(windows))]
    #[test]
    fn explain_names_the_missing_thing() {
        // One wired adapter with one address: nothing to explain.
        assert_eq!(explain_with(&[row("eth0", 1)], &names(&["eth0"])), None);
        // Wired, but two addresses on the name.
        assert_eq!(
            explain_with(&[row("eth0", 1), row("eth0", 2)], &names(&["eth0"])),
            Some(SEVERAL_IPV4)
        );
        // No adapter with carrier at all (Wi-Fi only).
        assert_eq!(
            explain_with(&[row("wlan0", 1)], &names(&[])),
            Some(NO_WIRED)
        );
        // A wired adapter exists but has no IPv4 row.
        assert_eq!(
            explain_with(&[row("wlan0", 1)], &names(&["eth0"])),
            Some(NO_IPV4)
        );
        // One good adapter beside an ambiguous one is still usable.
        assert_eq!(
            explain_with(
                &[row("eth0", 1), row("eth1", 2), row("eth1", 3)],
                &names(&["eth0", "eth1"])
            ),
            None
        );
    }

    fn reason_of(result: Result<Interface>) -> String {
        match result {
            Err(Error::NoEligibleAdapter { reason }) => reason,
            other => panic!("expected NoEligibleAdapter, got {other:?}"),
        }
    }

    #[test]
    fn pick_chooses_by_name_or_the_only_one() {
        let only = pick(vec![row("eth0", 1)], None, || None).unwrap();
        assert_eq!(only.name, "eth0");
        let named = pick(vec![row("eth0", 1), row("eth1", 2)], Some("eth1"), || None).unwrap();
        assert_eq!(named.name, "eth1");
        let several = pick(vec![row("eth0", 1), row("eth1", 2)], None, || None);
        assert!(reason_of(several).contains("Several"));
        let none = pick(vec![], None, || Some("none eligible"));
        assert_eq!(reason_of(none), "none eligible");
        let unknown = pick(vec![row("eth0", 1)], Some("eth9"), || None);
        assert_eq!(
            reason_of(unknown),
            "No eligible adapter matches the requested name."
        );
    }
}
