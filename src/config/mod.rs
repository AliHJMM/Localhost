#![cfg(unix)]

use once_cell::sync::OnceCell;
use serde::Deserialize;
use std::collections::HashMap;
use std::io::{Error, ErrorKind, Result};
use std::{env, fs};

// ===================== Public Effective Config =====================

#[derive(Debug, Clone)]
pub struct Listener {
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone)]
pub struct EffectiveServer {
    pub server_name: String,
    pub error_pages: String,
    pub client_max_body_size: usize,
    pub routes: Vec<EffectiveRoute>,
}

// Replaces the old single-server EffectiveConfig
#[derive(Debug, Clone)]
pub struct EffectiveConfig {
    pub listeners: Vec<Listener>,
    // key = (host, port) → Vec<EffectiveServer> (order matters; first is default)
    pub vhosts: HashMap<(String, u16), Vec<EffectiveServer>>,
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
    server: Option<Server>, // single-server shorthand
    #[serde(default)]
    servers: Vec<Server>, // multi-server vhosts (new)
    #[serde(default)]
    routes: Vec<FileRoute>, // legacy top-level routes (for single-server)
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

// ===================== IO helpers =====================

pub fn listeners() -> &'static [Listener] {
    &get().listeners
}

/// Pick a server for the socket's (local_host, local_port) using the Host header.
/// If `server_name` doesn’t match, return the **first** server (default) for that listener.
pub fn select_server(
    local_host: &str,
    local_port: u16,
    host_hdr: &str,
) -> &'static EffectiveServer {
    let key = (local_host.to_string(), local_port);
    let expected = host_hdr
        .split(':')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let cfg = get();

    if let Some(list) = cfg.vhosts.get(&key) {
        if !expected.is_empty() {
            if let Some(i) = list
                .iter()
                .position(|s| s.server_name.eq_ignore_ascii_case(&expected))
            {
                return &list[i];
            }
        }
        return list.first().expect("server list not empty");
    }

    // If host key misses (e.g. bound on 0.0.0.0), try any with same port
    if let Some((_, list)) = cfg.vhosts.iter().find(|((_, p), _)| *p == local_port) {
        return list.first().unwrap();
    }

    // ultimate fallback
    let (_, list) = cfg.vhosts.iter().next().expect("no servers configured");
    list.first().unwrap()
}

/// Error pages path of the **default** server for the listener
pub fn error_pages_for(local_host: &str, local_port: u16) -> &'static str {
    let cfg = get();
    let key = (local_host.to_string(), local_port);
    if let Some(list) = cfg.vhosts.get(&key) {
        &list.first().unwrap().error_pages
    } else if let Some((_, list)) = cfg.vhosts.iter().find(|((_, p), _)| *p == local_port) {
        &list.first().unwrap().error_pages
    } else {
        let (_, list) = cfg.vhosts.iter().next().unwrap();
        &list.first().unwrap().error_pages
    }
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

// ===================== Loader =====================

