#![cfg(unix)]

pub fn parse_cookie(header_val: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for pair in header_val.split(';') {
        let mut it = pair.trim().splitn(2, '=');
        let k = it.next().unwrap_or("").trim();
        let v = it.next().unwrap_or("").trim();
        if !k.is_empty() {
            out.push((k.to_string(), v.to_string()));
        }
    }
    out
}

/// Build a Set-Cookie header value for sid
pub fn set_cookie_sid(sid: &str) -> String {
    // HttpOnly; Path=/ ; (no Secure because local HTTP)
    // Minimal sane attributes for demo. You can add SameSite=Lax if you want:
    // "; SameSite=Lax"
    format!("sid={}; HttpOnly; Path=/; SameSite=Lax", sid)
}
