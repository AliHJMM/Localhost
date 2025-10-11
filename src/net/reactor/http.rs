#![cfg(unix)]

use crate::net::reactor::constants::ParseResult;
use std::path::{Path, PathBuf};

pub fn find_headers_end(buf: &[u8]) -> Option<usize> {
    if buf.len() < 4 {
        return None;
    }
    for i in 0..=buf.len() - 4 {
        if &buf[i..i + 4] == b"\r\n\r\n" {
            return Some(i + 4);
        }
    }
    None
}

pub fn parse_request(
    header_block: &[u8],
) -> ParseResult<(String, String, String, Vec<(String, String)>)> {
    let s = std::str::from_utf8(header_block).map_err(|_| "non-UTF8 in headers")?;
    let mut lines = s.split("\r\n");
    let req_line = lines.next().ok_or("missing request line")?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next().ok_or("missing method")?;
    let target = parts.next().ok_or("missing target")?;
    let version = parts.next().ok_or("missing version")?;
    if parts.next().is_some() {
        return Err("extra tokens in request line");
    }
    if version != "HTTP/1.1" {
        return Err("unsupported HTTP version");
    }

    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let mut it = line.splitn(2, ':');
        let name = it.next().ok_or("bad header line (no name)")?;
        let val = it.next().ok_or("bad header line (no colon)")?;
        headers.push((
            name.trim().to_ascii_lowercase(),
            val.trim_start().to_string(),
        ));
    }
    if !headers.iter().any(|(k, _)| k == "host") {
        return Err("missing Host header");
    }
    Ok((method.into(), target.into(), version.into(), headers))
}

pub fn guess_mime(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).unwrap_or_default() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "application/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub fn safe_join(root: &str, target: &str) -> Option<(PathBuf, bool)> {
    // Split off query string; URLs must start with '/'
    let path_part = target.split('?').next().unwrap_or("/");
    if !path_part.starts_with('/') {
        return None;
    }

    // Normalize: collapse multiple '/', skip '.', forbid '..' and NUL
    let mut pb = PathBuf::from(root);
    let mut saw_any = false;
    for seg in path_part.split('/') {
        if seg.is_empty() || seg == "." {
            // collapse '//' and ignore '.'
            continue;
        }
        if seg == ".." {
            return None; // reject traversal
        }
        if seg.chars().any(|c| c == '\0') {
            return None; // reject NUL
        }
        pb.push(seg);
        saw_any = true;
    }

    // dirish = path ends with '/' or is just '/'
    let dirish = path_part.ends_with('/') || !saw_any;
    Some((pb, dirish))
}
