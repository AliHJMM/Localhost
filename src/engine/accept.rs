#![cfg(unix)]

use crate::net::conn::Conn;
use crate::net::epoll::{Epoll, IN, RDHUP};
use std::collections::HashMap;
use std::io::{ErrorKind, Result};
use std::net::TcpListener;
use std::os::fd::{AsRawFd, RawFd};

pub(crate) fn accept_all(
    listener: &TcpListener,
    ep: &Epoll,
    conns: &mut HashMap<RawFd, Conn>,
) -> Result<()> {
    loop {
        // Accept incoming connections, set nonblocking, add to epoll, insert to conns
        match listener.accept() {
            Ok((stream, addr)) => {
                stream.set_nonblocking(true)?;
                let cfd = stream.as_raw_fd();
                ep.add(cfd, IN | RDHUP)?;
                conns.insert(cfd, Conn::new(stream));
                println!("accepted fd={cfd} from {addr}");
            }
            //  Nothing to accept
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            // Other errors
            Err(e) => {
                eprintln!("accept error: {e}");
                break;
            }
        }
    }
    Ok(())
}
