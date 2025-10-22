use crate::http::Response;
use memchr::memmem;

pub fn handle_upload(
    method: &str,
    url_path_with_query: &str,
    headers: &std::collections::HashMap<String, String>,
    body: &[u8],
    max_size: usize,
) -> Response {
    if !method.eq_ignore_ascii_case("POST") {
        return Response::new(405, "Method Not Allowed", "Use POST to upload");
    }
    if body.len() > max_size {
        return Response::new(413, "Payload Too Large", "Uploaded file exceeds size limit");
    }

    let ct = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("Content-Type"))
        .map(|(_, v)| v.as_str())
        .unwrap_or("");

    if ct.to_ascii_lowercase().starts_with("multipart/form-data") {
        return handle_multipart_upload(ct, url_path_with_query, body, max_size);
    }

    let filename = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("X-Filename"))
        .map(|(_, v)| v.as_str().to_string())
        .or_else(|| extract_filename_from_query(url_path_with_query))
        .unwrap_or_else(|| format!("upload-{}.bin", now_epoch_ms()));

    let dir = resolve_upload_dir(url_path_with_query);
    persist_file_bytes(&dir, &filename, body)
}
fn resolve_upload_dir(url_path_with_query: &str) -> String {
    let path = url_path_with_query.split('?').next().unwrap_or("");
    let mut rest = path.trim_start_matches('/');
    if rest.starts_with("upload") {
        rest = &rest["upload".len()..];
    }
    rest = rest.trim_start_matches('/');

    let subpath = rest
        .split('/')
        .filter(|seg| !seg.is_empty())
        .map(|seg| sanitize_filename(seg))
        .collect::<Vec<_>>()
        .join("/");

    if subpath.is_empty() {
        "uploads".to_string()
    } else {
        format!("uploads/{}", subpath)
    }
}

fn persist_file_bytes(dir: &str, filename: &str, body: &[u8]) -> Response {
    use std::fs::{self, File};
    use std::io::Write;

    if let Err(_) = fs::create_dir_all(dir) {
        return Response::new(
            500,
            "Internal Server Error",
            "Failed to create upload directory",
        );
    }

    let safe_name = sanitize_filename(filename);
    let path = format!("{}/{}", dir, safe_name);
    match File::create(&path) {
        Ok(mut file) => {
            if let Err(_) = file.write_all(body) {
                return Response::new(500, "Internal Server Error", "Failed to save file");
            }
        }
        Err(_) => return Response::new(500, "Internal Server Error", "Failed to create file"),
    }

    Response::new(
        200,
        "OK",
        &format!("File '{}' uploaded successfully", safe_name),
    )
}

fn handle_multipart_upload(
    ct: &str,
    url_path_with_query: &str,
    body: &[u8],
    max_size: usize,
) -> Response {
    let boundary = match ct.split(';').find_map(|p| {
        let p = p.trim();
        if p.to_ascii_lowercase().starts_with("boundary=") {
            Some(
                p.trim_start_matches("boundary=")
                    .trim_matches('"')
                    .to_string(),
            )
        } else {
            None
        }
    }) {
        Some(b) => b,
        None => return Response::new(400, "Bad Request", "multipart boundary missing"),
    };

    let dash = b"--";
    let crlf = b"\r\n";
    let delim = [dash, boundary.as_bytes()].concat();
    let end_delim = [dash, boundary.as_bytes(), dash].concat();

    let pos = match memmem::find(body, &delim) {
        Some(i) => i,
        None => return Response::new(400, "Bad Request", "invalid multipart framing"),
    };

    let mut cursor = match find_crlf_end(body, pos + delim.len()) {
        Some(eol) => eol,
        None => return Response::new(400, "Bad Request", "invalid multipart framing"),
    };

    while cursor < body.len() {
        if memmem::find(&body[cursor..], &end_delim)
            .map(|i| i == 0)
            .unwrap_or(false)
        {
            break;
        }

        if memmem::find(&body[cursor..], &delim)
            .map(|i| i == 0)
            .unwrap_or(false)
        {
            cursor = match find_crlf_end(body, cursor + delim.len()) {
                Some(eol) => eol,
                None => break,
            };
        }

        let (mut hdr_start, mut scan) = (cursor, cursor);
        let mut filename: Option<String> = None;
        loop {
            if starts_with_slice_at(body, scan, crlf) && starts_with_slice_at(body, scan + 2, crlf)
            {
                scan += 4;
                break;
            }
            if starts_with_slice_at(body, scan, crlf) {
                if let Some(line) = std::str::from_utf8(&body[hdr_start..scan]).ok() {
                    if let Some((k, _v)) = line.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("Content-Disposition") {
                            if let Some((_, params)) = line.split_once(':') {
                                for p in params.split(';') {
                                    let p = p.trim();
                                    if let Some(val) = p.strip_prefix("filename=") {
                                        filename = Some(val.trim_matches('"').to_string());
                                    }
                                }
                            }
                        }
                    }
                }
                scan += 2;
                hdr_start = scan;
                cursor = scan;
                continue;
            }
            match memmem::find(&body[scan..], crlf) {
                Some(off) => scan += off,
                None => return Response::new(400, "Bad Request", "malformed headers"),
            }
        }
        let data_start = scan;

        let next_delim = memmem::find(&body[data_start..], &delim)
            .or_else(|| memmem::find(&body[data_start..], &end_delim));
        let data_end = match next_delim {
            Some(off) => data_start + off - 2,
            None => body.len(),
        };

        if let Some(name) = filename {
            let file_bytes = if data_end >= data_start && data_end <= body.len() {
                &body[data_start..data_end]
            } else {
                return Response::new(400, "Bad Request", "malformed part body");
            };

            if file_bytes.len() > max_size {
                return Response::new(413, "Payload Too Large", "Uploaded file exceeds size limit");
            }

            let dir = resolve_upload_dir(url_path_with_query);
            return persist_file_bytes(&dir, &name, file_bytes);
        }

        cursor = match next_delim {
            Some(off) => {
                let abs = data_start + off;
                match find_crlf_end(body, abs + delim.len()) {
                    Some(eol) => eol,
                    None => body.len(),
                }
            }
            None => body.len(),
        };
    }

    Response::new(400, "Bad Request", "no file part found")
}

fn starts_with_slice_at(h: &[u8], idx: usize, needle: &[u8]) -> bool {
    h.len() >= idx + needle.len() && &h[idx..idx + needle.len()] == needle
}

fn find_crlf_end(h: &[u8], start: usize) -> Option<usize> {
    let crlf = b"\r\n";
    memmem::find(&h[start..], crlf).map(|off| start + off + crlf.len())
}

fn sanitize_filename(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
        .collect()
}

fn extract_filename_from_query(path: &str) -> Option<String> {
    let (_p, q) = path.split_once('?')?;
    for kv in q.split('&') {
        if let Some((k, v)) = kv.split_once('=') {
            if k == "filename" {
                return Some(percent_decode_plus(v));
            }
        }
    }
    None
}

fn percent_decode_plus(s: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    let b = s.as_bytes();
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                if let Ok(val) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    out.push(val as char);
                    i += 3;
                    continue;
                }
                out.push('%');
                i += 1;
            }
            b'+' => {
                out.push(' ');
                i += 1;
            }
            c => {
                out.push(c as char);
                i += 1;
            }
        }
    }
    out
}

fn now_epoch_ms() -> u128 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
}
