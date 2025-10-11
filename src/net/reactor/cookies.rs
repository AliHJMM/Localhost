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

pub fn set_cookie_sid(sid: &str) -> String {
    format!("sid={}; HttpOnly; Path=/; SameSite=Lax", sid)
}
