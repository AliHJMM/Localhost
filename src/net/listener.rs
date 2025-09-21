#![cfg(unix)]

use std::io::Result;
use std::net::TcpListener;

pub fn bind_nonblocking(addr: (&str, u16)) -> Result<TcpListener> {
    let listener = TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}
