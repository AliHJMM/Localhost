use std::io::{ErrorKind, Result};
use std::net::TcpListener;
use std::time::Duration;

pub fn run() -> Result<()> {
    // bind Listener and set non-blocking
    // We do Non-blocking because we are creating a single-threaded server so we cant just wait for connections to connect
    // We need a way to do other things while listening for connections
    // We dont want server to Freeze while waiting for connections
    let listener = TcpListener::bind(("127.0.0.1", 8080))?;
    listener.set_nonblocking(true)?;
    println!("listening on {}", listener.local_addr()?);

    // accept connections, if nothing pending, we back off
    loop {
        match listener.accept() {
            Ok((stream, addr)) => {
                println!(
                    "accepted connection from {addr}, fd open: {:?}",
                    stream.peer_addr()
                );
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                // nothing to accept right now; back off a little so we don't spin
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                eprintln!("accept error: {e}");
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

// epoll: we tell OS to watch the sockets and tell us if something changed (we set it to read or write later)
// Single Thread, we make kernel terminal watch the sockets, it returns a list of 5 sockets that are changed

// Without epoll lets say we have 100 client, we loop through them all and try to read from them
// lets say only 5 has data, by this we wasted time looping through 95 clients
// so epoll helps us to avoid this by notifying us only when something changes

// fd is an integer that represents resources saved in kernel
// we use fd rather than knowing everything about the resource
