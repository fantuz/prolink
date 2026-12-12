// SPDX-License-Identifier: GPL-3.0-only
//! Windows-only Win32 calls, isolated from the crates that forbid unsafe code.
#![cfg(windows)]
#![forbid(unsafe_op_in_unsafe_fn)]

use socket2::Socket;
use std::{io, mem::size_of, os::windows::io::AsRawSocket, ptr};
use windows_sys::Win32::{
    NetworkManagement::{
        IpHelper::{
            FreeMibTable, GetIfEntry2, GetIpInterfaceTable, IF_TYPE_ETHERNET_CSMACD, MIB_IF_ROW2,
            MIB_IPINTERFACE_ROW, MIB_IPINTERFACE_TABLE,
        },
        Ndis::NET_IF_OPER_STATUS_UP,
    },
    Networking::WinSock::{
        AF_INET, IP_ADD_IFLIST, IP_GET_IFLIST, IP_IFLIST, IP_UNICAST_IF, IPPROTO_IP,
        SO_EXCLUSIVEADDRUSE, SOCKET, SOL_SOCKET, WSAGetLastError, getsockopt, setsockopt,
    },
};

fn status(status: u32) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

fn put(sock: &Socket, level: i32, key: i32, val: u32) -> io::Result<()> {
    // A borrowed socket owns the handle throughout this call.
    if unsafe {
        setsockopt(
            sock.as_raw_socket() as SOCKET,
            level,
            key,
            (&raw const val).cast(),
            size_of::<u32>() as i32,
        )
    } == 0
    {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }))
    }
}

fn get(sock: &Socket, key: i32) -> io::Result<u32> {
    let mut value = 0u32;
    let mut len = size_of::<u32>() as i32;
    if unsafe {
        getsockopt(
            sock.as_raw_socket() as SOCKET,
            IPPROTO_IP,
            key,
            (&raw mut value).cast(),
            &mut len,
        )
    } != 0
    {
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }
    if len != size_of::<u32>() as i32 {
        return Err(io::Error::other(
            "Winsock returned an unexpected interface list",
        ));
    }
    Ok(value)
}

/// Pin both the outgoing route and incoming interface, before binding a UDP socket.
pub fn restrict_udp(sock: &Socket, index: u32) -> io::Result<()> {
    restrict_outgoing(sock, index)?;
    put(sock, IPPROTO_IP, IP_IFLIST, 1)?;
    put(sock, IPPROTO_IP, IP_ADD_IFLIST, index)?;
    if get(sock, IP_GET_IFLIST)? != index {
        return Err(io::Error::other(
            "Winsock did not confirm a single receive interface",
        ));
    }
    Ok(())
}

/// Pin the outgoing IPv4 interface. Winsock sets it in network byte order
/// and returns the interface index in host byte order.
pub fn restrict_outgoing(sock: &Socket, index: u32) -> io::Result<()> {
    if index == 0 {
        return Err(io::Error::other("Missing interface index"));
    }
    put(sock, IPPROTO_IP, IP_UNICAST_IF, index.to_be())?;
    if get(sock, IP_UNICAST_IF)? != index {
        return Err(io::Error::other(
            "Winsock did not confirm the outgoing interface",
        ));
    }
    Ok(())
}

/// Reserve a receiving port before binding; never share a file-service port.
pub fn exclusive(sock: &Socket) -> io::Result<()> {
    put(sock, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, 1)
}

struct Table(*mut MIB_IPINTERFACE_TABLE);
impl Drop for Table {
    fn drop(&mut self) {
        unsafe {
            FreeMibTable(self.0.cast());
        }
    }
}

