#[cfg(unix)]
mod engine;

mod net;

fn main() {
    println!("booting server…");
    if let Err(e) = net::run() {
        eprintln!("fatal: {e}");
    }
}
