use crate::http::Response;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

static ERROR_DIR: OnceLock<String> = OnceLock::new();

pub fn define_error_directory(dir: &str) {
    let _ = ERROR_DIR.set(dir.to_string());
}

fn get_error_directory() -> &'static str {
    if let Some(s) = ERROR_DIR.get() {
        s.as_str()
    } else {
        "errors"
    }
}

pub fn generate_error_response(code: u16) -> Response {
    let status_text = if code == 400 {
        "400 Bad Request"
    } else if code == 403 {
        "403 Forbidden"
    } else if code == 404 {
        "404 Not Found"
    } else if code == 405 {
        "405 Method Not Allowed"
    } else if code == 413 {
        "413 Payload Too Large"
    } else if code == 500 {
        "500 Internal Server Error"
    } else {
        "Unknown Error"
    };

    let page_path = format!("{}/{}.html", get_error_directory(), code);

    if let Ok(contents) = fs::read_to_string(&page_path) {
        let mut resp = Response::new(code, status_text, &contents);
        resp.set_header("Content-Type", "text/html; charset=utf-8");
        return resp;
    }

    let mut resp = Response::new(code, status_text, status_text);
    resp.set_header("Content-Type", "text/html; charset=utf-8");
    resp
}
