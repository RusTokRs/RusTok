//! Windows listener ownership using process image identity and IP Helper.

use std::{
    ffi::OsString,
    fs::File,
    io,
    mem::{offset_of, size_of},
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
};

use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR},
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID,
        MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
    },
    Networking::WinSock::{AF_INET, AF_INET6},
    Storage::FileSystem::{FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx},
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
};

const MAX_TABLE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ListenerIdentity {
    volume: u64,
    image: [u8; 16],
    port: u16,
}

pub(super) fn listener_identity(
    pid: u32,
    executable: &Path,
    port: u16,
) -> io::Result<ListenerIdentity> {
    let path = process_image(pid)?;
    let (volume, image) = file_id(executable)?;
    if file_id(Path::new(&path))? != (volume, image) {
        return Err(io::Error::other(
            "native child is not running the verified executable",
        ));
    }

    require_owner(pid, port, &tcp4()?, &tcp6()?)?;
    // IP Helper supplies a process owner, rather than a Linux socket inode.
    // The shared caller retains Child, checks liveness on either side of the
    // lookup and repeats the image/ownership check across the observation.
    Ok(ListenerIdentity {
        volume,
        image,
        port,
    })
}

fn process_image(pid: u32) -> io::Result<OsString> {
    // SAFETY: OpenProcess returns an owned handle on success; never inherit it.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: handle is non-null and this is its sole owner.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut path = vec![0; 32_768];
    let mut size = path.len() as u32;
    // SAFETY: size describes the writable UTF-16 buffer and the handle is live.
    if unsafe {
        QueryFullProcessImageNameW(handle.as_raw_handle(), 0, path.as_mut_ptr(), &mut size)
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if size == 0 || size as usize >= path.len() {
        return Err(io::Error::other(
            "native process image path has an invalid length",
        ));
    }
    Ok(OsString::from_wide(&path[..size as usize]))
}

fn file_id(path: &Path) -> io::Result<(u64, [u8; 16])> {
    let file = File::open(path)?;
    let mut info = FILE_ID_INFO::default();
    // SAFETY: info matches FileIdInfo and the file handle remains valid.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}

fn table(family: u16) -> io::Result<(Vec<u64>, usize)> {
    let mut size = 16_384;
    // The table can grow between calls. Retry a bounded number of times.
    for _ in 0..3 {
        if size < size_of::<u32>() as u32 || size as usize > MAX_TABLE_BYTES {
            break;
        }
        let mut buffer = vec![0u64; (size as usize).div_ceil(size_of::<u64>())];
        let capacity = size;
        // SAFETY: an aligned, initialized buffer is writable for at least
        // capacity bytes, and the length pointer is valid for this call.
        match unsafe {
            GetExtendedTcpTable(
                buffer.as_mut_ptr().cast(),
                &mut size,
                0,
                u32::from(family),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        } {
            NO_ERROR if size <= capacity => return Ok((buffer, size as usize)),
            ERROR_INSUFFICIENT_BUFFER if size > capacity => (),
            error if error != NO_ERROR => return Err(io::Error::from_raw_os_error(error as i32)),
            _ => break,
        }
    }
    Err(io::Error::other(
        "Windows native listener table exceeds its bound",
    ))
}

fn tcp4() -> io::Result<Vec<MIB_TCPROW_OWNER_PID>> {
    let (buffer, size) = table(AF_INET)?;
    // SAFETY: family AF_INET and class OWNER_PID_LISTENER return this table.
    unsafe { rows(&buffer, size, offset_of!(MIB_TCPTABLE_OWNER_PID, table)) }
}

fn tcp6() -> io::Result<Vec<MIB_TCP6ROW_OWNER_PID>> {
    let (buffer, size) = table(AF_INET6)?;
    // SAFETY: family AF_INET6 and class OWNER_PID_LISTENER return this table.
    unsafe { rows(&buffer, size, offset_of!(MIB_TCP6TABLE_OWNER_PID, table)) }
}

// R must be the POD native row matching the returned table.
unsafe fn rows<R: Copy>(buffer: &[u64], size: usize, offset: usize) -> io::Result<Vec<R>> {
    let base = buffer.as_ptr().cast::<u8>();
    if size < offset || offset < size_of::<u32>() || size > size_of_val(buffer) {
        return Err(io::Error::other(
            "Windows listener table has an invalid header",
        ));
    }
    // SAFETY: the header's count is within the checked bounds.
    let count = unsafe { base.cast::<u32>().read_unaligned() } as usize;
    if count > (size - offset) / size_of::<R>() {
        return Err(io::Error::other(
            "Windows listener table has an invalid row count",
        ));
    }
    Ok((0..count)
        .map(|i| {
            // SAFETY: each row is fully inside the bounded initialized buffer.
            unsafe {
                base.add(offset + i * size_of::<R>())
                    .cast::<R>()
                    .read_unaligned()
            }
        })
        .collect())
}

fn require_owner(
    pid: u32,
    port: u16,
    v4: &[MIB_TCPROW_OWNER_PID],
    v6: &[MIB_TCP6ROW_OWNER_PID],
) -> io::Result<()> {
    const LOOPBACK: [u8; 4] = [127, 0, 0, 1];
    let port_matches = |network: u32| u16::from_be(network as u16) == port;
    let mut rows = v4.iter().filter(|row| {
        port_matches(row.dwLocalPort)
            && matches!(row.dwLocalAddr.to_ne_bytes(), LOOPBACK | [0, 0, 0, 0])
    });
    if !rows
        .next()
        .is_some_and(|row| row.dwOwningPid == pid && row.dwLocalAddr.to_ne_bytes() == LOOPBACK)
        || rows.next().is_some()
        || v6.iter().any(|row| port_matches(row.dwLocalPort))
    {
        return Err(io::Error::other(
            "ambiguous or foreign native loopback listener",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ip_helper_identifies_a_real_loopback_listener_and_process_image() {
        use std::{
            net::{Ipv4Addr, TcpListener},
            process,
        };
        let expected = std::env::current_exe().unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(listener_identity(process::id(), &expected, port).is_ok());
        assert!(listener_identity(process::id(), Path::new("Cargo.toml"), port).is_err());
        drop(listener);
        assert!(listener_identity(process::id(), &expected, port).is_err());
    }

    #[test]
    fn rejects_foreign_ambiguous_and_dual_stack_listeners() {
        let port = 8123u16;
        let owner = MIB_TCPROW_OWNER_PID {
            dwLocalAddr: u32::from_ne_bytes([127, 0, 0, 1]),
            dwLocalPort: u32::from(port.to_be()),
            dwOwningPid: 42,
            ..Default::default()
        };
        let wildcard = MIB_TCPROW_OWNER_PID {
            dwLocalAddr: 0,
            ..owner
        };
        let v6 = MIB_TCP6ROW_OWNER_PID {
            dwLocalPort: owner.dwLocalPort,
            ..Default::default()
        };
        assert!(require_owner(42, port, &[owner], &[]).is_ok());
        assert!(require_owner(43, port, &[owner], &[]).is_err());
        assert!(require_owner(42, port, &[wildcard], &[]).is_err());
        assert!(require_owner(42, port, &[owner, wildcard], &[]).is_err());
        assert!(require_owner(42, port, &[owner], &[v6]).is_err());
    }
}
