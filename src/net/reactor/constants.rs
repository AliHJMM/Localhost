#![cfg(unix)]

use std::result::Result as StdResult;

pub const IDLE_TIMEOUT_MS: u64 = 15_000;
pub const HEADER_TIMEOUT_MS: u64 = 5_000;
pub const WRITE_TIMEOUT_MS: u64 = 5_000;

pub const MAX_HEADER_BYTES: usize = 16 * 1024;
pub const MAX_OUTBUF: usize = 256 * 1024;
pub const OUTBUF_RESUME: usize = 128 * 1024;

pub const MAX_UPLOAD_PART_BYTES: usize = 8 * 1024 * 1024;

pub const CGI_TIMEOUT_MS: u64 = 2_000;
pub const MAX_CGI_OUTPUT: usize = 256 * 1024;

pub type ParseResult<T> = StdResult<T, &'static str>;
