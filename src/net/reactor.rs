#![cfg(unix)]

use super::conn::{Conn, ConnState};
use super::epoll::{zeroed_events, Epoll, ERR, HUP, IN, OUT, RDHUP};
use super::listener::bind_nonblocking;

use chrono::{DateTime, Utc};
use std::collections::HashMap;
use std::fs;
use std::io::{ErrorKind, Read, Result, Write};
use std::net::TcpListener;
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use std::time::Instant;
use std::time::SystemTime;

const IDLE_TIMEOUT_MS: u64 = 15_000;
const HEADER_TIMEOUT_MS: u64 = 5_000;
const WRITE_TIMEOUT_MS: u64 = 5_000;
const MAX_INBUF: usize = 64 * 1024;
const SMALL_BODY_MAX: usize = 8 * 1024;
const WWW_ROOT: &str = "www";
const ERROR_DIR: &str = "www/errors";
type ParseResult<T> = std::result::Result<T, &'static str>;

// ---- metrics ----
static REQ_TOTAL: AtomicU64 = AtomicU64::new(0);
static BYTES_IN: AtomicU64 = AtomicU64::new(0);
static BYTES_OUT: AtomicU64 = AtomicU64::new(0);
static RESP_200: AtomicU64 = AtomicU64::new(0);
static RESP_400: AtomicU64 = AtomicU64::new(0);
static RESP_403: AtomicU64 = AtomicU64::new(0);
static RESP_404: AtomicU64 = AtomicU64::new(0);
static RESP_405: AtomicU64 = AtomicU64::new(0);
static RESP_408: AtomicU64 = AtomicU64::new(0);
static RESP_413: AtomicU64 = AtomicU64::new(0);
static RESP_500: AtomicU64 = AtomicU64::new(0);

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

fn guess_mime(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).unwrap_or_default() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "application/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn map_target_to_path(target: &str) -> Option<PathBuf> {
    let path_part = target.split('?').next().unwrap_or("/");
    if !path_part.starts_with('/') {
        return None;
    }

    let rel = &path_part[1..];

    let mut pb = PathBuf::from(WWW_ROOT);

    for seg in Path::new(rel) {
        let s = seg.to_string_lossy();
        if s == ".." {
            return None;
        }
        if !s.is_empty() {
            pb.push(&*s);
        }
    }

    let is_dirish = path_part.ends_with('/') || rel.is_empty();
    if is_dirish {
        pb.push("index.html");
    } else if let Ok(meta) = fs::metadata(&pb) {
        if meta.is_dir() {
            pb.push("index.html");
        }
    }

    Some(pb)
}

