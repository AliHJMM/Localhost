// src/net/reactor/cgi.rs
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use crate::net::reactor::constants::{CGI_TIMEOUT_MS, MAX_CGI_OUTPUT};

#[derive(Debug)]
pub enum CgiError {
    ExecutionFailed(String),
    Timeout,
    OutputTooLarge,
}

/// Run a Python CGI script and return:
/// (HTTP status line, optional Content-Type header value, body bytes).
pub fn run_python_cgi(
    script_path: &str,
    method: &str,
    query: &str,
    body: Option<&[u8]>,
    ctype: Option<&str>,
) -> Result<(String, Option<String>, Vec<u8>), CgiError> {
    let mut cmd = Command::new("python3");
    cmd.arg(script_path)
        .env("REQUEST_METHOD", method)
        .env("QUERY_STRING", query)
        .env("PATH_INFO", script_path)
        .env("CONTENT_TYPE", ctype.unwrap_or(""))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(len) = body.map(|b| b.len()) {
        cmd.env("CONTENT_LENGTH", len.to_string());
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| CgiError::ExecutionFailed(e.to_string()))?;

    // Stream request body to child's stdin (if any)
    if let Some(b) = body {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(b);
        }
    }

    // Concurrently read stdout/stderr with timeout and size cap
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();

    let (tx, rx) = channel();
    thread::spawn(move || {
        let mut o: Vec<u8> = Vec::new();
        let mut e: Vec<u8> = Vec::new();

        // Bounded read for stdout to enforce MAX_CGI_OUTPUT
        let mut buf = [0u8; 16 * 1024];
        loop {
            match stdout.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    o.extend_from_slice(&buf[..n]);
                    if o.len() > MAX_CGI_OUTPUT {
                        // we stop accumulating; the caller will treat as too-large
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = stderr.read_to_end(&mut e);
        let _ = tx.send((o, e));
    });

    let (stdout_bytes, stderr_bytes) = match rx.recv_timeout(Duration::from_millis(CGI_TIMEOUT_MS))
    {
        Ok(pair) => pair,
        Err(RecvTimeoutError::Timeout) => {
            let _ = child.kill();
            return Err(CgiError::Timeout);
        }
        Err(e) => {
            let _ = child.kill();
            return Err(CgiError::ExecutionFailed(e.to_string()));
        }
    };

    if !stderr_bytes.is_empty() {
        eprintln!("CGI stderr: {}", String::from_utf8_lossy(&stderr_bytes));
    }
    if stdout_bytes.len() > MAX_CGI_OUTPUT {
        let _ = child.kill();
        return Err(CgiError::OutputTooLarge);
    }

    // Binary-safe parse: split on CRLFCRLF between headers and body
    let sep = b"\r\n\r\n";
    // Binary-safe parse: split on CRLFCRLF or (fallback) LFLF
    let (head_bytes, body_bytes) = {
        let crlf = b"\r\n\r\n";
        let lf = b"\n\n";
        if let Some(idx) = stdout_bytes.windows(crlf.len()).position(|w| w == crlf) {
            (
                &stdout_bytes[..idx],
                stdout_bytes[idx + crlf.len()..].to_vec(),
            )
        } else if let Some(idx) = stdout_bytes.windows(lf.len()).position(|w| w == lf) {
            (
                &stdout_bytes[..idx],
                stdout_bytes[idx + lf.len()..].to_vec(),
            )
        } else {
            // No header/body split: treat all as body
            (&[][..], stdout_bytes)
        }
    };

    // Parse minimal headers (Status, Content-Type) from header block
    let mut status = "200 OK".to_string();
    let mut content_type: Option<String> = None;
    for line in head_bytes.split(|&b| b == b'\n') {
        let line = match std::str::from_utf8(line) {
            Ok(s) => s.trim_end_matches('\r').trim(),
            Err(_) => continue, // ignore invalid utf8 in headers
        };
        if let Some(rest) = line.strip_prefix("Status:") {
            status = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("Content-Type:") {
            content_type = Some(rest.trim().to_string());
        }
    }

    Ok((status, content_type, body_bytes))
}
