use crate::handlers::errors::generate_error_response;
use crate::http::Response;
use mime_guess::from_path;
use std::fs;
use std::path::{Component, PathBuf};

pub fn serve_static_with_options(
    base_path: &str,
    uri_path: &str,
    autoindex: bool,
    default_file: Option<&str>,
) -> Response {
    let mut relative = uri_path.trim_start_matches('/');
    if relative.is_empty() {
        relative = default_file.unwrap_or("index.html");
    }

    let mut path = PathBuf::from(base_path);
    for comp in PathBuf::from(relative).components() {
        match comp {
            Component::Normal(seg) => path.push(seg),
            Component::CurDir => {}
            _ => return handle_forbidden(),
        }
    }

    if path.is_dir() {
        if !uri_path.ends_with('/') {
            let mut r = Response::new(301, "Moved Permanently", "");
            let mut loc = uri_path.to_string();
            loc.push('/');
            r.set_header("Location", &loc);
            return r;
        }

        let df = default_file.unwrap_or("index.html");
        let here = path.join(df);
        if here.exists() {
            return serve_file_bytes(&here);
        }

        if default_file.is_some() {
            let base = PathBuf::from(base_path);
            let mut probe = path.clone();
            loop {
                let cand = probe.join(df);
                if cand.exists() {
                    return serve_file_bytes(&cand);
                }
                if !probe.pop() {
                    break;
                }
                if !probe.starts_with(&base) {
                    break;
                }
            }
        }

        return if autoindex {
            generate_directory_listing(&path)
        } else {
            handle_forbidden()
        };
    }

    if path.exists() {
        serve_file_bytes(&path)
    } else {
        handle_not_found()
    }
}

fn serve_file_bytes(p: &PathBuf) -> Response {
    match fs::read(p) {
        Ok(bytes) => {
            let mime = from_path(p)
                .first_raw()
                .unwrap_or("application/octet-stream");
            let mut r = Response::new(200, "OK", "");
            r.set_header("Content-Type", mime);
            r.set_body_vec(bytes);
            r
        }
        Err(_) => handle_not_found(),
    }
}

fn generate_directory_listing(p: &PathBuf) -> Response {
    match fs::read_dir(p) {
        Ok(rd) => {
            let mut body = String::from("<!doctype html><h1>Index of directory</h1><ul>");
            for entry in rd.flatten() {
                if let Ok(name) = entry.file_name().into_string() {
                    body.push_str(&format!("<li><a href=\"./{name}\">{name}</a></li>"));
                }
            }
            body.push_str("</ul>");
            let mut r = Response::new(200, "OK", &body);
            r.set_header("Content-Type", "text/html; charset=utf-8");
            r
        }
        Err(_) => handle_forbidden(),
    }
}

fn handle_not_found() -> Response {
    generate_error_response(404)
}
fn handle_forbidden() -> Response {
    generate_error_response(403)
}
