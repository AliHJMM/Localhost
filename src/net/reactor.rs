#![cfg(unix)]

use super::conn::{Conn, ConnState};
use super::epoll::{zeroed_events, Epoll, ERR, HUP, IN, OUT, RDHUP};
use super::listener::bind_nonblocking;

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Result, Write};
use std::net::TcpListener;
use std::os::fd::{AsRawFd, RawFd};

const MAX_INBUF: usize = 64 * 1024;
type ParseResult<T> = std::result::Result<T, &'static str>;

fn find_headers_end(buf: &[u8]) -> Option<usize> {
    // look for CRLFCRLF
    if buf.len() < 4 {
        return None;
    }
    for i in 0..=buf.len() - 4 {
        if &buf[i..i + 4] == b"\r\n\r\n" {
            return Some(i + 4);
        }
    }
    None
}

fn parse_request(
    header_block: &[u8],
) -> ParseResult<(String, String, String, Vec<(String, String)>)> {
    let s = std::str::from_utf8(header_block).map_err(|_| "non-UTF8 in headers")?;
    // Split on CRLF, last line should be empty before body (we only pass header block here)
    let mut lines = s.split("\r\n");
    let req_line = lines.next().ok_or("missing request line")?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next().ok_or("missing method")?;
    let target = parts.next().ok_or("missing target")?;
    let version = parts.next().ok_or("missing version")?;
    if parts.next().is_some() {
        return Err("extra tokens in request line");
    }
    if version != "HTTP/1.1" {
        return Err("unsupported HTTP version");
    }

    let mut headers: Vec<(String, String)> = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let mut it = line.splitn(2, ':');
        let name = it.next().ok_or("bad header line (no name)")?;
        let val = it.next().ok_or("bad header line (no colon)")?;
        let name_lc = name.trim().to_ascii_lowercase();
        let value_trim = val.trim_start().to_string();
        headers.push((name_lc, value_trim));
    }

    // Basic sanity for HTTP/1.1: Host is required
    let has_host = headers.iter().any(|(k, _)| k == "host");
    if !has_host {
        return Err("missing Host header");
    }

    Ok((
        method.to_string(),
        target.to_string(),
        version.to_string(),
        headers,
    ))
}

// Runs the Single-threaded Non-blocking Loop
// Accepts connections > reads data > writes data > Cleans hangup or errors
pub fn run() -> Result<()> {
    // 1) listener
    let listener = bind_nonblocking(("127.0.0.1", 8080))?;
    println!("listening on {}", listener.local_addr()?);

    // 2) epoll
    let ep = Epoll::new()?;
    ep.add(listener.as_raw_fd(), IN)?;

    // 3) fd -> Conn
    let mut conns: HashMap<RawFd, Conn> = HashMap::new();

    // 4) event buffer
    const MAX_EVENTS: usize = 128;
    let mut events = zeroed_events(MAX_EVENTS);

    // 5) loop
    loop {
        let n = ep.wait(&mut events, 1000)?;
        for i in 0..n {
            let ev = events[i];
            let fd = ev.u64 as RawFd;
            let evbits = ev.events;

            // listener ready → accept as many as queued
            if fd == listener.as_raw_fd() {
                accept_all(&listener, &ep, &mut conns)?;
                continue;
            }

            // drop if any error
            if (evbits & (ERR | HUP | RDHUP)) != 0 {
                println!("fd={} peer hangup/error (events=0x{:x})", fd, evbits);
                drop_conn(&ep, &mut conns, fd);
                continue;
            }

            // readable?
            if (evbits & IN) != 0 {
                // Read, and know if we just created data to send
                let outcome = if let Some(conn) = conns.get_mut(&fd) {
                    read_all(conn)
                } else {
                    let _ = ep.delete(fd);
                    ReadOutcome::Continue
                };

                match outcome {
                    ReadOutcome::Close => {
                        drop_conn(&ep, &mut conns, fd);
                    }
                    ReadOutcome::WantWrite => {
                        // transition to Writing
                        if let Some(conn) = conns.get_mut(&fd) {
                            conn.state = ConnState::Writing;
                        }
                        let _ = ep.modify(fd, IN | OUT | RDHUP);
                    }
                    ReadOutcome::Continue => { /* stay as-is */ }
                }
            }

            // writable?
            if (evbits & OUT) != 0 {
                let outcome = if let Some(conn) = conns.get_mut(&fd) {
                    write_all(conn)
                } else {
                    let _ = ep.delete(fd);
                    WriteOutcome::Close
                };

                match outcome {
                    WriteOutcome::KeepWriting => { /* stay subscribed to OUT */ }
                    WriteOutcome::Done => {
                        if let Some(conn) = conns.get_mut(&fd) {
                            conn.state = ConnState::Reading;
                        }
                        let _ = ep.modify(fd, IN | RDHUP);
                    }
                    WriteOutcome::Close => {
                        drop_conn(&ep, &mut conns, fd);
                    }
                }
            }
        }
    }
}

