//  epoll: we tell OS to watch the sockets and tell us if something changed (we set it to read or write later)
//  Single Thread, we make kernel terminal watch the sockets, it returns a list of 5 sockets that are changed

//  Without epoll lets say we have 100 client, we loop through them all and try to read from them
//  lets say only 5 has data, by this we wasted time looping through 95 clients
//  so epoll helps us to avoid this by notifying us only when something changes

// fd is an integer that represents resources saved in kernel
// we use fd rather than knowing everything about the resource

#![cfg(unix)]

use libc::{
    close, epoll_create1, epoll_ctl, epoll_event, epoll_wait, EPOLL_CLOEXEC, EPOLL_CTL_ADD,
    EPOLL_CTL_DEL, EPOLL_CTL_MOD,
};
use std::io::{ErrorKind, Result};
use std::mem::MaybeUninit;
use std::os::fd::RawFd;

pub const IN: u32 = libc::EPOLLIN as u32;
pub const OUT: u32 = libc::EPOLLOUT as u32;
pub const ERR: u32 = libc::EPOLLERR as u32;
pub const HUP: u32 = libc::EPOLLHUP as u32; // Hangup
pub const RDHUP: u32 = libc::EPOLLRDHUP as u32; // Client closed

// Hold Returned fd from epoll_create1
pub struct Epoll {
    fd: RawFd,
}

impl Epoll {
    // Creates the epoll instance
    pub fn new() -> Result<Self> {
        let fd = unsafe { epoll_create1(EPOLL_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self { fd })
    }

    // Add fd to epoll instance
    // Mask = Event (IN, OUT, ERR, HUP, ...)
    pub fn add(&self, fd: RawFd, mask: u32) -> Result<()> {
        let mut ev = epoll_event {
            events: mask,
            u64: fd as u64,
        };

        // EPOLL_CTL_ADD = add fd to epoll instance
        // &mut ev as *mut _ = pointer to event
        // Safe = No Pointers, Buffer Overflow, Data Races so we use unsafe
        let rc = unsafe { epoll_ctl(self.fd, EPOLL_CTL_ADD, fd, &mut ev as *mut _) };
        if rc < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// EPOLL_CTL_MOD = Modify fd in epoll instance
    pub fn modify(&self, fd: RawFd, mask: u32) -> Result<()> {
        let mut ev = epoll_event {
            events: mask,
            u64: fd as u64,
        };
        let rc = unsafe { epoll_ctl(self.fd, EPOLL_CTL_MOD, fd, &mut ev as *mut _) };
        if rc < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// EPOLL_CTL_DEL = Delete fd from epoll instance
    pub fn delete(&self, fd: RawFd) -> Result<()> {
        let rc = unsafe { epoll_ctl(self.fd, EPOLL_CTL_DEL, fd, std::ptr::null_mut()) };
        if rc < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    //  Kernel sleep until fd has event or timeout reached
    // as_mut_ptr = pointer to event buffer
    // out.len() = Max events to write
    pub fn wait(&self, out: &mut [libc::epoll_event], timeout_ms: i32) -> Result<usize> {
        let n = unsafe { epoll_wait(self.fd, out.as_mut_ptr(), out.len() as i32, timeout_ms) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == ErrorKind::Interrupted {
                return Ok(0);
            }
            return Err(e);
        }
        Ok(n as usize)
    }
}

impl Drop for Epoll {
    // Auto Close fd when out of scope
    fn drop(&mut self) {
        unsafe {
            close(self.fd);
        }
    }
}

// Builds a vector of size n with epoll_event structs zeroed
// We use it to pass buffer into epoll_wait so it can write which fds are ready
pub fn zeroed_events(n: usize) -> Vec<libc::epoll_event> {
    let mut v = Vec::with_capacity(n);
    for _ in 0..n {
        let ev = unsafe { MaybeUninit::<libc::epoll_event>::zeroed().assume_init() };
        v.push(ev);
    }
    v
}
