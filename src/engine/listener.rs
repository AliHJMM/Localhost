use std::io::{Result};
use std::net::{TcpListener, SocketAddr};
use std::time::Duration;

pub fn create_listener(addr: &SocketAddr) -> Result<TcpListener> {
    let listener = TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    listener.set_ttl(64)?;
    listener.set_reuse_address(true)?;
    listener.set_nonblocking(true)?;
    listener.set_read_timeout(Some(Duration::from_secs(2)))?;
    println!("Listening on {}", addr);
    Ok(listener)
}
