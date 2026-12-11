// SPDX-License-Identifier: GPL-3.0-only
#![no_main]

use libfuzzer_sys::fuzz_target;

// ONC-RPC on the portmap, MOUNT and NFSv2 sockets: the surface of the 2026
// PRO DJ LINK NFS vulnerability. The first byte picks a procedure so the
// argument and result decoders of all three programs are reached directly.
use prolink_proto::rpc::{mount, nfs2, portmap};

fuzz_target!(|data: &[u8]| {
    let _ = prolink_proto::rpc::Message::parse(data);
    let Some((&selector, body)) = data.split_first() else {
        return;
    };
    let procedure = u32::from(selector);
    let _ = nfs2::Request::parse(nfs2::Proc(procedure % 19), body);
    let _ = nfs2::Response::parse(nfs2::Proc(procedure % 19), body);
    let _ = mount::Request::parse(mount::Proc(procedure % 6), body);
    let _ = mount::Response::parse(mount::Proc(procedure % 6), body);
    let _ = portmap::Request::parse(portmap::Proc(procedure % 6), body);
    let _ = portmap::Response::parse(portmap::Proc(procedure % 6), body);
});
