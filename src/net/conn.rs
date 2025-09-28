#![cfg(unix)]

use std::net::TcpStream;
use std::time::Instant;

pub enum ConnState {
    Reading,
    Writing,
}

pub struct Conn {
    pub stream: TcpStream,            // OS Socket refering to fd
    pub in_buf: Vec<u8>,              // Reading Buffer
    pub out_buf: Vec<u8>,             // Writing Buffer
    pub state: ConnState,             // Reading or Writing
    pub last_activity: Instant,       // Last Read or Write
    pub want_close: bool,             // Flag to close after writing
    pub headers_end: Option<usize>,   // Position of the end of headers in in_buf
    pub current_req: Option<Request>, // Parsed HTTP Request
    pub write_since: Option<Instant>, // When did we start writing
}

// Parsed HTTP Request
pub struct Request {
    pub method: String,
    pub target: String,
    pub version: String, // HTTP/1.1
    pub headers: Vec<(String, String)>,
}

// Client State Machine that reads incoming data and writes data queued.
// We Should know when to EPOLLIN or EPOLLOUT.
impl Conn {
    pub fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            in_buf: Vec::with_capacity(4096),
            out_buf: Vec::new(),
            state: ConnState::Reading,
            last_activity: Instant::now(),
            want_close: false,
            headers_end: None,
            current_req: None,
            write_since: None,
        }
    }

    #[inline]
    pub fn touch(&mut self) {
        self.last_activity = Instant::now();
    }
}
