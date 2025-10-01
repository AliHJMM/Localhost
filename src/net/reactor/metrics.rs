#![cfg(unix)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

pub static REQ_TOTAL: AtomicU64 = AtomicU64::new(0);
pub static BYTES_IN: AtomicU64 = AtomicU64::new(0);
pub static BYTES_OUT: AtomicU64 = AtomicU64::new(0);
pub static RESP_200: AtomicU64 = AtomicU64::new(0);
pub static RESP_400: AtomicU64 = AtomicU64::new(0);
pub static RESP_403: AtomicU64 = AtomicU64::new(0);
pub static RESP_404: AtomicU64 = AtomicU64::new(0);
pub static RESP_405: AtomicU64 = AtomicU64::new(0);
pub static RESP_408: AtomicU64 = AtomicU64::new(0);
pub static RESP_413: AtomicU64 = AtomicU64::new(0);
pub static RESP_500: AtomicU64 = AtomicU64::new(0);

pub fn inc_status(code: u16) {
    match code {
        200 => RESP_200.fetch_add(1, Ordering::Relaxed),
        400 => RESP_400.fetch_add(1, Ordering::Relaxed),
        403 => RESP_403.fetch_add(1, Ordering::Relaxed),
        404 => RESP_404.fetch_add(1, Ordering::Relaxed),
        405 => RESP_405.fetch_add(1, Ordering::Relaxed),
        408 => RESP_408.fetch_add(1, Ordering::Relaxed),
        413 => RESP_413.fetch_add(1, Ordering::Relaxed),
        500 => RESP_500.fetch_add(1, Ordering::Relaxed),
        _ => 0,
    };
}

pub fn add_in(n: usize) {
    BYTES_IN.fetch_add(n as u64, Ordering::Relaxed);
}
pub fn add_out(n: usize) {
    BYTES_OUT.fetch_add(n as u64, Ordering::Relaxed);
}
pub fn inc_req() {
    REQ_TOTAL.fetch_add(1, Ordering::Relaxed);
}

pub fn print_metrics_tick(last_dump: &mut Instant) {
    let now = Instant::now();
    if now.duration_since(*last_dump).as_secs() >= 10 {
        let reqs = REQ_TOTAL.load(Ordering::Relaxed);
        let in_b = BYTES_IN.load(Ordering::Relaxed);
        let out_b = BYTES_OUT.load(Ordering::Relaxed);
        let s200 = RESP_200.load(Ordering::Relaxed);
        let s400 = RESP_400.load(Ordering::Relaxed);
        let s403 = RESP_403.load(Ordering::Relaxed);
        let s404 = RESP_404.load(Ordering::Relaxed);
        let s405 = RESP_405.load(Ordering::Relaxed);
        let s408 = RESP_408.load(Ordering::Relaxed);
        let s413 = RESP_413.load(Ordering::Relaxed);
        let s500 = RESP_500.load(Ordering::Relaxed);

        println!(
            "[metrics] reqs={} in={}B out={}B | 200={} 400={} 403={} 404={} 405={} 408={} 413={} 500={}",
            reqs, in_b, out_b, s200, s400, s403, s404, s405, s408, s413, s500
        );
        *last_dump = now;
    }
}