fn enqueue_response(conn: &mut Conn, status: &str, headers: &[(&str, String)], body: &[u8]) {
    // --- metrics: request tally ---
    REQ_TOTAL.fetch_add(1, Ordering::Relaxed);

    // --- metrics: status tally ---
    if let Some(code) = status
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<u16>().ok())
    {
        match code {
            200 => {
                RESP_200.fetch_add(1, Ordering::Relaxed);
            }
            400 => {
                RESP_400.fetch_add(1, Ordering::Relaxed);
            }
            403 => {
                RESP_403.fetch_add(1, Ordering::Relaxed);
            }
            404 => {
                RESP_404.fetch_add(1, Ordering::Relaxed);
            }
            405 => {
                RESP_405.fetch_add(1, Ordering::Relaxed);
            }
            408 => {
                RESP_408.fetch_add(1, Ordering::Relaxed);
            }
            413 => {
                RESP_413.fetch_add(1, Ordering::Relaxed);
            }
            500 => {
                RESP_500.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
    }

    // --- build response head ---
    let mut head = format!("HTTP/1.1 {}\r\n", status);

    let now = SystemTime::now();
    let dt: DateTime<Utc> = now.into();
    head.push_str(&format!(
        "Date: {}\r\n",
        dt.format("%a, %d %b %Y %H:%M:%S GMT")
    ));
    head.push_str("Server: localhost-rs/0.1\r\n");
    let mut has_cl = false;
    let mut has_conn = false;
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("Content-Length") {
            has_cl = true;
        }
        if k.eq_ignore_ascii_case("Connection") {
            has_conn = true;
        }
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    if !has_cl {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    if !has_conn {
        head.push_str("Connection: keep-alive\r\n");
    }
    head.push_str("\r\n");

    // --- queue bytes ---
    conn.out_buf.extend_from_slice(head.as_bytes());
    conn.out_buf.extend_from_slice(body);

    // concise access log: fd, status, queued bytes
    println!(
        "fd={} -> {} (queued {} bytes)",
        conn.stream.as_raw_fd(),
        status,
        head.len() + body.len()
    );
}

fn load_error_body(code: u16, reason: &str) -> Vec<u8> {
    let mut p = PathBuf::from(ERROR_DIR);
    p.push(format!("{code}.html"));
    match fs::read(&p) {
        Ok(bytes) => bytes,
        Err(_) => format!(
            "<!doctype html>\
             <title>{} {}</title>\
             <h1>{} {}</h1>\
             <p>The server returned an error.</p>\n",
            code, reason, code, reason
        )
        .into_bytes(),
    }
}

fn send_error_with_headers(
    conn: &mut Conn,
    code: u16,
    reason: &str,
    want_close: bool,
    extra: &[(&str, String)],
) {
    let mut hdrs: Vec<(&str, String)> = Vec::with_capacity(2 + extra.len());
    hdrs.push(("Content-Type", "text/html; charset=utf-8".into()));
    hdrs.extend_from_slice(extra);
    if want_close {
        hdrs.push(("Connection", "close".into()));
    }
    let body = load_error_body(code, reason);
    enqueue_response(conn, &format!("{code} {reason}"), &hdrs, &body);
    if want_close {
        conn.want_close = true;
    }
}

fn handle_request(
    conn: &mut Conn,
    method: &str,
    target: &str,
    _version: &str,
    _headers: &[(String, String)],
    body: Option<&[u8]>,
) {
    // Honor client-initiated close
    let want_close = _headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("connection") && v.eq_ignore_ascii_case("close"));

    // shorthand
    let send_err = |conn: &mut Conn, code: u16, reason: &str| {
        send_error_with_headers(conn, code, reason, want_close, &[]);
    };

    match method {
        "GET" | "HEAD" => {
            // existing static file handling...
            let Some(path) = map_target_to_path(target) else {
                send_err(conn, 400, "Bad Request");
                return;
            };

            match fs::metadata(&path) {
                Ok(meta) if meta.is_file() => match fs::read(&path) {
                    Ok(mut bytes) => {
                        let mime = guess_mime(&path).to_string();
                        if method == "HEAD" {
                            bytes.clear();
                        }
                        let mut hdrs = vec![("Content-Type", mime)];
                        if want_close {
                            hdrs.push(("Connection", "close".into()));
                        }
                        enqueue_response(conn, "200 OK", &hdrs, &bytes);
                        if want_close {
                            conn.want_close = true;
                        }
                    }
                    Err(_) => {
                        send_err(conn, 500, "Internal Server Error");
                    }
                },
                Ok(_) => {
                    // directory (no listing)
                    send_err(conn, 403, "Forbidden");
                }
                Err(_) => {
                    send_err(conn, 404, "Not Found");
                }
            }
        }

        "POST" => {
            // Small-body POST handler: just confirm the size we received.
            // You can change this to route/CGI/json later.
            let received = body.map(|b| b.len()).unwrap_or(0);
            let msg = format!(
                "<!doctype html><title>POST OK</title>\
             <h1>POST received</h1><p>Body bytes: {}</p>",
                received
            );
            let mut hdrs = vec![("Content-Type", "text/html; charset=utf-8".into())];
            if want_close {
                hdrs.push(("Connection", "close".into()));
            }
            enqueue_response(conn, "200 OK", &hdrs, msg.as_bytes());
            if want_close {
                conn.want_close = true;
            }
        }

        _ => {
            let allow = "GET, HEAD, POST";
            // For 405, we’ll close to avoid having to drain an unknown body
            send_error_with_headers(
                conn,
                405,
                "Method Not Allowed",
                true, // force close
                &[("Allow", allow.into())],
            );
        }
    }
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
    let mut last_dump = Instant::now();
    // 5) loop
    loop {
        let n = ep.wait(&mut events, 250)?;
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
                // If we're already writing a response (e.g., error), ignore further reads
                let is_writing = conns
                    .get(&fd)
                    .map(|c| matches!(c.state, ConnState::Writing))
                    .unwrap_or(false);

                if is_writing {
                    // do nothing; we'll flush via OUT
                } else {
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
                                if conn.write_since.is_none() {
                                    conn.write_since = Some(Instant::now());
                                }
                            }
                            let _ = ep.modify(fd, IN | OUT | RDHUP);
                        }
                        ReadOutcome::Continue => { /* stay as-is */ }
                    }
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
                            conn.write_since = None; // clear write timer
                        }
                        let _ = ep.modify(fd, IN | RDHUP);
                    }
                    WriteOutcome::Close => {
                        drop_conn(&ep, &mut conns, fd);
                    }
                }
            }
        }
        sweep_timeouts(&ep, &mut conns);
        print_metrics_tick(&mut last_dump);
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
                // If exceeding MAX_INBUF → 413 and close
                if conn.in_buf.len() + nread > MAX_INBUF {
                    eprintln!(
                        "fd={} exceeded MAX_INBUF ({} bytes) — 413 Payload Too Large",
                        conn.stream.as_raw_fd(),
                        MAX_INBUF
                    );
                    // best-effort 413; always close afterwards
                    send_error_with_headers(conn, 413, "Payload Too Large", true, &[]);
                    return ReadOutcome::WantWrite;
                }

                // Check if empty so we subscribe to EPOLLOUT
                let was_empty = conn.out_buf.is_empty();

                // Copy data from tmp to in_buf ~~and out_buf~~
                conn.in_buf.extend_from_slice(&tmp[..nread]);
                BYTES_IN.fetch_add(nread as u64, Ordering::Relaxed);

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
                                    // ------- dispatch (wait for body if POST with Content-Length) -------
                                    // ------- dispatch (wait for body if POST with Content-Length) -------
                                    if let Some(req) = conn.current_req.take() {
                                        let method_is_post =
                                            req.method.eq_ignore_ascii_case("POST");
                                        let k = conn.headers_end.expect("headers_end set");

                                        // Optional small body buffer (owned) to avoid borrow conflicts
                                        let mut body_buf: Option<Vec<u8>> = None;

                                        if method_is_post {
                                            // Content-Length is required for now (chunked comes later)
                                            let cl_opt = req
                                                .headers
                                                .iter()
                                                .find(|(k, _)| {
                                                    k.eq_ignore_ascii_case("content-length")
                                                })
                                                .and_then(|(_, v)| v.parse::<usize>().ok());

                                            // 411 if missing
                                            let Some(cl) = cl_opt else {
                                                send_error_with_headers(
                                                    conn,
                                                    411,
                                                    "Length Required",
                                                    true,
                                                    &[],
                                                );
                                                return ReadOutcome::WantWrite;
                                            };

                                            // 413 if over our small-body path
                                            if cl > SMALL_BODY_MAX {
                                                send_error_with_headers(
                                                    conn,
                                                    413,
                                                    "Payload Too Large",
                                                    true,
                                                    &[],
                                                );
                                                return ReadOutcome::WantWrite;
                                            }

                                            // Do we already have the full body in in_buf?
                                            let have = conn.in_buf.len().saturating_sub(k);
                                            if have < cl {
                                                // Not yet — keep reading; restore req and continue
                                                conn.current_req = Some(req);
                                                continue;
                                            }

                                            // Body complete: copy into owned Vec to avoid &mut/& borrow issues
                                            body_buf = Some(conn.in_buf[k..k + cl].to_vec());

                                            // Drain exactly headers + body (supporting future pipelining)
                                            conn.in_buf.drain(..k + cl);
                                        } else {
                                            // No body to wait for; just drain headers
                                            conn.in_buf.drain(..k);
                                        }

                                        // Call the handler now that we have everything needed
                                        let body_opt = body_buf.as_deref();
                                        handle_request(
                                            conn,
                                            &req.method,
                                            &req.target,
                                            &req.version,
                                            &req.headers,
                                            body_opt,
                                        );

                                        // Reset for next request on this connection
                                        conn.headers_end = None;

                                        // Flip to EPOLLOUT if we queued bytes
                                        if was_empty && !conn.out_buf.is_empty() {
                                            return ReadOutcome::WantWrite;
                                        }
                                    }
                                }
                                Err(msg) => {
                                    eprintln!(
                                        "fd={} bad request: {}",
                                        conn.stream.as_raw_fd(),
                                        msg
                                    );
                                    // 400 Bad Request; close after flush
                                    send_error_with_headers(conn, 400, "Bad Request", true, &[]);
                                    return ReadOutcome::WantWrite;
                                }
                            }
                        }
                    }
                } else if conn.current_req.is_some() {
                    // We already have headers and a pending request; see if the body is now complete.
                    let was_empty = conn.out_buf.is_empty(); // keep same flip-to-write behavior
                    let k = conn
                        .headers_end
                        .expect("headers_end present with current_req");
                    let mut req = conn.current_req.take().unwrap();

                    if req.method.eq_ignore_ascii_case("POST") {
                        // Require Content-Length for now (chunked support coming later)
                        let cl_opt = req
                            .headers
                            .iter()
                            .find(|(h, _)| h.eq_ignore_ascii_case("content-length"))
                            .and_then(|(_, v)| v.parse::<usize>().ok());

                        // 411 if missing
                        let Some(cl) = cl_opt else {
                            send_error_with_headers(conn, 411, "Length Required", true, &[]);
                            return ReadOutcome::WantWrite;
                        };

                        // 413 if too large for small-body path
                        if cl > SMALL_BODY_MAX {
                            send_error_with_headers(conn, 413, "Payload Too Large", true, &[]);
                            return ReadOutcome::WantWrite;
                        }

                        // Do we have the full body now?
                        let have = conn.in_buf.len().saturating_sub(k);
                        if have < cl {
                            // Still not complete: keep waiting
                            conn.current_req = Some(req);
                            // keep reading this socket
                        } else {
                            // Body complete: copy to owned Vec to avoid &mut/& borrow issues
                            let body_vec = conn.in_buf[k..k + cl].to_vec();

                            // Drain exactly headers+body (keeps any pipelined bytes for next request)
                            conn.in_buf.drain(..k + cl);

                            // Dispatch
                            handle_request(
                                conn,
                                &req.method,
                                &req.target,
                                &req.version,
                                &req.headers,
                                Some(&body_vec),
                            );

                            // Reset parser state
                            conn.headers_end = None;

                            // If we queued bytes, flip to EPOLLOUT now
                            if was_empty && !conn.out_buf.is_empty() {
                                return ReadOutcome::WantWrite;
                            }
                        }
                    } else {
                        // Non-POST here is unlikely, but be defensive: drain headers and handle.
                        conn.in_buf.drain(..k);
                        handle_request(
                            conn,
                            &req.method,
                            &req.target,
                            &req.version,
                            &req.headers,
                            None,
                        );
                        conn.headers_end = None;
                        if was_empty && !conn.out_buf.is_empty() {
                            return ReadOutcome::WantWrite;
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
                BYTES_OUT.fetch_add(nwrote as u64, Ordering::Relaxed);
                conn.write_since = Some(Instant::now()); // mark write progress
                println!(
                    "fd={} wrote {} bytes (out_remaining {})",
                    conn.stream.as_raw_fd(),
                    nwrote,
                    conn.out_buf.len()
                );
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

fn sweep_timeouts(ep: &Epoll, conns: &mut HashMap<RawFd, Conn>) {
    let now = Instant::now();
    let mut to_close: Vec<(RawFd, &'static str)> = Vec::new();

    for (&fd, conn) in conns.iter_mut() {
        let idle_ms = now
            .saturating_duration_since(conn.last_activity)
            .as_millis() as u64;

        match conn.state {
            ConnState::Reading => {
                // keep-alive idle: no activity for too long and nothing buffered
                if conn.in_buf.is_empty() && idle_ms > IDLE_TIMEOUT_MS {
                    to_close.push((fd, "idle timeout"));
                    continue;
                }
                // header timeout: client started but never finished headers
                if conn.headers_end.is_none()
                    && !conn.in_buf.is_empty()
                    && idle_ms > HEADER_TIMEOUT_MS
                {
                    // best-effort 408 then close; also flip to Writing so it flushes
                    let body = b"<!doctype html><title>408 Request Timeout</title>\
             <h1>408 Request Timeout</h1><p>Header timeout.</p>";
                    let hdrs = [
                        ("Content-Type", "text/html; charset=utf-8".into()),
                        ("Connection", "close".into()),
                    ];
                    enqueue_response(conn, "408 Request Timeout", &hdrs, body);
                    conn.want_close = true;
                    // ensure we actually write it out
                    conn.state = ConnState::Writing;
                    conn.write_since = Some(now);
                    let _ = ep.modify(fd, IN | OUT | RDHUP);
                }
            }
            ConnState::Writing => {
                // write timeout: stalled writes
                if let Some(since) = conn.write_since {
                    let write_ms = now.saturating_duration_since(since).as_millis() as u64;
                    if write_ms > WRITE_TIMEOUT_MS {
                        to_close.push((fd, "write timeout"));
                        continue;
                    }
                } else {
                    // entered writing but no progress recorded
                    if idle_ms > WRITE_TIMEOUT_MS {
                        to_close.push((fd, "write timeout (no progress)"));
                        continue;
                    }
                }
            }
        }
    }

    for (fd, why) in to_close {
        eprintln!("fd={} closing due to {}", fd, why);
        drop_conn(ep, conns, fd);
    }
}

fn print_metrics_tick(last_dump: &mut Instant) {
    let now = Instant::now();
    if now.duration_since(*last_dump).as_secs() >= 10 {
        let reqs = REQ_TOTAL.load(Ordering::Relaxed);
        let in_b = BYTES_IN.load(Ordering::Relaxed);
        let out_b = BYTES_OUT.load(Ordering::Relaxed);
        let s200 = RESP_200.load(Ordering::Relaxed);
        let s400 = RESP_400.load(Ordering::Relaxed);
        let s403 = RESP_403.load(Ordering::Relaxed);
        let s404 = RESP_404.load(Ordering::Relaxed);
        let s405 = RESP_405.load(Ordering::Relaxed);
        let s408 = RESP_408.load(Ordering::Relaxed);
        let s413 = RESP_413.load(Ordering::Relaxed);
        let s500 = RESP_500.load(Ordering::Relaxed);

        println!(
            "[metrics] reqs={} in={}B out={}B | 200={} 400={} 403={} 404={} 405={} 408={} 413={} 500={}",
            reqs, in_b, out_b, s200, s400, s403, s404, s405, s408, s413, s500
        );
        *last_dump = now;
    }
}