fn accept_all(listener: &TcpListener, ep: &Epoll, conns: &mut HashMap<RawFd, Conn>) -> Result<()> {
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

enum ReadOutcome {
    Continue,
    WantWrite,
    Close,
}

fn read_all(conn: &mut Conn) -> ReadOutcome {
    // Temp Array with Zeroed Data, Here Kernel writes data read from socket
    // We then copy it to in_buf and output to out_buf
    let mut tmp = [0u8; 4096];
    let mut produced_write = false;

    loop {
        match conn.stream.read(&mut tmp) {
            // Loop until read() return WouldBlock
            // Peer closed connection
            Ok(0) => {
                return ReadOutcome::Close;
            }
            // nread = Number of bytes kernel wrote to tmp
            Ok(nread) => {
                // Close if it exceeds MAX_INBUF
                if conn.in_buf.len() + nread > MAX_INBUF {
                    eprintln!(
                        "fd={} exceeded MAX_INBUF ({} bytes) — closing",
                        conn.stream.as_raw_fd(),
                        MAX_INBUF
                    );
                    return ReadOutcome::Close;
                }

                // Check if empty so we subscribe to EPOLLOUT
                let was_empty = conn.out_buf.is_empty();

                // Copy data from tmp to in_buf ~~and out_buf~~
                conn.in_buf.extend_from_slice(&tmp[..nread]);

                // (echo disabled: we’re moving to real HTTP response)
                // conn.out_buf.extend_from_slice(&tmp[..nread]);

                // Update last_activity time
                conn.touch();
                // Logging
                println!(
                    "fd={} read {nread} bytes (in_total {} out_queued {})",
                    conn.stream.as_raw_fd(),
                    conn.in_buf.len(),
                    conn.out_buf.len()
                );

                // Detect end of headers (\r\n\r\n) if not already found
                if conn.headers_end.is_none() {
                    if let Some(k) = find_headers_end(&conn.in_buf) {
                        conn.headers_end = Some(k);
                        println!(
                            "fd={} detected end-of-headers at byte offset {}",
                            conn.stream.as_raw_fd(),
                            k
                        );

                        // Parse request-line + headers
                        if conn.current_req.is_none() {
                            let hdrs = &conn.in_buf[..k];
                            match parse_request(hdrs) {
                                Ok((method, target, version, headers)) => {
                                    conn.current_req = Some(super::conn::Request {
                                        method,
                                        target,
                                        version,
                                        headers,
                                    });
                                    if let Some(req) = &conn.current_req {
                                        println!(
                                            "fd={} parsed request: {} {} {} ({} headers)",
                                            conn.stream.as_raw_fd(),
                                            req.method,
                                            req.target,
                                            req.version,
                                            req.headers.len()
                                        );
                                    }

                                    // ------- enqueue fixed 200 OK response -------
                                    let body = b"Hello from epoll server!\n";
                                    let header = format!(
                                        "HTTP/1.1 200 OK\r\n\
                                         Content-Type: text/plain; charset=utf-8\r\n\
                                         Content-Length: {}\r\n\
                                         Connection: keep-alive\r\n\
                                         \r\n",
                                        body.len()
                                    );
                                    conn.out_buf.extend_from_slice(header.as_bytes());
                                    conn.out_buf.extend_from_slice(body);

                                    // we queued bytes → ensure we flip to EPOLLOUT
                                    if was_empty && !conn.out_buf.is_empty() {
                                        produced_write = true;
                                    }

                                    // consume this request (simple keep-alive: clear buffers/markers)
                                    conn.in_buf.clear();
                                    conn.headers_end = None;
                                    conn.current_req = None;
                                }
                                Err(msg) => {
                                    eprintln!(
                                        "fd={} bad request: {} — closing",
                                        conn.stream.as_raw_fd(),
                                        msg
                                    );
                                    return ReadOutcome::Close; // later: send 400 page
                                }
                            }
                        }
                    }
                }

                // Stopped Producing data to write
                if was_empty && !conn.out_buf.is_empty() {
                    produced_write = true;
                }
            }
            // WouldBlock
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                return if produced_write {
                    ReadOutcome::WantWrite
                } else {
                    ReadOutcome::Continue
                };
            }
            // Other errors
            Err(e) => {
                eprintln!("read error fd={}: {e}", conn.stream.as_raw_fd());
                return ReadOutcome::Close;
            }
        }
    }
}

enum WriteOutcome {
    KeepWriting,
    Done,
    Close,
}

/// Write as much of out_buf as the kernel will accept.
fn write_all(conn: &mut Conn) -> WriteOutcome {
    while !conn.out_buf.is_empty() {
        match conn.stream.write(&conn.out_buf) {
            Ok(0) => {
                return WriteOutcome::KeepWriting;
            }
            Ok(nwrote) => {
                conn.out_buf.drain(..nwrote);
                conn.touch();
                println!(
                    "fd={} wrote {} bytes (out_remaining {})",
                    conn.stream.as_raw_fd(),
                    nwrote,
                    conn.out_buf.len()
                );
                // keep looping if kernel buffer fills, next write will WouldBlock
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                return WriteOutcome::KeepWriting;
            }
            Err(e) => {
                eprintln!("write error fd={}: {e}", conn.stream.as_raw_fd());
                return WriteOutcome::Close;
            }
        }
    }

    if conn.want_close {
        return WriteOutcome::Close;
    }
    WriteOutcome::Done
}

fn drop_conn(ep: &Epoll, conns: &mut HashMap<RawFd, Conn>, fd: RawFd) {
    let _ = ep.delete(fd);
    if let Some(c) = conns.remove(&fd) {
        println!("fd={} closed by peer", fd);
        let _ = c.stream.shutdown(std::net::Shutdown::Both);
    }
}
