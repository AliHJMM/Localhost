#![cfg(unix)]

use crate::net::conn::{Conn, ConnState};
use crate::net::epoll::{zeroed_events, Epoll, ERR, HUP, IN, OUT, RDHUP};
use crate::net::listener::bind_nonblocking;

use super::{
    accept_all, drop_conn, read_all, sweep_timeouts, write_all, ReadOutcome, WriteOutcome,
};
use crate::net::reactor::constants::{MAX_OUTBUF, OUTBUF_RESUME};

use std::collections::{HashMap, HashSet};
use std::env;
use std::io::Result;
use std::net::TcpListener;
use std::os::fd::{AsRawFd, RawFd};
use std::time::Instant;

/// Parse ports from env var `PORTS` ("8080,8081") or default to vec![8080].
fn parse_ports_from_env() -> Vec<u16> {
    let raw = env::var("PORTS").unwrap_or_else(|_| "8080".to_string());
    raw.split(',')
        .filter_map(|s| s.trim().parse::<u16>().ok())
        .collect::<Vec<_>>()
}

/// Pause reads for a given fd (stay subscribed to OUT to flush & RDHUP to catch peer close).
fn pause_reads(ep: &Epoll, fd: RawFd) {
    let _ = ep.modify(fd, OUT | RDHUP);
}

/// Resume reads for a given fd. If still writing, keep OUT; otherwise only IN.
fn resume_reads(ep: &Epoll, fd: RawFd, also_out: bool) {
    let mask = if also_out {
        IN | OUT | RDHUP
    } else {
        IN | RDHUP
    };
    let _ = ep.modify(fd, mask);
}

pub fn run() -> Result<()> {
    // 0) config: which ports?
    let ports = parse_ports_from_env();
    if ports.is_empty() {
        eprintln!("No valid ports in PORTS env; nothing to listen on.");
        return Ok(());
    }

    // 1) listeners (multi)
    let mut listeners: Vec<TcpListener> = Vec::with_capacity(ports.len());
    for port in ports {
        let l = bind_nonblocking(("127.0.0.1", port))?;
        println!("listening on {}:{}", "127.0.0.1", port);
        listeners.push(l);
    }

    // 2) epoll
    let ep = Epoll::new()?;
    // track which fds are listener fds
    let mut listener_fds: HashSet<RawFd> = HashSet::new();
    for l in &listeners {
        let fd = l.as_raw_fd();
        ep.add(fd, IN)?;
        listener_fds.insert(fd);
    }

    // 3) fd -> Conn
    let mut conns: HashMap<RawFd, Conn> = HashMap::new();

    // 4) event buffer
    const MAX_EVENTS: usize = 256;
    let mut events = zeroed_events(MAX_EVENTS);
    let _last_dump = Instant::now();

    // 5) loop
    loop {
        let n = ep.wait(&mut events, 250)?;
        for i in 0..n {
            let ev = events[i];
            let fd = ev.u64 as RawFd;
            let evbits = ev.events;

            // If this is a listener fd, accept as many as queued
            if listener_fds.contains(&fd) {
                // find which TcpListener this fd belongs to
                // (small vec, linear scan is fine; could map fd->index if desired)
                if let Some(listener) = listeners.iter().find(|l| l.as_raw_fd() == fd) {
                    accept_all(listener, &ep, &mut conns)?;
                }
                continue;
            }

            // drop if any error
            if (evbits & (ERR | HUP | RDHUP)) != 0 {
                println!("fd={} peer hangup/error (events=0x{:x})", fd, evbits);
                drop_conn(&ep, &mut conns, fd);
                continue;
            }

            // readable?
            if (evbits & IN) != 0 {
                // If we're already writing a response (e.g., error), ignore further reads
                let is_writing = conns
                    .get(&fd)
                    .map(|c| matches!(c.state, ConnState::Writing))
                    .unwrap_or(false);

                if !is_writing {
                    // Read, and know if we just created data to send
                    let outcome = if let Some(conn) = conns.get_mut(&fd) {
                        read_all(conn)
                    } else {
                        let _ = ep.delete(fd);
                        ReadOutcome::Continue
                    };

                    match outcome {
                        ReadOutcome::Close => {
                            drop_conn(&ep, &mut conns, fd);
                        }
                        ReadOutcome::WantWrite => {
                            // transition to Writing
                            if let Some(conn) = conns.get_mut(&fd) {
                                conn.state = ConnState::Writing;
                                if conn.write_since.is_none() {
                                    conn.write_since = Some(Instant::now());
                                }
                            }
                            let _ = ep.modify(fd, IN | OUT | RDHUP);
                        }
                        ReadOutcome::Continue => { /* stay as-is */ }
                    }
                }

                // Back-pressure: if out_buf is too large, pause reads for this fd
                if let Some(c) = conns.get(&fd) {
                    if c.out_buf.len() >= MAX_OUTBUF {
                        pause_reads(&ep, fd);
                    }
                }
            }

            // writable?
            if (evbits & OUT) != 0 {
                let outcome = if let Some(conn) = conns.get_mut(&fd) {
                    write_all(conn)
                } else {
                    let _ = ep.delete(fd);
                    WriteOutcome::Close
                };

                match outcome {
                    WriteOutcome::KeepWriting => { /* stay subscribed to OUT */ }
                    WriteOutcome::Done => {
                        if let Some(conn) = conns.get_mut(&fd) {
                            conn.state = ConnState::Reading;
                            conn.write_since = None; // clear write timer
                        }
                        let _ = ep.modify(fd, IN | RDHUP);
                    }
                    WriteOutcome::Close => {
                        drop_conn(&ep, &mut conns, fd);
                    }
                }

                // If out_buf shrank below resume watermark, resume reads
                if let Some(c) = conns.get(&fd) {
                    if c.out_buf.len() < OUTBUF_RESUME {
                        let still_writing =
                            matches!(c.state, ConnState::Writing) && !c.out_buf.is_empty();
                        resume_reads(&ep, fd, still_writing);
                    }
                }
            }
        }

        // timeouts & housekeeping
        sweep_timeouts(&ep, &mut conns);
        // metrics printing intentionally disabled/no-op here
    }
}
