#![cfg(unix)]

use super::Connection::{split_path_head};
use super::types::Server;
use crate::config::routes::{RouteHandler, RoutingTable};
use crate::handlers::cgi_handler::run_cgi_with_epoll;
use crate::handlers::errors::generate_error_response;
use crate::handlers::uploads::handle_upload;
use crate::http::{Request, Response};
use std::time::Duration;
use crate::handlers::static_file;
use crate::server::unix::http::static_file::serve_static_with_options;
pub(super) trait ServerHttpHandler {
    fn decode_request(&mut self, buf: &[u8]) -> Option<Response>;
    fn handle_request(&self, req: &Request) -> Response;
    fn get_routes_for_host(&self, host_hdr: Option<&str>) -> &RoutingTable;
}

impl ServerHttpHandler for Server {
    fn decode_request(&mut self, buf: &[u8]) -> Option<Response> {
        let sep_crlf = b"\r\n\r\n";
        let sep_lf = b"\n\n";
        let (head_end, sep_len) =
            if let Some(p) = buf.windows(sep_crlf.len()).position(|w| w == sep_crlf) {
                (p, 4)
            } else if let Some(p) = buf.windows(sep_lf.len()).position(|w| w == sep_lf) {
                (p, 2)
            } else {
                return None;
            };

        let head_bytes = &buf[..head_end];
        let body_bytes = &buf[head_end + sep_len..];

        let head = match std::str::from_utf8(head_bytes) {
            Ok(s) => s,
            Err(_) => return Some(crate::handlers::errors::generate_error_response(400)),
        };

        let mut lines = head
            .split(|c| c == '\n' || c == '\r')
            .filter(|l| !l.is_empty());

        let request_line = match lines.next() {
            Some(l) => l,
            None => return Some(crate::handlers::errors::generate_error_response(400)),
        };
        let mut rl = request_line.split_whitespace();
        let method = rl.next()?.to_string();
        let target = rl.next()?.to_string();
        let version = rl.next()?.to_string();

        if version != "HTTP/1.1" {
            return Some(crate::handlers::errors::generate_error_response(400));
        }

        let mut headers = std::collections::HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_string(), v.trim().to_string());
            }
        }

        let (path, query) = match target.split_once('?') {
            Some((p, q)) => (p.to_string(), q.to_string()),
            None => (target, String::new()),
        };

        let is_chunked = headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("Transfer-Encoding")
                && v.to_ascii_lowercase().contains("chunked")
        });

        if is_chunked {
            if !super::Connection::chunked_transfer_done(body_bytes) {
                return None;
            }
        } else if let Some(cl) = super::Connection::parse_length_header(head) {
            if body_bytes.len() < cl {
                return None;
            }
        }

        let body_vec = if is_chunked {
            body_bytes.to_vec()
        } else {
            let cl = super::Connection::parse_length_header(head).unwrap_or(body_bytes.len());
            body_bytes[..cl].to_vec()
        };

        let req = crate::http::Request {
            method,
            path,
            query,
            version,
            headers,
            body: body_vec,
        };

        let mut keep_alive = true;
        if let Some(conn) = req.get_header_value("Connection") {
            if conn.eq_ignore_ascii_case("close") {
                keep_alive = false;
            }
        }

        let sid = super::Connection::get_session_id(req.get_header_value("Cookie"));
        let mut resp = self.handle_request(&req);
        if sid.is_none() {
            let create_session_id = super::Connection::create_session_id();
            self.sessions
                .insert(create_session_id.clone(), std::time::Instant::now());
            resp.set_header("Set-Cookie", &format!("SID={}; Path=/; HttpOnly", create_session_id));
        }
        if !keep_alive {
            resp.set_header("Connection", "close");
        }
        Some(resp)
    }

    fn handle_request(&self, req: &Request) -> Response {
        if let Some((_, ext)) = req.path.rsplit_once('.') {
            let dotext = format!(".{}", ext);
            if let Some(dir) = self.cgi_ext.get(&dotext) {
                let file = req
                    .path
                    .trim_start_matches('/')
                    .rsplit_once('/')
                    .map(|(_, f)| f)
                    .unwrap_or_else(|| req.path.trim_start_matches('/'));
                let script_path = format!("{}/{}", dir, file);

                let mount = req.path.trim_end_matches('/').to_string();
                let mount = match mount.rsplit_once('/') {
                    Some((prefix, last)) => format!("{}/{}", prefix, last),
                    None => format!("/{}", file),
                };

                return run_cgi_with_epoll(
                    &script_path,
                    req,
                    &mount,
                    &req.path,
                    Duration::from_secs(5),
                );
            }
        }

        let routes = self.get_routes_for_host(req.get_header_value("Host"));

        if let Some(rt) = routes.find(&req.path) {
            if !rt
                .methods
                .iter()
                .any(|m| m.eq_ignore_ascii_case(&req.method))
            {
                let mut r = generate_error_response(405);
                r.set_header("Allow", &rt.methods.join(", "));
                return r;
            }
            match &rt.action {
                RouteHandler::Redirect(loc) => {
                    let mut r = Response::new(302, "Found", "");
                    r.set_header("Location", loc);
                    return r;
                }
                RouteHandler::ServeDirectory(base) => {
                    if req.path.starts_with("/upload") {
                        if req.method.eq_ignore_ascii_case("POST") {
                            return handle_upload(
                                &req.method,
                                &req.full_target(),
                                &req.headers,
                                &req.body,
                                self.max_upload,
                            );
                        } else if req.method.eq_ignore_ascii_case("DELETE") {
                            return super::Connection::remove_file_under(base, &req.path);
                        }
                    }
                    return static_file::serve_static_with_options(
                        base,
                        &req.path,
                        rt.autoindex,
                        rt.default_file.as_deref(),
                    );
                }
                RouteHandler::Cgi(dir) => {
                    let tail = req
                        .path
                        .trim_start_matches('/')
                        .split_once('/')
                        .map(|(_, t)| t)
                        .unwrap_or("");
                    let (script_name, _path_info) = split_path_head(tail);
                    let script_fs = format!("{}/{}", dir, script_name);

                    let script_mount = if rt.path.ends_with('/') {
                        format!("{}{}", rt.path, script_name)
                    } else {
                        format!("{}/{}", rt.path, script_name)
                    };

                    return run_cgi_with_epoll(
                        &script_fs,
                        req,
                        &script_mount,
                        &req.path,
                        Duration::from_secs(5),
                    );
                }
            }
        }

        serve_static_with_options("www", &req.path, false, None)
    }

    fn get_routes_for_host(&self, host_hdr: Option<&str>) -> &RoutingTable {
        if let Some(h) = host_hdr {
            let host = h.split(':').next().unwrap_or("").to_ascii_lowercase();
            if let Some(rc) = self.vhosts.get(&host) {
                return rc;
            }
        }
        &self.routes
    }
}
