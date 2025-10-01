#![cfg(unix)]

use crate::net::conn::{Conn, ConnState};
use crate::net::epoll::{zeroed_events, Epoll, ERR, HUP, IN, OUT, RDHUP};
use crate::net::listener::bind_nonblocking;

use super::{
    accept_all, drop_conn, read_all, sweep_timeouts, write_all, ReadOutcome, WriteOutcome,
};
use crate::net::reactor::metrics::print_metrics_tick;

use std::collections::HashMap;
use std::io::Result;
use std::os::fd::{AsRawFd, RawFd};
use std::time::Instant;

pub fn run() -> Result<()> {
    // 1) listener
    let listener = bind_nonblocking(("127.0.0.1", 8080))?;
    println!("listening on {}", listener.local_addr()?);

    // 2) epoll
    let ep = Epoll::new()?;
    ep.add(listener.as_raw_fd(), IN)?;

    // 3) fd -> Conn
    let mut conns: HashMap<RawFd, Conn> = HashMap::new();

    // 4) event buffer
    const MAX_EVENTS: usize = 128;
    let mut events = zeroed_events(MAX_EVENTS);
    let mut last_dump = Instant::now();
    // 5) loop
    loop {
        let n = ep.wait(&mut events, 250)?;
        for i in 0..n {
            let ev = events[i];
            let fd = ev.u64 as RawFd;
            let evbits = ev.events;

            // listener ready → accept as many as queued
            if fd == listener.as_raw_fd() {
                accept_all(&listener, &ep, &mut conns)?;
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

                if is_writing {
                    // do nothing; we'll flush via OUT
                } else {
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
            }
        }
        sweep_timeouts(&ep, &mut conns);
        // print_metrics_tick(&mut last_dump);
    }
}
