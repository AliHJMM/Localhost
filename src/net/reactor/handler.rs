#![cfg(unix)]

use crate::net::conn::Conn;
use crate::net::reactor::http::{guess_mime, safe_join};
use crate::net::reactor::response::send_error_with_headers;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

// pick the longest path_prefix that matches target
fn pick_route<'a>(
    routes: &'a [crate::config::EffectiveRoute],
    target: &str,
) -> &'a crate::config::EffectiveRoute {
    let mut best = &routes[0];
    let mut best_len = 0usize;
    for r in routes {
        if target.starts_with(&r.path_prefix) {
            let l = r.path_prefix.len();
            if l > best_len {
                best = r;
                best_len = l;
            }
        }
    }
    best
}

// simple directory listing
fn render_dir_listing(dir: &Path, request_path: &str) -> Option<Vec<u8>> {
    let mut entries = Vec::new();
    let ok = fs::read_dir(dir).ok()?;
    for e in ok {
        if let Ok(ent) = e {
            if let Some(name) = ent.file_name().to_str() {
                entries.push(name.to_string());
            }
        }
    }
    entries.sort();
    let mut html = String::new();
    html.push_str("<!doctype html><title>Index of ");
    html.push_str(request_path);
    html.push_str("</title><h1>Index of ");
    html.push_str(request_path);
    html.push_str("</h1><ul>");
    if request_path != "/" {
        html.push_str(r#"<li><a href="../">../</a></li>"#);
    }
    for n in entries {
        html.push_str(&format!(r#"<li><a href="{0}">{0}</a></li>"#, n));
    }
    html.push_str("</ul>");
    Some(html.into_bytes())
}

pub fn handle_request(
    conn: &mut Conn,
    method: &str,
    target: &str,
    _version: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
) {
    let _cfg = crate::config::get();
    let (lh, lp) = match conn.stream.local_addr() {
        Ok(sa) => (sa.ip().to_string(), sa.port()),
        Err(_) => ("127.0.0.1".to_string(), 0),
    };
    let req_host = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("host"))
        .map(|(_, v)| v.as_str())
        .unwrap_or("");

    // pick vhost, then a route by longest prefix
    let srv = crate::config::select_server(&lh, lp, req_host);
    let route = pick_route(&srv.routes, target);

    // client-initiated close?
    let want_close = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("connection") && v.eq_ignore_ascii_case("close"));

    let send_err = |conn: &mut Conn, code: u16, reason: &str| {
        send_error_with_headers(conn, code, reason, want_close, &[]);
    };

    // redirect route
    if let Some(redir) = &route.redirect {
        let mut hdrs = vec![("Location", redir.to.clone())];
        if want_close {
            hdrs.push(("Connection", "close".into()));
        }
        crate::net::reactor::response::enqueue_response(
            conn,
            &format!(
                "{} {}",
                redir.code,
                if redir.code == 301 {
                    "Moved Permanently"
                } else {
                    "Found"
                }
            ),
            &hdrs,
            &[],
        );
        if want_close {
            conn.want_close = true;
        }
        return;
    }

    // methods whitelist
    if !route.methods.iter().any(|m| m.eq_ignore_ascii_case(method)) {
        let allow = route.methods.join(", ");
        send_error_with_headers(conn, 405, "Method Not Allowed", true, &[("Allow", allow)]);
        return;
    }

    match method {
        "GET" | "HEAD" => {
            let (mut path, dirish) = match safe_join(&route.root, target) {
                Some(x) => x,
                None => {
                    send_err(conn, 400, "Bad Request");
                    return;
                }
            };

            // if directory-ish: try index, else maybe dir listing
            let meta = fs::metadata(&path);
            let mut used_index = false;
            let mut is_dir = false;
            if let Ok(m) = &meta {
                is_dir = m.is_dir();
            }
            if dirish || is_dir {
                let mut idx = path.clone();
                if !is_dir { /* path points to a file-like, but dirish query */ }
                idx.push(&route.index);
                if fs::metadata(&idx).map(|m| m.is_file()).unwrap_or(false) {
                    path = idx;
                    used_index = true;
                } else if route.dir_listing && is_dir {
                    if let Some(html) = render_dir_listing(&path, target) {
                        let mut hdrs = vec![("Content-Type", "text/html; charset=utf-8".into())];
                        if want_close {
                            hdrs.push(("Connection", "close".into()));
                        }
                        crate::net::reactor::response::enqueue_response(
                            conn, "200 OK", &hdrs, &html,
                        );
                        if want_close {
                            conn.want_close = true;
                        }
                        return;
                    } else {
                        send_err(conn, 500, "Internal Server Error");
                        return;
                    }
                } else {
                    // no index, no listing
                    send_err(conn, 403, "Forbidden");
                    return;
                }
            }

            match fs::metadata(&path) {
                Ok(meta) if meta.is_file() => {
                    let mime = guess_mime(Path::new(&path)).to_string();

                    if method.eq_ignore_ascii_case("HEAD") {
                        // Send accurate Content-Length but no body
                        let mut hdrs = vec![
                            ("Content-Type", mime),
                            ("Content-Length", meta.len().to_string()),
                        ];
                        if want_close {
                            hdrs.push(("Connection", "close".into()));
                        }
                        crate::net::reactor::response::enqueue_response(conn, "200 OK", &hdrs, &[]);
                        if want_close {
                            conn.want_close = true;
                        }
                    } else {
                        // GET (and others that reach here) → include body
                        match fs::read(&path) {
                            Ok(bytes) => {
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
                        }
                    }
                }
                Ok(_) => {
                    // it’s a dir but we didn’t handle above → forbid
                    if !used_index {
                        send_err(conn, 403, "Forbidden");
                    } else {
                        send_err(conn, 404, "Not Found");
                    }
                }
                Err(_) => send_err(conn, 404, "Not Found"),
            }
        }

        "POST" => {
            // (unchanged behavior; routes.methods already gates it)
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

        "DELETE" => {
            // Resolve the target under the route root
            let (path, dirish) = match safe_join(&route.root, target) {
                Some(x) => x,
                None => {
                    send_err(conn, 400, "Bad Request");
                    return;
                }
            };

            // Directories are not deletable here
            match fs::metadata(&path) {
                Ok(meta) if meta.is_file() && !dirish => {
                    match fs::remove_file(&path) {
                        Ok(()) => {
                            // Success: 204 No Content
                            let mut hdrs: Vec<(&str, String)> = Vec::new();
                            if want_close {
                                hdrs.push(("Connection", "close".into()));
                            }
                            crate::net::reactor::response::enqueue_response(
                                conn,
                                "204 No Content",
                                &hdrs,
                                &[],
                            );
                            if want_close {
                                conn.want_close = true;
                            }
                        }
                        Err(e) => {
                            // Permission problem → 403, otherwise 500
                            if e.kind() == ErrorKind::PermissionDenied {
                                send_err(conn, 403, "Forbidden");
                            } else {
                                send_err(conn, 500, "Internal Server Error");
                            }
                        }
                    }
                }
                Ok(meta) if meta.is_dir() || dirish => {
                    // We don’t delete directories in this simple server
                    send_err(conn, 403, "Forbidden");
                }
                Ok(_) => {
                    // Not a regular file
                    send_err(conn, 403, "Forbidden");
                }
                Err(e) => {
                    if e.kind() == ErrorKind::NotFound {
                        send_err(conn, 404, "Not Found");
                    } else {
                        send_err(conn, 500, "Internal Server Error");
                    }
                }
            }
        }

        _ => {
            // methods[] already filtered; this is a safety fallback
            let allow = route.methods.join(", ");
            send_error_with_headers(conn, 405, "Method Not Allowed", true, &[("Allow", allow)]);
        }
    }
}
