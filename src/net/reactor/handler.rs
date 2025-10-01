#![cfg(unix)]

use crate::net::conn::Conn;
use crate::net::reactor::http::{guess_mime, map_target_to_path};
use crate::net::reactor::response::send_error_with_headers;
use std::fs;
use std::path::Path;

pub fn handle_request(
    conn: &mut Conn,
    method: &str,
    target: &str,
    _version: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
) {
    // Honor client-initiated close
    let want_close = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("connection") && v.eq_ignore_ascii_case("close"));

    let send_err = |conn: &mut Conn, code: u16, reason: &str| {
        send_error_with_headers(conn, code, reason, want_close, &[]);
    };

    match method {
        "GET" | "HEAD" => {
            let Some(path) = map_target_to_path(target) else {
                send_err(conn, 400, "Bad Request");
                return;
            };
            match fs::metadata(&path) {
                Ok(meta) if meta.is_file() => match fs::read(&path) {
                    Ok(mut bytes) => {
                        let mime = guess_mime(Path::new(&path)).to_string();
                        if method == "HEAD" {
                            bytes.clear();
                        }
                        let mut hdrs = vec![("Content-Type", mime)];
                        if want_close {
                            hdrs.push(("Connection", "close".into()));
                        }
                        crate::net::reactor::response::enqueue_response(
                            conn, "200 OK", &hdrs, &bytes,
                        );
                        if want_close {
                            conn.want_close = true;
                        }
                    }
                    Err(_) => send_err(conn, 500, "Internal Server Error"),
                },
                Ok(_) => send_err(conn, 403, "Forbidden"),
                Err(_) => send_err(conn, 404, "Not Found"),
            }
        }
        "POST" => {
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
            crate::net::reactor::response::enqueue_response(conn, "200 OK", &hdrs, msg.as_bytes());
            if want_close {
                conn.want_close = true;
            }
        }
        _ => {
            let allow = "GET, HEAD, POST";
            send_error_with_headers(
                conn,
                405,
                "Method Not Allowed",
                true,
                &[("Allow", allow.into())],
            );
        }
    }
}
