#![cfg(unix)]

use super::conn::Conn;
use super::epoll::{zeroed_events, Epoll, ERR, HUP, IN, RDHUP};
use super::listener::bind_nonblocking;

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Result};
use std::net::TcpListener;
use std::os::fd::{AsRawFd, RawFd};

const MAX_INBUF: usize = 64 * 1024;

pub fn run() -> Result<()> {
    // 1) listener
    let listener = bind_nonblocking(("127.0.0.1", 8080))?;
    println!("listening on {}", listener.local_addr()?);

    // 2) epoll
    let ep = Epoll::new()?;
    ep.add(listener.as_raw_fd(), IN)?; // tell me when accept() won’t block

    // 3) fd -> Conn
    let mut conns: HashMap<RawFd, Conn> = HashMap::new();

    // 4) event buffer
    const MAX_EVENTS: usize = 128;
    let mut events = zeroed_events(MAX_EVENTS);

    // 5) loop
    loop {
        let n = ep.wait(&mut events, 1000)?;
        for i in 0..n {
            let ev = events[i];
            let fd = ev.u64 as RawFd;
            let evbits = ev.events;

            // listener ready → accept as many as queued
            if fd == listener.as_raw_fd() {
                accept_all(&listener, &ep, &mut conns)?;
                continue;
            }

            if (evbits & (ERR | HUP | RDHUP)) != 0 {
                println!("fd={} peer hangup/error (events=0x{:x})", fd, evbits);
                drop_conn(&ep, &mut conns, fd);
                continue;
            }

            if (evbits & IN) != 0 {
                let outcome = if let Some(conn) = conns.get_mut(&fd) {
                    read_all(conn)
                } else {
                    // unknown fd (defensive)
                    let _ = ep.delete(fd);
                    ReadOutcome::Continue
                };

                if let ReadOutcome::Close = outcome {
                    drop_conn(&ep, &mut conns, fd);
                }
            }
        }
    }
}

fn accept_all(listener: &TcpListener, ep: &Epoll, conns: &mut HashMap<RawFd, Conn>) -> Result<()> {
    loop {
        match listener.accept() {
            Ok((stream, addr)) => {
                stream.set_nonblocking(true)?;
                let cfd = stream.as_raw_fd();
                ep.add(cfd, IN | RDHUP)?;
                conns.insert(cfd, Conn::new(stream));
                println!("accepted fd={cfd} from {addr}");
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(e) => {
                eprintln!("accept error: {e}");
                break;
            }
        }
    }
    Ok(())
}

enum ReadOutcome {
    Continue,
    Close,
}

fn read_all(conn: &mut Conn) -> ReadOutcome {
    let mut tmp = [0u8; 4096];
    loop {
        match conn.stream.read(&mut tmp) {
            Ok(0) => {
                return ReadOutcome::Close;
            }
            Ok(nread) => {
                if conn.in_buf.len() + nread > MAX_INBUF {
                    eprintln!(
                        "fd={} exceeded MAX_INBUF ({} bytes) — closing",
                        conn.stream.as_raw_fd(),
                        MAX_INBUF
                    );
                    return ReadOutcome::Close;
                }

                conn.in_buf.extend_from_slice(&tmp[..nread]);
                conn.touch();
                println!(
                    "fd={} read {nread} bytes (total {})",
                    conn.stream.as_raw_fd(),
                    conn.in_buf.len()
                );
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                return ReadOutcome::Continue;
            }
            Err(e) => {
                eprintln!("read error fd={}: {e}", conn.stream.as_raw_fd());
                return ReadOutcome::Close;
            }
        }
    }
}

fn drop_conn(ep: &Epoll, conns: &mut HashMap<RawFd, Conn>, fd: RawFd) {
    let _ = ep.delete(fd);
    if let Some(c) = conns.remove(&fd) {
        println!("fd={} closed by peer", fd);
        let _ = c.stream.shutdown(std::net::Shutdown::Both);
    }
}
