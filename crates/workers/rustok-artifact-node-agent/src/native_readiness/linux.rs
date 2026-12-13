//! Linux listener ownership through the live child's /proc entries.

use std::{
    fs::{self, File},
    io::{self, Read},
    net::Ipv4Addr,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const MAX_PROC_TABLE_BYTES: usize = 4 * 1024 * 1024;
const MAX_PROC_FDS: usize = 65_536;

pub(super) type ListenerIdentity = u64;

fn file_key(path: &Path) -> io::Result<(u64, u64)> {
    let meta = fs::metadata(path)?;
    Ok((meta.dev(), meta.ino()))
}

fn proc_table(path: PathBuf) -> io::Result<String> {
    let mut body = String::new();
    File::open(path)?
        .take((MAX_PROC_TABLE_BYTES + 1) as u64)
        .read_to_string(&mut body)?;
    if body.len() > MAX_PROC_TABLE_BYTES {
        return Err(io::Error::other("native listener table too large"));
    }
    Ok(body)
}

pub(super) fn listener_identity(
    pid: u32,
    executable: &Path,
    port: u16,
) -> io::Result<ListenerIdentity> {
    let proc = PathBuf::from(format!("/proc/{pid}"));
    if file_key(&proc.join("exe"))? != file_key(executable)?
        || file_key(&proc.join("ns/net"))? != file_key(Path::new("/proc/self/ns/net"))?
    {
        return Err(io::Error::other(
            "unexpected native executable or network namespace",
        ));
    }
    let table = proc_table(proc.join("net/tcp"))?;
    let target = format!(
        "{:08X}:{port:04X}",
        u32::from_ne_bytes(Ipv4Addr::LOCALHOST.octets())
    );
    let wildcard = format!("00000000:{port:04X}");
    let mut eligible =
        listeners_on_port(&table, port).filter(|(addr, _)| *addr == target || *addr == wildcard);
    let (addr, inode) = eligible
        .next()
        .ok_or_else(|| io::Error::other("loopback listener unavailable"))?;
    if addr != target
        || eligible.next().is_some()
        || match proc_table(proc.join("net/tcp6")) {
            Ok(table) => listeners_on_port(&table, port).next().is_some(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        }
    {
        return Err(io::Error::other(
            "ambiguous or non-loopback native listener",
        ));
    }
    let expected = format!("socket:[{inode}]");
    for (index, fd) in fs::read_dir(proc.join("fd"))?.enumerate() {
        if index == MAX_PROC_FDS {
            break;
        }
        match fs::read_link(fd?.path()) {
            Ok(path) if path.as_os_str() == expected.as_str() => return Ok(inode),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other(
        "native process does not hold the listening socket",
    ))
}

fn listeners_on_port(table: &str, port: u16) -> impl Iterator<Item = (&str, u64)> {
    table.lines().skip(1).filter_map(move |line| {
        let mut fields = line.split_ascii_whitespace();
        let address = fields.nth(1)?;
        let state = fields.nth(1)?;
        if state != "0A" || u16::from_str_radix(address.rsplit_once(':')?.1, 16).ok()? != port {
            return None;
        }
        let inode = fields.nth(5)?.parse().ok()?;
        Some((address, inode))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listener_table_uses_connection_state_port_and_inode_columns() {
        let table = concat!(
            " sl local_address rem_address st tx_queue tr retrnsmt uid timeout inode
",
            "  0: 0100007F:5150 00000000:0000 0A 00000000:00000000 00:00000000 00000000 1000 0 77 1
",
            "  1: 0100007F:5150 0100007F:5220 01 00000000:00000000 00:00000000 00000000 1000 0 88 2
",
            "  2: 00000000:5150 00000000:0000 0A 00000000:00000000 00:00000000 00000000 1000 0 99 1
",
            "  3: 0100007F:5234 00000000:0000 0A 00000000:00000000 00:00000000 00000000 1000 0 44 1
",
        );
        assert_eq!(
            listeners_on_port(table, 0x5150).collect::<Vec<_>>(),
            vec![("0100007F:5150", 77), ("00000000:5150", 99)]
        );
    }
}
