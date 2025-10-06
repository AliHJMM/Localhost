#![cfg(unix)]

use serde::Deserialize;
use std::env;
use std::fs;
use std::io::{Error, ErrorKind, Result};

use once_cell::sync::OnceCell;

static CFG: OnceCell<EffectiveConfig> = OnceCell::new();

pub fn set_global(c: EffectiveConfig) {
    let _ = CFG.set(c);
}
pub fn get() -> &'static EffectiveConfig {
    CFG.get().expect("config not set")
}

#[derive(Debug, Clone)]
pub struct EffectiveConfig {
    pub host: String,
    pub ports: Vec<u16>,
    pub server_name: String,
    pub error_pages: String,
    pub client_max_body_size: usize,
}

#[derive(Debug, Deserialize)]
struct FileConfig {
    #[serde(default)]
    server: Option<Server>,
}

#[derive(Debug, Deserialize)]
struct Server {
    #[serde(default = "default_host")]
    host: String,
    #[serde(default)]
    ports: Option<Vec<u16>>,
    #[serde(default = "default_server_name")]
    server_name: String,
    #[serde(default = "default_error_pages")]
    error_pages: String,
    #[serde(default = "default_client_max_body_size")]
    client_max_body_size: usize,
}

fn default_host() -> String {
    "127.0.0.1".into()
}
fn default_server_name() -> String {
    "localhost".into()
}
fn default_error_pages() -> String {
    "www/errors".into()
}
fn default_client_max_body_size() -> usize {
    64 * 1024
}

fn parse_ports_from_env() -> Option<Vec<u16>> {
    if let Ok(raw) = env::var("PORTS") {
        let v = raw
            .split(',')
            .filter_map(|s| s.trim().parse::<u16>().ok())
            .collect::<Vec<_>>();
        if !v.is_empty() {
            return Some(v);
        }
    }
    None
}

fn read_toml_bytes() -> Option<Vec<u8>> {
    for path in ["localhost.toml", "config/localhost.toml"] {
        if let Ok(bytes) = fs::read(path) {
            return Some(bytes);
        }
    }
    None
}

/// Precedence:
/// 1) ENV `PORTS`
/// 2) TOML file
/// 3) Defaults
pub fn load() -> Result<EffectiveConfig> {
    // 1) ENV wins for ports (other fields = defaults)
    if let Some(ports) = parse_ports_from_env() {
        return Ok(EffectiveConfig {
            host: default_host(),
            ports,
            server_name: default_server_name(),
            error_pages: default_error_pages(),
            client_max_body_size: default_client_max_body_size(),
        });
    }

    // 2) TOML
    if let Some(bytes) = read_toml_bytes() {
        let text = String::from_utf8(bytes)
            .map_err(|_| Error::new(ErrorKind::InvalidData, "config file not valid UTF-8"))?;
        let fc: FileConfig = toml::from_str(&text).map_err(|e| {
            Error::new(
                ErrorKind::InvalidData,
                format!("invalid TOML in localhost.toml: {e}"),
            )
        })?;

        if let Some(srv) = fc.server {
            let ports = srv.ports.unwrap_or_else(|| vec![8080]);
            if ports.is_empty() {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "server.ports must not be empty",
                ));
            }
            return Ok(EffectiveConfig {
                host: if srv.host.trim().is_empty() {
                    default_host()
                } else {
                    srv.host
                },
                ports,
                server_name: srv.server_name,
                error_pages: srv.error_pages,
                client_max_body_size: srv.client_max_body_size,
            });
        }

        // TOML present but missing [server]
        return Ok(EffectiveConfig {
            host: default_host(),
            ports: vec![8080],
            server_name: default_server_name(),
            error_pages: default_error_pages(),
            client_max_body_size: default_client_max_body_size(),
        });
    }

    // 3) Defaults
    Ok(EffectiveConfig {
        host: default_host(),
        ports: vec![8080],
        server_name: default_server_name(),
        error_pages: default_error_pages(),
        client_max_body_size: default_client_max_body_size(),
    })
}
