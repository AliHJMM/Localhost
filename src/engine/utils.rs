#![cfg(unix)]

use crate::net::conn::Conn;
use crate::net::epoll::Epoll;
use std::collections::HashMap;
use std::net::Shutdown;
use std::os::fd::RawFd;

pub fn drop_conn(ep: &Epoll, conns: &mut HashMap<RawFd, Conn>, fd: RawFd) {
    let _ = ep.delete(fd);
    if let Some(c) = conns.remove(&fd) {
        println!("fd={} closed by peer", fd);
        let _ = c.stream.shutdown(Shutdown::Both);
    }
}
