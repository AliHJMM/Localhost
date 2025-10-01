#![cfg(unix)]

use crate::net::reactor::constants::{ParseResult, WWW_ROOT};
use std::fs;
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

pub fn map_target_to_path(target: &str) -> Option<PathBuf> {
    let path_part = target.split('?').next().unwrap_or("/");
    if !path_part.starts_with('/') {
        return None;
    }
    let rel = &path_part[1..];

    let mut pb = PathBuf::from(WWW_ROOT);
    for seg in Path::new(rel) {
        let s = seg.to_string_lossy();
        if s == ".." {
            return None;
        }
        if !s.is_empty() {
            pb.push(&*s);
        }
    }

    let is_dirish = path_part.ends_with('/') || rel.is_empty();
    if is_dirish {
        pb.push("index.html");
    } else if let Ok(meta) = fs::metadata(&pb) {
        if meta.is_dir() {
            pb.push("index.html");
        }
    }
    Some(pb)
}