/// Precedence:
/// 1) ENV `PORTS`
/// 2) TOML file
/// 3) Defaults
pub fn load() -> Result<EffectiveConfig> {
    // 1) ENV PORTS → single listener, single default server
    if let Some(ports) = parse_ports_from_env() {
        let listeners: Vec<Listener> = ports
            .iter()
            .copied()
            .map(|p| Listener {
                host: default_host(),
                port: p,
            })
            .collect();

        let server = EffectiveServer {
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
        };

        let mut vhosts: HashMap<(String, u16), Vec<EffectiveServer>> = HashMap::new();
        for l in &listeners {
            vhosts
                .entry((l.host.clone(), l.port))
                .or_default()
                .push(server.clone());
        }
        return Ok(EffectiveConfig { listeners, vhosts });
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

        let mut listeners: Vec<Listener> = Vec::new();
        let mut vhosts: HashMap<(String, u16), Vec<EffectiveServer>> = HashMap::new();

        // A) multi-vhost form: [[servers]]
        if !fc.servers.is_empty() {
            for srv in fc.servers {
                let host = if srv.host.trim().is_empty() {
                    default_host()
                } else {
                    srv.host
                };
                let ports = srv.ports.unwrap_or_else(|| vec![8080]);

                // Per-server routes: for now reuse top-level [[routes]] (your spec doesn’t require per-server routes yet)
                let routes: Vec<EffectiveRoute> = if fc.routes.is_empty() {
                    vec![EffectiveRoute {
                        path_prefix: "/".into(),
                        root: default_root(),
                        index: default_index(),
                        methods: default_methods(),
                        redirect: None,
                        cgi_ext: None,
                        dir_listing: false,
                    }]
                } else {
                    fc.routes
                        .iter()
                        .map(|r| EffectiveRoute {
                            path_prefix: if r.path_prefix.is_empty() {
                                "/".into()
                            } else {
                                r.path_prefix.clone()
                            },
                            root: r.root.clone(),
                            index: r.index.clone(),
                            methods: r.methods.iter().map(|m| m.to_uppercase()).collect(),
                            redirect: r.redirect.as_ref().map(|x| Redirect {
                                to: x.to.clone(),
                                code: x.code,
                            }),
                            cgi_ext: r.cgi_ext.clone(),
                            dir_listing: r.dir_listing,
                        })
                        .collect()
                };

                let es = EffectiveServer {
                    server_name: srv.server_name,
                    error_pages: srv.error_pages,
                    client_max_body_size: srv.client_max_body_size,
                    routes,
                };

                for p in ports {
                    if !listeners.iter().any(|l| l.host == host && l.port == p) {
                        listeners.push(Listener {
                            host: host.clone(),
                            port: p,
                        });
                    }
                    vhosts
                        .entry((host.clone(), p))
                        .or_default()
                        .push(es.clone()); // order preserves default
                }
            }
            return Ok(EffectiveConfig { listeners, vhosts });
        }

        // B) single-server shorthand: [server] + top-level [[routes]]
        let srv = fc.server.unwrap_or(Server {
            host: default_host(),
            ports: Some(vec![8080]),
            server_name: default_server_name(),
            error_pages: default_error_pages(),
            client_max_body_size: default_client_max_body_size(),
        });
        let host = if srv.host.trim().is_empty() {
            default_host()
        } else {
            srv.host
        };
        let ports = srv.ports.unwrap_or_else(|| vec![8080]);

        let routes: Vec<EffectiveRoute> = if fc.routes.is_empty() {
            vec![EffectiveRoute {
                path_prefix: "/".into(),
                root: default_root(),
                index: default_index(),
                methods: default_methods(),
                redirect: None,
                cgi_ext: None,
                dir_listing: false,
            }]
        } else {
            fc.routes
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
                .collect()
        };

        let es = EffectiveServer {
            server_name: srv.server_name,
            error_pages: srv.error_pages,
            client_max_body_size: srv.client_max_body_size,
            routes,
        };

        let mut listeners_vec = Vec::new();
        let mut vhosts_map: std::collections::HashMap<
            (String, u16),
            Vec<crate::config::EffectiveServer>,
        > = std::collections::HashMap::new();

        for p in ports {
            if !listeners_vec
                .iter()
                .any(|l: &Listener| l.host == host && l.port == p)
            {
                listeners_vec.push(Listener {
                    host: host.clone(),
                    port: p,
                });
            }
            vhosts_map
                .entry((host.clone(), p))
                .or_default()
                .push(es.clone());
        }
        return Ok(EffectiveConfig {
            listeners: listeners_vec,
            vhosts: vhosts_map,
        });
    }

    // 3) Defaults
    let listeners = vec![Listener {
        host: default_host(),
        port: 8080,
    }];
    let mut vhosts = HashMap::new();
    vhosts.insert(
        (listeners[0].host.clone(), listeners[0].port),
        vec![EffectiveServer {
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
        }],
    );
    Ok(EffectiveConfig { listeners, vhosts })
}
