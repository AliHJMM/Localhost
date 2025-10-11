#![cfg(unix)]

use crate::net::conn::Conn;
use crate::net::reactor::cgi::{run_python_cgi, CgiError};
use crate::net::reactor::cookies::{parse_cookie, set_cookie_sid};
use crate::net::reactor::http::{guess_mime, safe_join};
use crate::net::reactor::response::send_error_with_headers;
use crate::net::reactor::session;
use std::fs;

use std::io::ErrorKind;
use std::path::Path;

fn split_target_path_query(target: &str) -> (&str, &str) {
    if let Some(i) = target.find('?') {
        (&target[..i], &target[i + 1..])
    } else {
        (target, "")
    }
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

    // ---- Session bootstrap: read Cookie:sid, else create & issue Set-Cookie ----
    let cookie_hdr = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        .map(|(_, v)| v.as_str())
        .unwrap_or("");

    let sid_from_cookie = if !cookie_hdr.is_empty() {
        parse_cookie(cookie_hdr)
            .into_iter()
            .find(|(k, _)| k == "sid")
            .map(|(_, v)| v)
    } else {
        None
    };

    let (sid, is_new_sid) = session::touch_or_create(sid_from_cookie.as_deref());
    let set_cookie_header: Option<String> = if is_new_sid {
        Some(set_cookie_sid(&sid))
    } else {
        None
    };

    let want_close = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("connection") && v.eq_ignore_ascii_case("close"));

    let srv = crate::config::select_server(&lh, lp, req_host);

    // pick the route by longest prefix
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

    let route = pick_route(&srv.routes, target);

    // Map the request target to a path relative to the route root by removing the route's path_prefix.
    // Always return a leading-slash path like "/foo" or "/" (preserve trailing slash semantics).
    fn target_under_route(target: &str, prefix: &str) -> String {
        if prefix == "/" {
            // root route: use target as-is
            return target.to_string();
        }
        if let Some(rest) = target.strip_prefix(prefix) {
            if rest.is_empty() {
                "/".to_string()
            } else if rest.starts_with('/') {
                rest.to_string()
            } else {
                format!("/{}", rest)
            }
        } else {
            // If it doesn't actually start with the prefix (shouldn't happen after routing), treat as "/"
            "/".to_string()
        }
    }

    // ---- Demo endpoint: /session ----
    // GET /session -> increments "visits" counter and shows session info
    if method.eq_ignore_ascii_case("GET") && target == "/session" {
        let guard = session::get_session_mut(&sid).expect("session exists");
        let visits = guard.incr("visits");

        let (data, last_seen) = guard.read().unwrap();
        let since_ms = last_seen.elapsed().as_millis();

        let body = format!(
            "<!doctype html><title>Session</title>\
         <h1>Session</h1>\
         <p><b>sid:</b> {}</p>\
         <p><b>visits:</b> {}</p>\
         <p><b>last_seen:</b> {:?} ago ({} ms)</p>\
         <pre>{:#?}</pre>",
            sid,
            visits,
            last_seen.elapsed(),
            since_ms,
            data
        );

        let mut hdrs = vec![("Content-Type", "text/html; charset=utf-8".into())];
        if let Some(sc) = &set_cookie_header {
            hdrs.push(("Set-Cookie", sc.clone()));
        }
        if want_close {
            hdrs.push(("Connection", "close".into()));
        }
        crate::net::reactor::response::enqueue_response(conn, "200 OK", &hdrs, body.as_bytes());
        if want_close {
            conn.want_close = true;
        }
        return;
    }

    let send_err = |conn: &mut Conn, code: u16, reason: &str| {
        if let Some(sc) = &set_cookie_header {
            send_error_with_headers(
                conn,
                code,
                reason,
                want_close,
                &[("Set-Cookie", sc.clone())],
            );
        } else {
            send_error_with_headers(conn, code, reason, want_close, &[]);
        }
    };

    if let Some(redir) = &route.redirect {
        let mut hdrs = vec![("Location", redir.to.clone())];
        if let Some(sc) = &set_cookie_header {
            hdrs.push(("Set-Cookie", sc.clone()));
        }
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

    if !route.methods.iter().any(|m| m.eq_ignore_ascii_case(method)) {
        let allow = route.methods.join(", ");
        let mut extra = vec![("Allow", allow)];
        if let Some(sc) = &set_cookie_header {
            extra.push(("Set-Cookie", sc.clone()));
        }
        send_error_with_headers(conn, 405, "Method Not Allowed", true, &extra);
        return;
    }

    // --- CGI handling (only for routes with cgi_ext) ---
    if let Some(ext) = &route.cgi_ext {
        let (path_only, query) = split_target_path_query(target);

        // Derive the script path relative to the route root
        let pi = path_only
            .strip_prefix(&route.path_prefix)
            .unwrap_or(path_only);
        let pi_rel = pi.trim_start_matches('/');

        let mut script_path = std::path::PathBuf::from(&route.root);
        if !pi_rel.is_empty() {
            script_path.push(pi_rel);
        }

        let is_cgi = script_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case(ext))
            .unwrap_or(false);

        if is_cgi && script_path.is_file() {
            // Build CGI env
            let mut env = std::collections::HashMap::<String, String>::new();
            env.insert("REQUEST_METHOD".into(), method.to_string());
            env.insert("QUERY_STRING".into(), query.to_string());

            if let Some((_, v)) = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            {
                env.insert("CONTENT_LENGTH".into(), v.clone());
            }
            if let Some((_, v)) = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            {
                env.insert("CONTENT_TYPE".into(), v.clone());
            }

            // Full, normalized path to script
            let full = script_path.canonicalize().unwrap_or(script_path.clone());
            env.insert("PATH_INFO".into(), full.to_string_lossy().to_string());

            // Get content type from headers
            let content_type = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                .map(|(_, v)| v.as_str());

            // Run the CGI (python3 for .py)
            match run_python_cgi(
                script_path.to_str().unwrap_or(""),
                method,
                query,
                body,
                content_type,
            ) {
                Ok((status, cgi_ct, mut b)) => {
                    // For HEAD, suppress body
                    if method.eq_ignore_ascii_case("HEAD") {
                        b.clear();
                    }

                    let mut hdrs: Vec<(&str, String)> = Vec::new();

                    if let Some(sc) = &set_cookie_header {
                        hdrs.push(("Set-Cookie", sc.clone()));
                    }
                    if let Some(ct) = cgi_ct {
                        hdrs.push(("Content-Type", ct));
                    } else {
                        hdrs.push(("Content-Type", "text/plain; charset=utf-8".into()));
                    }
                    if want_close {
                        hdrs.push(("Connection", "close".into()));
                    }

                    crate::net::reactor::response::enqueue_response(conn, &status, &hdrs, &b);
                    if want_close {
                        conn.want_close = true;
                    }
                }
                Err(CgiError::Timeout) => {
                    send_err(conn, 504, "Gateway Timeout");
                }
                Err(CgiError::OutputTooLarge) => {
                    send_err(conn, 502, "Bad Gateway");
                }
                Err(CgiError::ExecutionFailed(_e)) => {
                    // eprintln!("CGI failed: {_e}");
                    send_err(conn, 502, "Bad Gateway");
                }
            }
            // IMPORTANT: do not fall through to static handling
            return;
        }
    }

    match method {
        "GET" | "HEAD" => {
            let eff_target = target_under_route(target, &route.path_prefix);
            let (mut path, dirish) = match safe_join(&route.root, &eff_target) {
                Some(x) => x,
                None => {
                    send_err(conn, 400, "Bad Request");
                    return;
                }
            };

            let meta = fs::metadata(&path);
            let mut used_index = false;
            let mut is_dir = false;
            if let Ok(m) = &meta {
                is_dir = m.is_dir();
            }

            if dirish || is_dir {
                let mut idx = path.clone();
                idx.push(&route.index);
                if fs::metadata(&idx).map(|m| m.is_file()).unwrap_or(false) {
                    path = idx;
                    used_index = true;
                } else if route.dir_listing && is_dir {
                    if let Some(html) = super::handler::render_dir_listing(&path, target) {
                        let mut hdrs = vec![("Content-Type", "text/html; charset=utf-8".into())];
                        if let Some(sc) = &set_cookie_header {
                            hdrs.push(("Set-Cookie", sc.clone()));
                        }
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
                    send_err(conn, 403, "Forbidden");
                    return;
                }
            }

            match fs::metadata(&path) {
                Ok(meta) if meta.is_file() => {
                    let mime = guess_mime(Path::new(&path)).to_string();
                    if method.eq_ignore_ascii_case("HEAD") {
                        let mut hdrs = vec![
                            ("Content-Type", mime),
                            ("Content-Length", meta.len().to_string()),
                        ];
                        if let Some(sc) = &set_cookie_header {
                            hdrs.push(("Set-Cookie", sc.clone()));
                        }
                        if want_close {
                            hdrs.push(("Connection", "close".into()));
                        }

                        crate::net::reactor::response::enqueue_response(conn, "200 OK", &hdrs, &[]);
                        if want_close {
                            conn.want_close = true;
                        }
                    } else {
                        match fs::read(&path) {
                            Ok(bytes) => {
                                let mut hdrs = vec![("Content-Type", mime)];
                                if let Some(sc) = &set_cookie_header {
                                    hdrs.push(("Set-Cookie", sc.clone()));
                                }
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
            // —— multipart parsing + save to disk ——
            let ct = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                .map(|(_, v)| v.as_str())
                .unwrap_or("");

            if let Some(boundary) = crate::net::reactor::multipart::extract_boundary(ct) {
                let body = match body {
                    Some(b) => b,
                    None => {
                        send_err(conn, 400, "Bad Request");
                        return;
                    }
                };

                let limit_total = srv.client_max_body_size;
                match crate::net::reactor::multipart::parse_multipart(body, &boundary, limit_total)
                {
                    Ok(parts) => {
                        use crate::net::reactor::constants::MAX_UPLOAD_PART_BYTES;
                        use std::fs;
                        use std::path::PathBuf;

                        // upload dir = <route.root>/uploads
                        let mut upload_dir = PathBuf::from(&route.root);
                        upload_dir.push("uploads");
                        if let Err(e) = fs::create_dir_all(&upload_dir) {
                            eprintln!("create_dir_all {:?}: {}", upload_dir, e);
                            send_err(conn, 500, "Internal Server Error");
                            return;
                        }

                        // helper: sanitize file names (prevent traversal; keep readable names)
                        fn sanitize_filename(raw: &str) -> String {
                            let base = raw.rsplit(|c| c == '/' || c == '\\').next().unwrap_or(raw);
                            let mut out = String::with_capacity(base.len());
                            for ch in base.chars() {
                                let ok = ch.is_ascii_alphanumeric()
                                    || ch == '.'
                                    || ch == '-'
                                    || ch == '_';
                                out.push(if ok { ch } else { '_' });
                            }
                            if out.is_empty() {
                                "_upload".to_string()
                            } else {
                                out
                            }
                        }

                        // helper: avoid overwrite by adding -N suffix if needed
                        fn uniquify(mut p: PathBuf) -> PathBuf {
                            if !p.exists() {
                                return p;
                            }
                            let (stem, ext) = {
                                let file =
                                    p.file_name().and_then(|s| s.to_str()).unwrap_or("_upload");
                                match file.rsplit_once('.') {
                                    Some((s, e)) => (s.to_string(), Some(e.to_string())),
                                    None => (file.to_string(), None),
                                }
                            };
                            for i in 1..=9999 {
                                let mut cand = p.clone();
                                let name = if let Some(ext) = &ext {
                                    format!("{}-{}.{}", stem, i, ext)
                                } else {
                                    format!("{}-{}", stem, i)
                                };
                                cand.set_file_name(name);
                                if !cand.exists() {
                                    return cand;
                                }
                            }
                            p
                        }

                        // iterate parts, save only file parts (those which have filename)
                        let mut saved: Vec<(String, usize)> = Vec::new();
                        for part in parts {
                            if let Some(fname) = &part.filename {
                                if part.data.len() > MAX_UPLOAD_PART_BYTES {
                                    eprintln!(
                                        "per-part limit exceeded: {} > {}",
                                        part.data.len(),
                                        MAX_UPLOAD_PART_BYTES
                                    );
                                    send_err(conn, 413, "Payload Too Large");
                                    return;
                                }

                                // choose final path
                                let clean = sanitize_filename(fname);
                                let mut path = upload_dir.clone();
                                path.push(&clean);
                                path = uniquify(path);

                                if let Err(e) = fs::write(&path, &part.data) {
                                    eprintln!("write {:?} failed: {}", path, e);
                                    send_err(conn, 500, "Internal Server Error");
                                    return;
                                }

                                // record a relative path for response (under route root)
                                let rel = path
                                    .strip_prefix(&route.root)
                                    .ok()
                                    .and_then(|p| p.to_str().map(|s| s.replace('\\', "/")))
                                    .unwrap_or_else(|| path.to_string_lossy().to_string());
                                saved.push((rel, part.data.len()));
                            } else {
                                // regular form field; ignore for now (could parse later)
                            }
                        }

                        // Build 201 JSON (simple)
                        let mut json = String::from("{\"created\":[");
                        for (i, (p, n)) in saved.iter().enumerate() {
                            if i > 0 {
                                json.push(',');
                            }
                            json.push_str(&format!("{{\"path\":\"{}\",\"bytes\":{}}}", p, n));
                        }
                        json.push_str("]}");

                        let mut hdrs =
                            vec![("Content-Type", "application/json; charset=utf-8".into())];

                        if let Some((first_path, _)) = saved.get(0) {
                            let loc = format!("/{}", first_path.trim_start_matches('/'));
                            hdrs.push(("Location", loc));
                        }
                        if let Some(sc) = &set_cookie_header {
                            hdrs.push(("Set-Cookie", sc.clone()));
                        }
                        if want_close {
                            hdrs.push(("Connection", "close".into()));
                        }

                        crate::net::reactor::response::enqueue_response(
                            conn,
                            "201 Created",
                            &hdrs,
                            json.as_bytes(),
                        );
                        if want_close {
                            conn.want_close = true;
                        }
                    }
                    Err(e) => {
                        eprintln!("multipart parse error: {}", e);
                        send_err(conn, 400, "Bad Request");
                    }
                }
                return;
            }

            // —— Fallback: non-multipart POST (existing) ——
            let received = body.map(|b| b.len()).unwrap_or(0);
            let msg = format!(
                "<!doctype html><title>POST OK</title>\
                 <h1>POST received</h1><p>Body bytes: {}</p>",
                received
            );
            let mut hdrs = vec![("Content-Type", "text/html; charset=utf-8".into())];
            if let Some(sc) = &set_cookie_header {
                hdrs.push(("Set-Cookie", sc.clone()));
            }
            if want_close {
                hdrs.push(("Connection", "close".into()));
            }

            crate::net::reactor::response::enqueue_response(conn, "200 OK", &hdrs, msg.as_bytes());
            if want_close {
                conn.want_close = true;
            }
        }

        "DELETE" => {
            let eff_target = target_under_route(target, &route.path_prefix);
            let (path, dirish) = match safe_join(&route.root, &eff_target) {
                Some(x) => x,
                None => {
                    send_err(conn, 400, "Bad Request");
                    return;
                }
            };

            match fs::metadata(&path) {
                Ok(meta) if meta.is_file() && !dirish => match fs::remove_file(&path) {
                    Ok(()) => {
                        let mut hdrs: Vec<(&str, String)> = Vec::new();
                        if let Some(sc) = &set_cookie_header {
                            hdrs.push(("Set-Cookie", sc.clone()));
                        }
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
                        if e.kind() == ErrorKind::PermissionDenied {
                            send_err(conn, 403, "Forbidden");
                        } else {
                            send_err(conn, 500, "Internal Server Error");
                        }
                    }
                },
                Ok(meta) if meta.is_dir() || dirish => {
                    send_err(conn, 403, "Forbidden");
                }
                Ok(_) => {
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
            let allow = route.methods.join(", ");
            let mut extra = vec![("Allow", allow)];
            if let Some(sc) = &set_cookie_header {
                extra.push(("Set-Cookie", sc.clone()));
            }
            send_error_with_headers(conn, 405, "Method Not Allowed", true, &extra);
        }
    }
}

// kept private above; expose it here for GET dir listing reuse
pub(crate) fn render_dir_listing(dir: &Path, request_path: &str) -> Option<Vec<u8>> {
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
