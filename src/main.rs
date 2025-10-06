#[cfg(unix)]
mod engine;

mod net;

#[cfg(unix)]
mod config;

fn main() {
    println!("booting server…");
    if let Err(e) = net::run() {
        eprintln!("fatal: {e}");
    }
}
