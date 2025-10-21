#[cfg(unix)]
pub mod epoll;

#[cfg(unix)]
mod unix;

#[cfg(unix)]
pub use unix::Server;

#[cfg(not(unix))]
#[allow(dead_code)]
pub struct Server;
