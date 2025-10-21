use chrono::Utc;
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct Response {
    pub status_code: u16,
    pub status_text: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
    pub chunked: bool,
}

impl Response {
    pub fn new(status_code: u16, status_text: &str, body_text: &str) -> Self {
        Response {
            status_code,
            status_text: status_text.to_string(),
            headers: HashMap::new(),
            body: body_text.as_bytes().to_vec(),
            chunked: false,
        }
    }

    pub fn set_header(&mut self, k: &str, v: &str) {
        self.headers.insert(k.to_string(), v.to_string());
    }

   

    pub fn set_body_vec(&mut self, b: Vec<u8>) {
        self.body = b;
    }

   
    pub fn to_http_bytes(&self) -> Vec<u8> {
        let mut res = Vec::with_capacity(128 + self.body.len());

        res.extend_from_slice(
            format!("HTTP/1.1 {} {}\r\n", self.status_code, self.status_text).as_bytes(),
        );

        if !self.headers.contains_key("Date") {
            let date = Utc::now().to_rfc2822();
            res.extend_from_slice(b"Date: ");
            res.extend_from_slice(date.as_bytes());
            res.extend_from_slice(b"\r\n");
        }

        if !self.headers.contains_key("Content-Type") {
            res.extend_from_slice(b"Content-Type: text/html; charset=utf-8\r\n");
        }

        for (k, v) in &self.headers {
            res.extend_from_slice(k.as_bytes());
            res.extend_from_slice(b": ");
            res.extend_from_slice(v.as_bytes());
            res.extend_from_slice(b"\r\n");
        }

        if !self.chunked {
            res.extend_from_slice(format!("Content-Length: {}\r\n", self.body.len()).as_bytes());
        }

        res.extend_from_slice(b"Connection: keep-alive\r\n");
        res.extend_from_slice(b"\r\n");

        if self.chunked {
            let mut i = 0;
            while i < self.body.len() {
                let end = (i + 8192).min(self.body.len());
                let chunk = &self.body[i..end];
                res.extend_from_slice(format!("{:X}\r\n", chunk.len()).as_bytes());
                res.extend_from_slice(chunk);
                res.extend_from_slice(b"\r\n");
                i = end;
            }
            res.extend_from_slice(b"0\r\n\r\n");
        } else {
            res.extend_from_slice(&self.body);
        }

        res
    }
}
