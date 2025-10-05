#![cfg(unix)]

use std::result::Result as StdResult;

pub const IDLE_TIMEOUT_MS: u64 = 15_000;
pub const HEADER_TIMEOUT_MS: u64 = 5_000;
pub const WRITE_TIMEOUT_MS: u64 = 5_000;

pub const MAX_INBUF: usize = 64 * 1024;
pub const SMALL_BODY_MAX: usize = 8 * 1024;

pub const WWW_ROOT: &str = "www";
pub const ERROR_DIR: &str = "www/errors";

pub const MAX_HEADER_BYTES: usize = 16 * 1024;
pub const MAX_OUTBUF: usize = 256 * 1024;
pub const OUTBUF_RESUME: usize = 128 * 1024;

pub type ParseResult<T> = StdResult<T, &'static str>;
