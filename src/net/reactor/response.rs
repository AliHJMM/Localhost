#![cfg(unix)]

use crate::net::conn::Conn;
use crate::net::reactor::constants::MAX_OUTBUF;
use crate::net::reactor::metrics::{inc_req, inc_status};

use chrono::{DateTime, Utc};
use std::fs;
use std::os::fd::AsRawFd;
use std::time::SystemTime;

pub fn enqueue_response(conn: &mut Conn, status: &str, headers: &[(&str, String)], body: &[u8]) {
    inc_req();
    if let Some(code) = status
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<u16>().ok())
    {
        inc_status(code);
    }

    let mut head = format!("HTTP/1.1 {}\r\n", status);
    let now: DateTime<Utc> = SystemTime::now().into();
    head.push_str(&format!(
        "Date: {}\r\n",
        now.format("%a, %d %b %Y %H:%M:%S GMT")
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

    // Back-pressure: refuse to enqueue responses that would overflow out_buf
    let projected = conn.out_buf.len() + head.len() + body.len();
    if projected > MAX_OUTBUF {
        // Replace with a tiny 503 and close
        let tiny = b"<!doctype html><title>503 Service Unavailable</title>\
                 <h1>503 Service Unavailable</h1><p>Server busy.</p>";
        let mut minimal = String::new();
        minimal.push_str("HTTP/1.1 503 Service Unavailable\r\n");
        minimal.push_str(&format!(
            "Date: {}\r\n",
            now.format("%a, %d %b %Y %H:%M:%S GMT")
        ));
        minimal.push_str("Server: localhost-rs/0.1\r\n");
        minimal.push_str(&format!("Content-Length: {}\r\n", tiny.len()));
        minimal.push_str("Content-Type: text/html; charset=utf-8\r\n");
        minimal.push_str("Connection: close\r\n\r\n");
        conn.out_buf.extend_from_slice(minimal.as_bytes());
        conn.out_buf.extend_from_slice(tiny);
        conn.want_close = true;
        println!(
            "fd={} -> 503 Service Unavailable (back-pressure, queued {} bytes)",
            conn.stream.as_raw_fd(),
            minimal.len() + tiny.len()
        );
        return;
    }

    conn.out_buf.extend_from_slice(head.as_bytes());
    conn.out_buf.extend_from_slice(body);

    println!(
        "fd={} -> {} (queued {} bytes)",
        conn.stream.as_raw_fd(),
        status,
        head.len() + body.len()
    );
}

fn load_error_body(conn: &Conn, code: u16, reason: &str) -> Vec<u8> {
    let (lh, lp) = match conn.stream.local_addr() {
        Ok(sa) => (sa.ip().to_string(), sa.port()),
        Err(_) => ("127.0.0.1".to_string(), 0),
    };
    let base = crate::config::error_pages_for(&lh, lp);
    let mut p = std::path::PathBuf::from(base);
    p.push(format!("{code}.html"));
    match fs::read(&p) {
        Ok(bytes) => bytes,
        Err(_) => format!(
            "<!doctype html><title>{0} {1}</title><h1>{0} {1}</h1><p>The server returned an error.</p>\n",
            code, reason
        ).into_bytes(),
    }
}

pub fn send_error_with_headers(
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
    let body = load_error_body(conn, code, reason);
    enqueue_response(conn, &format!("{code} {reason}"), &hdrs, &body);
    if want_close {
        conn.want_close = true;
    }
}
