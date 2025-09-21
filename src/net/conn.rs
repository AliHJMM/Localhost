#![cfg(unix)]

use std::net::TcpStream;
use std::time::Instant;

pub enum ConnState {
    Reading,
    Writing,
}

pub struct Conn {
    pub stream: TcpStream,
    pub in_buf: Vec<u8>,
    pub out_buf: Vec<u8>,
    pub state: ConnState,
    pub last_activity: Instant,
    pub want_close: bool,
}

impl Conn {
    pub fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            in_buf: Vec::with_capacity(4096),
            out_buf: Vec::new(),
            state: ConnState::Reading,
            last_activity: Instant::now(),
            want_close: false,
        }
    }

    #[inline]
    pub fn touch(&mut self) {
        self.last_activity = Instant::now();
    }
}
