#![cfg(unix)]

use std::io::Result;
use std::net::TcpListener;

//  bind Listener and set nonblocking
//  We do Non-blocking because we are creating a single-threaded server so we cant just wait for connections to connect
//  We need a way to do other things while listening for connections
//  We dont want server to Freeze while waiting for connections
pub fn bind_nonblocking(addr: (&str, u16)) -> Result<TcpListener> {
    let listener = TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}
