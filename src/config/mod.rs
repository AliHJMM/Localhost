#![cfg(unix)]

use serde::Deserialize;
use std::env;
use std::fs;
use std::io::{Error, ErrorKind, Result};

/// The minimal effective config we use *now* (more fields can be added later).
#[derive(Debug, Clone)]
pub struct EffectiveConfig {
    pub host: String,
    pub ports: Vec<u16>,
}

/// Full TOML model (forward-compatible).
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
}

fn default_host() -> String {
    "127.0.0.1".to_string()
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
    // Look for ./localhost.toml or ./config/localhost.toml
    for path in ["localhost.toml", "config/localhost.toml"] {
        if let Ok(bytes) = fs::read(path) {
            return Some(bytes);
        }
    }
    None
}

/// Load configuration with precedence:
/// 1) ENV `PORTS`
/// 2) TOML file `localhost.toml` (or `config/localhost.toml`)
/// 3) Default host=127.0.0.1, ports=[8080]
pub fn load() -> Result<EffectiveConfig> {
    // 1) Explicit env wins for ports
    if let Some(ports) = parse_ports_from_env() {
        return Ok(EffectiveConfig {
            host: default_host(),
            ports,
        });
    }

    // 2) Try TOML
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
            });
        }
        // TOML present but missing [server] → use defaults
        return Ok(EffectiveConfig {
            host: default_host(),
            ports: vec![8080],
        });
    }

    // 3) Defaults
    Ok(EffectiveConfig {
        host: default_host(),
        ports: vec![8080],
    })
}
