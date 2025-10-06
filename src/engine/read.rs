#![cfg(unix)]

use crate::net::conn;
use crate::net::conn::Conn;
use crate::net::reactor::constants::MAX_HEADER_BYTES;
use crate::net::reactor::handler::handle_request;
use crate::net::reactor::http::{find_headers_end, parse_request};
use crate::net::reactor::metrics::add_in;
use crate::net::reactor::response::send_error_with_headers;
use std::io::{ErrorKind, Read};
use std::os::fd::AsRawFd;

pub enum ReadOutcome {
    Continue,
    WantWrite,
    Close,
}

fn parse_chunked_body(
    buf: &[u8],
    start: usize,
    max_total: usize,
) -> Result<Option<(Vec<u8>, usize)>, &'static str> {
    let mut i = start;
    let mut out = Vec::new();

    loop {
        // Find next CRLF to get the chunk-size line
        let mut j = i;
        while j + 1 < buf.len() && !(buf[j] == b'\r' && buf[j + 1] == b'\n') {
            j += 1;
        }
        if j + 1 >= buf.len() {
            return Ok(None); // need more bytes for a full size line
        }

        // Parse hex length (ignore any chunk extensions after ';')
        let size_line = &buf[i..j];
        let semi = size_line
            .iter()
            .position(|&b| b == b';')
            .unwrap_or(size_line.len());
        let hex = std::str::from_utf8(&size_line[..semi]).map_err(|_| "non-utf8 chunk size")?;
        let size = usize::from_str_radix(hex.trim(), 16).map_err(|_| "bad hex chunk size")?;

        i = j + 2; // skip CRLF after size line

        if size == 0 {
            // We're at the start of the trailer-part. If it's empty, the next two
            // bytes are CRLF and we're done. Otherwise, scan until CRLFCRLF.
            if i + 1 < buf.len() && buf[i] == b'\r' && buf[i + 1] == b'\n' {
                // Empty trailers: body ends right here.
                return Ok(Some((out, i + 2)));
            }

            // Non-empty trailers: find CRLFCRLF starting *from* i.
            let mut k = i;
            while k + 3 < buf.len()
                && !(buf[k] == b'\r'
                    && buf[k + 1] == b'\n'
                    && buf[k + 2] == b'\r'
                    && buf[k + 3] == b'\n')
            {
                k += 1;
            }
            if k + 3 >= buf.len() {
                return Ok(None);
            }
            return Ok(Some((out, k + 4)));
        }

        // Copy chunk data
        let end = i + size;
        out.extend_from_slice(&buf[i..end]);
        if out.len() > max_total {
            return Err("body too large");
        }

        // Check the trailing CRLF
        if !(buf[end] == b'\r' && buf[end + 1] == b'\n') {
            return Err("missing CRLF after chunk data");
        }
        i = end + 2; // advance to next chunk-size line
    }
}

fn analyze_transfer_encoding(headers: &[(String, String)]) -> (bool, bool) {
    let mut saw_te = false;
    let mut is_chunked = false;
    let mut invalid = false;

    for (h, v) in headers {
        if h.eq_ignore_ascii_case("transfer-encoding") {
            saw_te = true;

            // Strict: only accept exactly "chunked" (case-insensitive), no other codings.
            if v.trim().eq_ignore_ascii_case("chunked") {
                is_chunked = true;
            } else {
                invalid = true;
            }
        }
    }
    // If TE present but not exactly chunked -> invalid.
    if saw_te && !is_chunked {
        invalid = true;
    }
    (is_chunked, invalid)
}
fn validate_content_length(headers: &[(String, String)]) -> Result<Option<usize>, ()> {
    let mut vals: Vec<usize> = Vec::new();
    for (h, v) in headers {
        if h.eq_ignore_ascii_case("content-length") {
            let n = v.trim().parse::<usize>().map_err(|_| ())?;
            vals.push(n);
        }
    }
    match vals.len() {
        0 => Ok(None),
        1 => Ok(Some(vals[0])),
        _ => {
            let first = vals[0];
            if vals.iter().all(|&x| x == first) {
                Ok(Some(first))
            } else {
                Err(())
            }
        }
    }
}

