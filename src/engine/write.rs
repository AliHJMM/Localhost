#![cfg(unix)]

use crate::net::conn::Conn;
use crate::net::reactor::metrics::add_out;
use std::io::{ErrorKind, Write};
use std::os::fd::AsRawFd;
use std::time::Instant;

pub enum WriteOutcome {
    KeepWriting,
    Done,
    Close,
}

pub(crate) fn write_all(conn: &mut Conn) -> WriteOutcome {
    while !conn.out_buf.is_empty() {
        match conn.stream.write(&conn.out_buf) {
            Ok(0) => {
                return WriteOutcome::KeepWriting;
            }
            Ok(nwrote) => {
                conn.out_buf.drain(..nwrote);
                conn.touch();
                add_out(nwrote);
                conn.write_since = Some(Instant::now()); // mark write progress
                println!(
                    "fd={} wrote {} bytes (out_remaining {})",
                    conn.stream.as_raw_fd(),
                    nwrote,
                    conn.out_buf.len()
                );
            }

            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                return WriteOutcome::KeepWriting;
            }
            Err(e) => {
                eprintln!("write error fd={}: {e}", conn.stream.as_raw_fd());
                return WriteOutcome::Close;
            }
        }
    }

    if conn.want_close {
        return WriteOutcome::Close;
    }
    WriteOutcome::Done
}
