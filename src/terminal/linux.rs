//! Linux console code.

use std::io::{self, Read};

#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct Saved([u8; 256]); // opaque, larger than `struct termios`

#[repr(C)]
struct WinSize {
    row: u16,
    col: u16,
    x: u16,
    y: u16,
}

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

#[repr(C, align(8))]
struct Tm([i32; 32]); // starts with sec, min, hour; larger than `struct tm`

extern "C" {
    fn poll(fds: *mut PollFd, count: std::ffi::c_ulong, ms: i32) -> i32;
    fn time(t: *mut std::ffi::c_long) -> std::ffi::c_long;
    fn localtime_r(t: *const std::ffi::c_long, out: *mut Tm) -> *mut Tm;
    fn tcgetattr(fd: i32, t: *mut Saved) -> i32;
    fn tcsetattr(fd: i32, when: i32, t: *const Saved) -> i32;
    fn cfmakeraw(t: *mut Saved);
    fn ioctl(fd: i32, req: std::ffi::c_ulong, ...) -> i32;
    fn signal(number: i32, handler: extern "C" fn(i32)) -> usize;
}

pub fn enable() -> io::Result<Saved> {
    let mut t = Saved([0; 256]);
    if unsafe { tcgetattr(0, &mut t) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut raw = t;
    unsafe {
        cfmakeraw(&mut raw);
        if tcsetattr(0, 0, &raw) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(t)
}

pub fn restore(t: &Saved) {
    unsafe { tcsetattr(0, 0, t) };
}

extern "C" fn stay_open(_: i32) {}

/// Ctrl+C and Ctrl+\\ stop the compiler or your program, but not the editor.
/// A handler (unlike "ignore") is not passed on to child processes.
pub fn survive_ctrl_c() {
    unsafe {
        signal(2, stay_open); // SIGINT
        signal(3, stay_open); // SIGQUIT
    }
}

pub fn size() -> (usize, usize) {
    let mut w = WinSize {
        row: 0,
        col: 0,
        x: 0,
        y: 0,
    };
    let ok = unsafe { ioctl(1, 0x5413, &mut w as *mut WinSize) } == 0;
    if ok && w.row > 0 && w.col > 0 {
        (w.row as usize, w.col as usize)
    } else {
        (24, 80)
    }
}

pub fn local_time() -> (u32, u32) {
    let mut tm = Tm([0; 32]);
    unsafe {
        let now = time(std::ptr::null_mut());
        localtime_r(&now, &mut tm);
    }
    (tm.0[2] as u32, tm.0[1] as u32)
}

/// True once input is waiting; false after `ms` milliseconds without any.
pub fn wait_input(ms: u32) -> io::Result<bool> {
    let mut fd = PollFd {
        fd: 0,
        events: 1,
        revents: 0,
    };
    match unsafe { poll(&mut fd, 1, ms as i32) } {
        0 => Ok(false),
        n if n > 0 => Ok(true),
        _ => match io::Error::last_os_error() {
            e if e.kind() == io::ErrorKind::Interrupted => Ok(false), // a signal arrived
            e => Err(e),
        },
    }
}

/// Blocks until at least one byte of input is available.
pub fn read_input() -> io::Result<String> {
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = io::stdin().lock().read(&mut buf)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        data.extend_from_slice(&buf[..n]);
        match std::str::from_utf8(&data) {
            // A multi-byte character was split across reads: read more.
            Err(e) if e.error_len().is_none() => continue,
            _ => return Ok(String::from_utf8_lossy(&data).into_owned()),
        }
    }
}
