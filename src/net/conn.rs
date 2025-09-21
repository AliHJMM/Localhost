#![cfg(unix)]

use std::net::TcpStream;

pub struct Conn {
    pub stream: TcpStream,
    pub in_buf: Vec<u8>,
}

impl Conn {
    pub fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            in_buf: Vec::with_capacity(4096),
        }
    }
}
