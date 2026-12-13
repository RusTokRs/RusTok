//! On Windows, reserve serving and diagnostic addresses exclusively.

use std::{io, os::windows::io::AsRawSocket};
use tokio::net::{TcpListener, TcpSocket, ToSocketAddrs};
use windows_sys::Win32::Networking::WinSock::{
    SO_EXCLUSIVEADDRUSE, SOL_SOCKET, WSAGetLastError, setsockopt,
};

pub async fn bind_exclusive_listener(address: impl ToSocketAddrs) -> io::Result<TcpListener> {
    let mut last = None;
    for address in tokio::net::lookup_host(address).await? {
        let result = (|| {
            let socket = if address.is_ipv4() {
                TcpSocket::new_v4()?
            } else {
                TcpSocket::new_v6()?
            };
            set_flag(&socket, SO_EXCLUSIVEADDRUSE)?;
            socket.bind(address)?;
            socket.listen(1024)
        })();
        match result {
            Ok(listener) => return Ok(listener),
            Err(error) => last = Some(error),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no listen addresses")))
}

fn set_flag(socket: &TcpSocket, option: i32) -> io::Result<()> {
    let enabled = 1_i32;
    // SAFETY: the live socket and initialized Winsock-sized boolean are owned
    // for the duration of the call; settings are applied before bind.
    if unsafe {
        setsockopt(
            socket.as_raw_socket() as usize,
            SOL_SOCKET,
            option,
            (&enabled as *const i32).cast(),
            std::mem::size_of::<i32>() as i32,
        )
    } != 0
    {
        // SAFETY: reads this thread's last Winsock error immediately after failure.
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use windows_sys::Win32::Networking::WinSock::SO_REUSEADDR;

    #[tokio::test]
    async fn exclusive_native_port_rejects_reuse() {
        let listener = bind_exclusive_listener((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let competing = TcpSocket::new_v4().unwrap();
        set_flag(&competing, SO_REUSEADDR).unwrap();
        assert!(competing.bind(listener.local_addr().unwrap()).is_err());
    }
}
