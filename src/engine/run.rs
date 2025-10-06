#![cfg(unix)]

use crate::net::conn::{Conn, ConnState};
use crate::net::epoll::{zeroed_events, Epoll, ERR, HUP, IN, OUT, RDHUP};
use crate::net::listener::bind_nonblocking;

use super::{
    accept_all, drop_conn, read_all, sweep_timeouts, write_all, ReadOutcome, WriteOutcome,
};
use crate::net::reactor::constants::{MAX_OUTBUF, OUTBUF_RESUME};

use std::collections::{HashMap, HashSet};
use std::io::Result;
use std::net::TcpListener;
use std::os::fd::{AsRawFd, RawFd};
use std::time::Instant;

// NEW: pull in config
use crate::config;

fn pause_reads(ep: &Epoll, fd: RawFd) {
    let _ = ep.modify(fd, OUT | RDHUP);
}

fn resume_reads(ep: &Epoll, fd: RawFd, also_out: bool) {
    let mask = if also_out {
        IN | OUT | RDHUP
    } else {
        IN | RDHUP
    };
    let _ = ep.modify(fd, mask);
}

pub fn run() -> Result<()> {
    // 0) config (host/ports from env or localhost.toml)
    let cfg = config::load()?;
    crate::config::set_global(cfg);

    // 1) listeners (multi)
    let listeners_cfg = crate::config::listeners().to_vec();
    if listeners_cfg.is_empty() {
        eprintln!("No valid listeners configured.");
        return Ok(());
    }

    let mut listeners: Vec<TcpListener> = Vec::with_capacity(listeners_cfg.len());
    for lcfg in &listeners_cfg {
        let l = bind_nonblocking((&lcfg.host, lcfg.port))?;
        println!("listening on {}:{}", &lcfg.host, lcfg.port);
        listeners.push(l);
    }

    // 2) epoll
    let ep = Epoll::new()?;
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

            if listener_fds.contains(&fd) {
                if let Some(listener) = listeners.iter().find(|l| l.as_raw_fd() == fd) {
                    accept_all(listener, &ep, &mut conns)?;
                }
                continue;
            }

            if (evbits & (ERR | HUP | RDHUP)) != 0 {
                println!("fd={} peer hangup/error (events=0x{:x})", fd, evbits);
                drop_conn(&ep, &mut conns, fd);
                continue;
            }

            if (evbits & IN) != 0 {
                let is_writing = conns
                    .get(&fd)
                    .map(|c| matches!(c.state, ConnState::Writing))
                    .unwrap_or(false);

                if !is_writing {
                    let outcome = if let Some(conn) = conns.get_mut(&fd) {
                        read_all(conn)
                    } else {
                        let _ = ep.delete(fd);
                        ReadOutcome::Continue
                    };

                    match outcome {
                        ReadOutcome::Close => drop_conn(&ep, &mut conns, fd),
                        ReadOutcome::WantWrite => {
                            if let Some(conn) = conns.get_mut(&fd) {
                                conn.state = ConnState::Writing;
                                if conn.write_since.is_none() {
                                    conn.write_since = Some(Instant::now());
                                }
                            }
                            let _ = ep.modify(fd, IN | OUT | RDHUP);
                        }
                        ReadOutcome::Continue => {}
                    }
                }

                if let Some(c) = conns.get(&fd) {
                    if c.out_buf.len() >= MAX_OUTBUF {
                        pause_reads(&ep, fd);
                    }
                }
            }

            if (evbits & OUT) != 0 {
                let outcome = if let Some(conn) = conns.get_mut(&fd) {
                    write_all(conn)
                } else {
                    let _ = ep.delete(fd);
                    WriteOutcome::Close
                };

                match outcome {
                    WriteOutcome::KeepWriting => {}
                    WriteOutcome::Done => {
                        if let Some(conn) = conns.get_mut(&fd) {
                            conn.state = ConnState::Reading;
                            conn.write_since = None;
                        }
                        let _ = ep.modify(fd, IN | RDHUP);
                    }
                    WriteOutcome::Close => drop_conn(&ep, &mut conns, fd),
                }

                if let Some(c) = conns.get(&fd) {
                    if c.out_buf.len() < OUTBUF_RESUME {
                        let still_writing =
                            matches!(c.state, ConnState::Writing) && !c.out_buf.is_empty();
                        resume_reads(&ep, fd, still_writing);
                    }
                }
            }
        }

        sweep_timeouts(&ep, &mut conns);
    }
}
