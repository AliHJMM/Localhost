use crate::http::Response;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

static ERROR_DIR: OnceLock<String> = OnceLock::new();

pub fn define_error_directory(dir: &str) {
    let _ = ERROR_DIR.set(dir.to_string());
}

fn get_error_directory() -> &'static str {
    ERROR_DIR.get().map(|s| s.as_str()).unwrap_or("errors")
}

pub fn generate_error_response(code: u16) -> Response {
    let default_message = match code {
        400 => "400 Bad Request",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        413 => "413 Payload Too Large",
        500 => "500 Internal Server Error",
        _ => "Unknown Error",
    };

    let path = format!("{}/{}.html", get_error_directory(), code);
    if Path::new(&path).exists() {
        if let Ok(contents) = fs::read_to_string(&path) {
            let mut r = Response::new(code, default_message, &contents);
            r.set_header("Content-Type", "text/html; charset=utf-8");
            return r;
        }
    }

    let mut r = Response::new(code, default_message, default_message);
    r.set_header("Content-Type", "text/html; charset=utf-8");
    r
}