pub(crate) fn read_all(conn: &mut Conn) -> ReadOutcome {
    let (lh, lp) = match conn.stream.local_addr() {
        Ok(sa) => (sa.ip().to_string(), sa.port()),
        Err(_) => ("127.0.0.1".to_string(), 0),
    };
    // Before we see Host:, use the listener’s default server
    let mut limit = crate::config::select_server(&lh, lp, "").client_max_body_size;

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
                if conn.in_buf.len() + nread > limit {
                    eprintln!(
                        "fd={} exceeded body limit ({} bytes) — 413 Payload Too Large",
                        conn.stream.as_raw_fd(),
                        limit
                    );
                    send_error_with_headers(conn, 413, "Payload Too Large", true, &[]);
                    return ReadOutcome::WantWrite;
                }

                // Check if empty so we subscribe to EPOLLOUT
                let was_empty = conn.out_buf.is_empty();

                // Copy data from tmp to in_buf ~~and out_buf~~
                conn.in_buf.extend_from_slice(&tmp[..nread]);
                add_in(nread);

                if conn.headers_end.is_none() && conn.in_buf.len() > MAX_HEADER_BYTES {
                    eprintln!(
                        "fd={} exceeded MAX_HEADER_BYTES ({} bytes) — 400 Bad Request",
                        conn.stream.as_raw_fd(),
                        MAX_HEADER_BYTES
                    );
                    send_error_with_headers(conn, 400, "Bad Request", true, &[]);
                    return ReadOutcome::WantWrite;
                }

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
                                    conn.current_req = Some(conn::Request {
                                        method,
                                        target,
                                        version,
                                        headers,
                                    });

                                    // NEW: once we have Host:, use the matched vhost’s body limit
                                    if let Some(req) = &conn.current_req {
                                        let host_hdr = req
                                            .headers
                                            .iter()
                                            .find(|(k, _)| k.eq_ignore_ascii_case("host"))
                                            .map(|(_, v)| v.as_str())
                                            .unwrap_or("");
                                        limit = crate::config::select_server(&lh, lp, host_hdr)
                                            .client_max_body_size;
                                    }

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

                                    // ------- dispatch (wait for body if POST with Content-Length) -------
                                    if let Some(req) = conn.current_req.take() {
                                        let k = conn.headers_end.expect("headers_end set");

                                        if req.method.eq_ignore_ascii_case("POST") {
                                            let (te_is_chunked, te_invalid) =
                                                analyze_transfer_encoding(&req.headers);
                                            let cl_validated =
                                                match validate_content_length(&req.headers) {
                                                    Ok(v) => v,
                                                    Err(_) => {
                                                        send_error_with_headers(
                                                            conn,
                                                            400,
                                                            "Bad Request",
                                                            true,
                                                            &[],
                                                        );
                                                        return ReadOutcome::WantWrite;
                                                    }
                                                };

                                            if te_invalid {
                                                send_error_with_headers(
                                                    conn,
                                                    400,
                                                    "Bad Request",
                                                    true,
                                                    &[],
                                                );
                                                return ReadOutcome::WantWrite;
                                            }
                                            if te_is_chunked && cl_validated.is_some() {
                                                send_error_with_headers(
                                                    conn,
                                                    400,
                                                    "Bad Request",
                                                    true,
                                                    &[],
                                                );
                                                return ReadOutcome::WantWrite;
                                            }

                                            if te_is_chunked {
                                                match parse_chunked_body(&conn.in_buf, k, limit) {
                                                    Ok(Some((body, consumed))) => {
                                                        conn.in_buf.drain(..consumed);
                                                        handle_request(
                                                            conn,
                                                            &req.method,
                                                            &req.target,
                                                            &req.version,
                                                            &req.headers,
                                                            Some(&body),
                                                        );
                                                        conn.headers_end = None;
                                                        if was_empty && !conn.out_buf.is_empty() {
                                                            return ReadOutcome::WantWrite;
                                                        }
                                                    }
                                                    Ok(None) => {
                                                        conn.current_req = Some(req);
                                                        continue;
                                                    }
                                                    Err(msg) => {
                                                        let (code, reason) =
                                                            if msg == "body too large" {
                                                                (413, "Payload Too Large")
                                                            } else {
                                                                (400, "Bad Request")
                                                            };
                                                        send_error_with_headers(
                                                            conn,
                                                            code,
                                                            reason,
                                                            true,
                                                            &[],
                                                        );
                                                        return ReadOutcome::WantWrite;
                                                    }
                                                }
                                            } else if let Some(cl) = cl_validated {
                                                if cl > limit {
                                                    send_error_with_headers(
                                                        conn,
                                                        413,
                                                        "Payload Too Large",
                                                        true,
                                                        &[],
                                                    );
                                                    return ReadOutcome::WantWrite;
                                                }
                                                let have = conn.in_buf.len().saturating_sub(k);
                                                if have < cl {
                                                    conn.current_req = Some(req);
                                                    continue;
                                                }
                                                let body_buf = conn.in_buf[k..k + cl].to_vec();
                                                conn.in_buf.drain(..k + cl);
                                                handle_request(
                                                    conn,
                                                    &req.method,
                                                    &req.target,
                                                    &req.version,
                                                    &req.headers,
                                                    Some(&body_buf),
                                                );
                                                conn.headers_end = None;
                                                if was_empty && !conn.out_buf.is_empty() {
                                                    return ReadOutcome::WantWrite;
                                                }
                                            } else {
                                                send_error_with_headers(
                                                    conn,
                                                    411,
                                                    "Length Required",
                                                    true,
                                                    &[],
                                                );
                                                return ReadOutcome::WantWrite;
                                            }
                                        } else {
                                            // Non-POST: no request-body required → just dispatch headers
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
                    let req = conn.current_req.take().unwrap();
                    let host_hdr = req
                        .headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("host"))
                        .map(|(_, v)| v.as_str())
                        .unwrap_or("");
                    limit = crate::config::select_server(&lh, lp, host_hdr).client_max_body_size;

                    if req.method.eq_ignore_ascii_case("POST") {
                        let (te_is_chunked, te_invalid) = analyze_transfer_encoding(&req.headers);
                        let cl_validated = match validate_content_length(&req.headers) {
                            Ok(v) => v,
                            Err(_) => {
                                send_error_with_headers(conn, 400, "Bad Request", true, &[]);
                                return ReadOutcome::WantWrite;
                            }
                        };

                        if te_invalid {
                            send_error_with_headers(conn, 400, "Bad Request", true, &[]);
                            return ReadOutcome::WantWrite;
                        }
                        if te_is_chunked && cl_validated.is_some() {
                            send_error_with_headers(conn, 400, "Bad Request", true, &[]);
                            return ReadOutcome::WantWrite;
                        }

                        if te_is_chunked {
                            match parse_chunked_body(&conn.in_buf, k, limit) {
                                Ok(Some((body, consumed))) => {
                                    conn.in_buf.drain(..consumed);
                                    handle_request(
                                        conn,
                                        &req.method,
                                        &req.target,
                                        &req.version,
                                        &req.headers,
                                        Some(&body),
                                    );
                                    conn.headers_end = None;
                                    if was_empty && !conn.out_buf.is_empty() {
                                        return ReadOutcome::WantWrite;
                                    }
                                }
                                Ok(None) => {
                                    conn.current_req = Some(req);
                                    // keep reading
                                }
                                Err(msg) => {
                                    let (code, reason) = if msg == "body too large" {
                                        (413, "Payload Too Large")
                                    } else {
                                        (400, "Bad Request")
                                    };
                                    send_error_with_headers(conn, code, reason, true, &[]);
                                    return ReadOutcome::WantWrite;
                                }
                            }
                        } else if let Some(cl) = cl_validated {
                            if cl > limit {
                                send_error_with_headers(conn, 413, "Payload Too Large", true, &[]);
                                return ReadOutcome::WantWrite;
                            }
                            let have = conn.in_buf.len().saturating_sub(k);
                            if have < cl {
                                conn.current_req = Some(req);
                            } else {
                                let body_vec = conn.in_buf[k..k + cl].to_vec();
                                conn.in_buf.drain(..k + cl);
                                handle_request(
                                    conn,
                                    &req.method,
                                    &req.target,
                                    &req.version,
                                    &req.headers,
                                    Some(&body_vec),
                                );
                                conn.headers_end = None;
                                if was_empty && !conn.out_buf.is_empty() {
                                    return ReadOutcome::WantWrite;
                                }
                            }
                        } else {
                            send_error_with_headers(conn, 411, "Length Required", true, &[]);
                            return ReadOutcome::WantWrite;
                        }
                    } else {
                        // Non-POST: no request-body required → just dispatch headers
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