/// Require an active physical Ethernet interface, and reject weak-host mode
/// anywhere on the machine before enabling a local-address-bound file server.
pub fn require_strong_wired_host(index: u32) -> io::Result<()> {
    let mut row = MIB_IF_ROW2 {
        InterfaceIndex: index,
        ..Default::default()
    };
    status(unsafe { GetIfEntry2(&mut row) })?;
    // MIB_IF_ROW2 HardwareInterface is the first bit.
    if row.InterfaceIndex != index
        || row.Type != IF_TYPE_ETHERNET_CSMACD
        || row.OperStatus != NET_IF_OPER_STATUS_UP
        || row.InterfaceAndOperStatusFlags._bitfield & 1 == 0
    {
        return Err(io::Error::other(
            "Select an active physical Ethernet adapter",
        ));
    }
    let mut raw = ptr::null_mut();
    status(unsafe { GetIpInterfaceTable(AF_INET, &mut raw) })?;
    if raw.is_null() {
        return Err(io::Error::other(
            "Windows did not return its IPv4 interface table",
        ));
    }
    let table = Table(raw);
    // GetIpInterfaceTable owns this C variable-length allocation until FreeMibTable.
    let count = unsafe { (*table.0).NumEntries } as usize;
    if count == 0 || count > 4096 {
        return Err(io::Error::other("Unsupported IPv4 interface table size"));
    }
    let first = unsafe { ptr::addr_of!((*table.0).Table).cast::<MIB_IPINTERFACE_ROW>() };
    let mut found_selected = false;
    for i in 0..count {
        let entry = unsafe { &*first.add(i) };
        found_selected |= entry.InterfaceIndex == index && entry.Connected != 0;
        if entry.WeakHostReceive != 0 || entry.WeakHostSend != 0 {
            return Err(io::Error::other(
                "Windows weak-host networking is enabled; refusing to share",
            ));
        }
    }
    if !found_selected {
        return Err(io::Error::other(
            "The selected IPv4 interface is no longer connected",
        ));
    }
    Ok(())
}

/// Refuse a network/mapped drive and paths opened through junctions or other
/// reparse points. Experimental serving expects a disposable local snapshot.
pub fn require_local_export(root: &std::path::Path) -> io::Result<()> {
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
    use windows_sys::Win32::{
        Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW, GetVolumePathNameW},
        System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
    };
    if !root.is_absolute() {
        return Err(io::Error::other("Choose an absolute local export folder"));
    }
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = root.components().next() else {
        return Err(io::Error::other("Select a local disk export"));
    };
    let drive = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
        _ => return Err(io::Error::other("Network share paths are not accepted")),
    };
    let drive_root = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
    if !matches!(
        unsafe { GetDriveTypeW(drive_root.as_ptr()) },
        DRIVE_FIXED | DRIVE_REMOVABLE
    ) {
        return Err(io::Error::other(
            "Use a local fixed or removable drive, not a mapped drive",
        ));
    }
    let check = |path: &std::path::Path| -> io::Result<std::fs::Metadata> {
        let info = std::fs::symlink_metadata(path)?;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other(
                "Reparse points are not allowed in a Windows share",
            ));
        }
        Ok(info)
    };
    for path in root.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        if !check(path)?.is_dir() {
            return Err(io::Error::other("Share path is not a directory"));
        }
    }
    let mut path: Vec<u16> = root.as_os_str().encode_wide().collect();
    if path.contains(&0) {
        return Err(io::Error::other("Invalid export path"));
    }
    path.push(0);
    let mut volume = vec![0u16; 32768];
    // Both inputs are UTF-16 strings with storage kept alive by these vectors.
    if unsafe { GetVolumePathNameW(path.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if !matches!(
        unsafe { GetDriveTypeW(volume.as_ptr()) },
        DRIVE_FIXED | DRIVE_REMOVABLE
    ) {
        return Err(io::Error::other(
            "Use a local fixed or removable drive, not a network share",
        ));
    }
    let mut dirs = vec![root.to_path_buf()];
    let mut count = 0usize;
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            count += 1;
            if count > 20_000 {
                return Err(io::Error::other("Test export exceeds the file limit"));
            }
            let info = check(&path)?;
            if info.is_dir() {
                dirs.push(path);
            } else if !info.is_file() {
                return Err(io::Error::other("Share contains a non-regular file"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use socket2::{Domain, Protocol, Type};
    use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
    use std::time::Duration;
    use windows_sys::Win32::NetworkManagement::IpHelper::GetBestInterface;

    #[test]
    fn exclusive_udp_and_verified_interface_scope_work_on_loopback() -> io::Result<()> {
        let mut index = 0;
        status(unsafe {
            GetBestInterface(u32::from_ne_bytes(Ipv4Addr::LOCALHOST.octets()), &mut index)
        })?;
        let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        assert!(restrict_udp(&sock, 0).is_err());
        exclusive(&sock)?;
        restrict_udp(&sock, index)?;
        sock.bind(&SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0).into())?;
        let listener = UdpSocket::from(sock);
        listener.set_read_timeout(Some(Duration::from_secs(2)))?;
        let addr = listener.local_addr()?;
        assert!(UdpSocket::bind(addr).is_err());
        let sender = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        sender.send_to(b"LINK loopback", addr)?;
        let mut payload = [0; 16];
        let (n, peer) = listener.recv_from(&mut payload)?;
        assert!(peer.ip().is_loopback());
        assert_eq!(payload.get(..n), Some(b"LINK loopback".as_slice()));
        Ok(())
    }
}
