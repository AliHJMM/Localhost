pub mod conn;
#[cfg(unix)]
pub mod epoll;
#[cfg(unix)]
pub mod listener;
#[cfg(unix)]
pub mod reactor;

#[cfg(unix)]
pub use reactor::run;

#[cfg(windows)]
pub fn run() -> std::io::Result<()> {
    eprintln!("This server uses epoll (Linux). Run using WSL.");
    Ok(())
}
