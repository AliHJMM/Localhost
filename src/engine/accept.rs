#![cfg(unix)]

use crate::net::conn::Conn;
use crate::net::epoll::{Epoll, IN, RDHUP};
use std::collections::HashMap;
use std::io::{ErrorKind, Result};
use std::net::TcpListener;
use std::os::fd::{AsRawFd, RawFd};
use crate::net::listener::create_listener;


pub(crate) fn accept_all(
    listener: &TcpListener,
    ep: &Epoll,
    conns: &mut HashMap<RawFd, Conn>,
) -> Result<()> {
    loop {
        match listener.accept() {
            Ok((stream, addr)) => {
                stream.set_nonblocking(true)?;
                let fd = stream.as_raw_fd();
                ep.add(fd, IN | RDHUP)?;
                conns.insert(fd, Conn::new(stream));
                println!("Accepted connection from {addr} (fd={fd})");
            }
            Err(ref e) if e.kind() == ErrorKind::WouldBlock => return Ok(()),
            Err(e) => {
                eprintln!("Failed to accept connection: {e}");
                return Err(e);
            }
        }
    }
}
