#![cfg(unix)]

use crate::net::conn;
use crate::net::conn::Conn;
use crate::net::reactor::constants::{MAX_INBUF, SMALL_BODY_MAX};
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

pub(crate) fn read_all(conn: &mut Conn) -> ReadOutcome {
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
                add_in(nread);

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
                    let req = conn.current_req.take().unwrap();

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
