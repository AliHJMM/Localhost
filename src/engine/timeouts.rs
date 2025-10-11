#![cfg(unix)]

use crate::net::conn::{Conn, ConnState};
use crate::net::epoll::{Epoll, IN, OUT, RDHUP};
use crate::net::reactor::constants::{HEADER_TIMEOUT_MS, IDLE_TIMEOUT_MS, WRITE_TIMEOUT_MS};
use crate::net::reactor::response::enqueue_response;
use std::collections::HashMap;
use std::os::fd::RawFd;
use std::time::Instant;

use super::drop_conn;

pub(crate) fn sweep_timeouts(ep: &Epoll, conns: &mut HashMap<RawFd, Conn>) {
    let now = Instant::now();
    let mut to_close: Vec<(RawFd, &'static str)> = Vec::new();

    for (&fd, conn) in conns.iter_mut() {
        let idle_ms = now
            .saturating_duration_since(conn.last_activity)
            .as_millis() as u64;

        match conn.state {
            ConnState::Reading => {
                if conn.in_buf.is_empty() && idle_ms > IDLE_TIMEOUT_MS {
                    to_close.push((fd, "idle timeout"));
                    continue;
                }
                if conn.headers_end.is_none()
                    && !conn.in_buf.is_empty()
                    && idle_ms > HEADER_TIMEOUT_MS
                {
                    let body = b"<!doctype html><title>408 Request Timeout</title>\
             <h1>408 Request Timeout</h1><p>Header timeout.</p>";
                    let hdrs = [
                        ("Content-Type", "text/html; charset=utf-8".into()),
                        ("Connection", "close".into()),
                    ];
                    enqueue_response(conn, "408 Request Timeout", &hdrs, body);
                    conn.want_close = true;
                    conn.state = ConnState::Writing;
                    conn.write_since = Some(now);
                    let _ = ep.modify(fd, IN | OUT | RDHUP);
                }
            }
            ConnState::Writing => {
                if let Some(since) = conn.write_since {
                    let write_ms = now.saturating_duration_since(since).as_millis() as u64;
                    if write_ms > WRITE_TIMEOUT_MS {
                        to_close.push((fd, "write timeout"));
                        continue;
                    }
                } else {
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
