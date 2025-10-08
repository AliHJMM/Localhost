#![cfg(unix)]

use std::str;

#[derive(Debug, Clone)]
pub struct Part {
    pub headers: Vec<(String, String)>,
    pub name: Option<String>,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub data: Vec<u8>,
}

fn trim_quotes(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

fn parse_content_disposition(v: &str) -> (Option<String>, Option<String>) {
    // example: form-data; name="file"; filename="hello.txt"
    let mut name: Option<String> = None;
    let mut filename: Option<String> = None;

    for seg in v.split(';').map(|x| x.trim()) {
        if let Some(rest) = seg.strip_prefix("name=") {
            name = Some(trim_quotes(rest));
        } else if let Some(rest) = seg.strip_prefix("filename=") {
            filename = Some(trim_quotes(rest));
        }
    }
    (name, filename)
}

fn parse_headers(hdr_bytes: &[u8]) -> Result<Vec<(String, String)>, &'static str> {
    let s = str::from_utf8(hdr_bytes).map_err(|_| "part headers not utf-8")?;
    let mut out = Vec::new();
    for line in s.split("\r\n") {
        if line.is_empty() {
            continue;
        }
        let mut it = line.splitn(2, ':');
        let k = it
            .next()
            .ok_or("bad header line")?
            .trim()
            .to_ascii_lowercase();
        let v = it.next().ok_or("bad header line")?.trim_start().to_string();
        out.push((k, v));
    }
    Ok(out)
}

fn find_bytes(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from > haystack.len() {
        return None;
    }
    let max = haystack.len().saturating_sub(needle.len());
    let mut i = from;
    while i <= max {
        if &haystack[i..i + needle.len()] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Parse a multipart/form-data body given a boundary (without the leading `--`).
/// Returns all parts (order preserved).
pub fn parse_multipart(
    body: &[u8],
    boundary: &str,
    max_total: usize,
) -> Result<Vec<Part>, &'static str> {
    if boundary.is_empty() {
        return Err("empty boundary");
    }
    if body.len() > max_total {
        return Err("body too large");
    }

    // Delimiters per RFC 2046
    let dashdash = b"--";
    let crlf = b"\r\n";
    let delim = [dashdash, boundary.as_bytes()].concat(); // --boundary
    let delim_line = [delim.as_slice(), crlf].concat(); // --boundary\r\n
    let delim_mid = [crlf, delim.as_slice(), crlf].concat(); // \r\n--boundary\r\n
    let delim_end = [crlf, delim.as_slice(), dashdash, crlf].concat(); // \r\n--boundary--\r\n

    // Body must start with `--boundary\r\n`
    if !body.starts_with(&delim_line) {
        return Err("multipart: missing starting boundary");
    }

    let mut parts = Vec::<Part>::new();
    let mut cursor = delim_line.len();

    loop {
        // Find end of headers (CRLF CRLF) from cursor
        let hdr_end = match find_bytes(body, b"\r\n\r\n", cursor) {
            Some(i) => i,
            None => return Err("multipart: incomplete part headers"),
        };

        // Parse headers
        let headers = parse_headers(&body[cursor..hdr_end])?;
        let mut name: Option<String> = None;
        let mut filename: Option<String> = None;
        let mut content_type: Option<String> = None;

        for (k, v) in &headers {
            if k.eq("content-disposition") {
                let (n, f) = parse_content_disposition(v);
                name = n;
                filename = f;
            } else if k.eq("content-type") {
                content_type = Some(v.clone());
            }
        }

        // Move cursor to start of content
        let mut content_start = hdr_end + 4;

        // Next boundary can be either mid or end; search from content_start.
        // We search for "\r\n--boundary" first; the content is bytes up to that CRLF.
        let next = find_bytes(body, &delim_mid, content_start)
            .or_else(|| find_bytes(body, &delim_end, content_start));

        let (content_end, is_final) = if let Some(pos) = next {
            // content is everything up to pos
            let final_boundary = body[pos..].starts_with(&delim_end);
            (pos, final_boundary)
        } else {
            // Strict parsing: if not found, body is malformed
            return Err("multipart: closing boundary not found");
        };

        if content_end < content_start {
            return Err("multipart: invalid part boundaries");
        }

        let data = body[content_start..content_end].to_vec();
        parts.push(Part {
            headers,
            name,
            filename,
            content_type,
            data,
        });

        // Advance cursor past the boundary we found
        if is_final {
            break; // matched \r\n--boundary--\r\n
        } else {
            // matched \r\n--boundary\r\n ; advance to next part
            cursor = content_end + delim_mid.len();
            if cursor > body.len() {
                return Err("multipart: cursor overflow");
            }
        }
    }

    Ok(parts)
}

/// Extract boundary token from a full Content-Type header value.
/// e.g. "multipart/form-data; boundary=----WebKitFormBoundaryabc123"
pub fn extract_boundary(ct: &str) -> Option<String> {
    // quick check
    if !ct.to_ascii_lowercase().starts_with("multipart/form-data") {
        return None;
    }
    for seg in ct.split(';').map(|s| s.trim()) {
        if let Some(rest) = seg.strip_prefix("boundary=") {
            let b = trim_quotes(rest);
            if !b.is_empty() {
                return Some(b);
            }
        }
    }
    None
}
