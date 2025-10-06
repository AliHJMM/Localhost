#![cfg(unix)]

use once_cell::sync::OnceCell;
use serde::Deserialize;
use std::io::{Error, ErrorKind, Result};
use std::{env, fs};

// ===================== Public Effective Config =====================

#[derive(Debug, Clone)]
pub struct EffectiveConfig {
    pub host: String,
    pub ports: Vec<u16>,
    pub server_name: String,
    pub error_pages: String,
    pub client_max_body_size: usize,
    pub routes: Vec<EffectiveRoute>,
}

#[derive(Debug, Clone)]
pub struct EffectiveRoute {
    pub path_prefix: String,
    pub root: String,
    pub index: String,
    pub methods: Vec<String>,
    pub redirect: Option<Redirect>,
    pub cgi_ext: Option<String>,
    pub dir_listing: bool,
}

#[derive(Debug, Clone)]
pub struct Redirect {
    pub to: String,
    pub code: u16,
}

// ===================== TOML Models =====================

#[derive(Debug, Deserialize)]
struct FileConfig {
    #[serde(default)]
    server: Option<Server>,
    #[serde(default)]
    routes: Vec<FileRoute>,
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

#[derive(Debug, Deserialize)]
struct FileRoute {
    pub path_prefix: String,
    #[serde(default = "default_root")]
    pub root: String,
    #[serde(default = "default_index")]
    pub index: String,
    #[serde(default = "default_methods")]
    pub methods: Vec<String>,
    #[serde(default)]
    pub redirect: Option<FileRedirect>,
    #[serde(default)]
    pub cgi_ext: Option<String>,
    #[serde(default)]
    pub dir_listing: bool,
}

#[derive(Debug, Deserialize)]
struct FileRedirect {
    pub to: String,
    #[serde(default = "default_redirect_code")]
    pub code: u16,
}

// ===================== Defaults =====================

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
fn default_root() -> String {
    "www".into()
}
fn default_index() -> String {
    "index.html".into()
}
fn default_methods() -> Vec<String> {
    vec!["GET".into(), "HEAD".into()]
}
fn default_redirect_code() -> u16 {
    302
}

// ===================== Global store =====================

static CFG: OnceCell<EffectiveConfig> = OnceCell::new();

pub fn set_global(c: EffectiveConfig) {
    let _ = CFG.set(c);
}
pub fn get() -> &'static EffectiveConfig {
    CFG.get().expect("config not set")
}

pub fn host_matches_server_name(host_hdr: &str) -> bool {
    let host_only = host_hdr
        .split(':')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let expected = get().server_name.to_ascii_lowercase();
    // empty Host already rejected earlier by parse_request(); if it slips through, treat as mismatch
    !host_only.is_empty() && host_only == expected
}

// ===================== IO helpers =====================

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

// ===================== Loader =====================

/// Precedence:
/// 1) ENV `PORTS`
/// 2) TOML file
/// 3) Defaults
pub fn load() -> Result<EffectiveConfig> {
    // 1) ENV wins for ports (other fields = defaults, single catch-all route)
    if let Some(ports) = parse_ports_from_env() {
        return Ok(EffectiveConfig {
            host: default_host(),
            ports,
            server_name: default_server_name(),
            error_pages: default_error_pages(),
            client_max_body_size: default_client_max_body_size(),
            routes: vec![EffectiveRoute {
                path_prefix: "/".into(),
                root: default_root(),
                index: default_index(),
                methods: default_methods(),
                redirect: None,
                cgi_ext: None,
                dir_listing: false,
            }],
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

        // server block
        let (host, ports, server_name, error_pages, client_max_body_size) =
            if let Some(srv) = fc.server {
                let ports = srv.ports.unwrap_or_else(|| vec![8080]);
                if ports.is_empty() {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        "server.ports must not be empty",
                    ));
                }
                (
                    if srv.host.trim().is_empty() {
                        default_host()
                    } else {
                        srv.host
                    },
                    ports,
                    srv.server_name,
                    srv.error_pages,
                    srv.client_max_body_size,
                )
            } else {
                (
                    default_host(),
                    vec![8080],
                    default_server_name(),
                    default_error_pages(),
                    default_client_max_body_size(),
                )
            };

        // routes (convert + ensure at least one)
        let mut routes: Vec<EffectiveRoute> = fc
            .routes
            .into_iter()
            .map(|r| EffectiveRoute {
                path_prefix: if r.path_prefix.is_empty() {
                    "/".into()
                } else {
                    r.path_prefix
                },
                root: r.root,
                index: r.index,
                methods: r.methods.into_iter().map(|m| m.to_uppercase()).collect(),
                redirect: r.redirect.map(|x| Redirect {
                    to: x.to,
                    code: x.code,
                }),
                cgi_ext: r.cgi_ext,
                dir_listing: r.dir_listing,
            })
            .collect();

        if routes.is_empty() {
            routes.push(EffectiveRoute {
                path_prefix: "/".into(),
                root: default_root(),
                index: default_index(),
                methods: default_methods(),
                redirect: None,
                cgi_ext: None,
                dir_listing: false,
            });
        }

        return Ok(EffectiveConfig {
            host,
            ports,
            server_name,
            error_pages,
            client_max_body_size,
            routes,
        });
    }

    // 3) Defaults
    Ok(EffectiveConfig {
        host: default_host(),
        ports: vec![8080],
        server_name: default_server_name(),
        error_pages: default_error_pages(),
        client_max_body_size: default_client_max_body_size(),
        routes: vec![EffectiveRoute {
            path_prefix: "/".into(),
            root: default_root(),
            index: default_index(),
            methods: default_methods(),
            redirect: None,
            cgi_ext: None,
            dir_listing: false,
        }],
    })
}
