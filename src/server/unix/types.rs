#![cfg(unix)]

use crate::config::routes::RoutingTable;
use std::collections::HashMap;
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

pub(super) struct HttpConn {
    pub(super) stream: TcpStream,
    pub(super) read_buf: Vec<u8>,
    pub(super) write_buf: Vec<u8>,
    pub(super) last_active: Instant,
    pub(super) keep_alive: bool,
    pub(super) ready_to_write: bool,
}

pub struct Server {
    pub(crate) listeners: Vec<TcpListener>,
    pub(crate) routes: RoutingTable,
    pub(crate) vhosts: HashMap<String, RoutingTable>,
    pub(crate) max_upload: usize,
    pub(crate) idle_timeout: Duration,
    pub(crate) sessions: HashMap<String, Instant>,
    pub(crate) cgi_ext: HashMap<String, String>,
}

impl Server {
    pub fn new(listen_csv: &str, routes: RoutingTable) -> Self {
        use std::collections::HashSet;
        use std::net::TcpListener;

        let mut listeners = Vec::new();
        let mut seen = HashSet::<String>::new();
        let mut errors: Vec<(String, std::io::Error)> = Vec::new();

        for part in listen_csv.split(',') {
            let addr = part.trim().to_string();
            if addr.is_empty() {
                continue;
            }

            if !seen.insert(addr.clone()) {
                eprintln!("[config] duplicate listen address ignored: {}", addr);
                continue;
            }

            match TcpListener::bind(&addr) {
                Ok(listener) => {
                    listener
                        .set_nonblocking(true)
                        .expect("set nonblocking(true)");
                    listeners.push(listener);
                    eprintln!("[listen] bound {}", addr);
                }
                Err(e) => {
                    eprintln!("[listen] FAILED to bind {}: {}", addr, e);
                    errors.push((addr, e));
                }
            }
        }

        if listeners.is_empty() {
            panic!(
                "no valid listeners after processing listen='{}'",
                listen_csv
            );
        }

        if !errors.is_empty() {
            eprintln!(
                "[listen] some addresses failed; server will run on the successful ones only"
            );
        }

        Server {
            listeners,
            routes,
            vhosts: HashMap::new(),
            max_upload: 10 * 1024 * 1024,
            idle_timeout: Duration::from_secs(10),
            sessions: HashMap::new(),
            cgi_ext: HashMap::new(),
        }
    }

    pub fn set_upload_limit(&mut self, n: usize) {
        self.max_upload = n;
    }
    pub fn configure_cgi_mappings(&mut self, m: HashMap<String, String>) {
        self.cgi_ext = m;
    }
    pub fn register_vhosts(&mut self, m: HashMap<String, RoutingTable>) {
        self.vhosts = m;
    }
}
