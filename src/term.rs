//! All the operating-system specific code lives here.
//! Both platforms are put into "virtual terminal" mode, so the rest of the
//! editor only deals with ANSI escape sequences.

use std::io::{self, Write};

const ENTER: &str = "\x1b[?1049h\x1b[?2004h"; // alternate screen, bracketed paste
const LEAVE: &str = "\x1b[?2004l\x1b[?1049l\x1b[0m\x1b[?25h";

/// Raw mode for as long as this value is alive (also restored on panic).
pub struct RawMode(sys::Saved);

impl RawMode {
    pub fn new() -> io::Result<Self> {
        let saved = sys::enable()?;
        print!("{ENTER}");
        io::stdout().flush()?;
        Ok(RawMode(saved))
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        print!("{LEAVE}");
        let _ = io::stdout().flush();
        sys::restore(&self.0);
    }
}

pub use sys::{read_input, size};

#[cfg(target_os = "linux")]
mod sys {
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

    extern "C" {
        fn tcgetattr(fd: i32, t: *mut Saved) -> i32;
        fn tcsetattr(fd: i32, when: i32, t: *const Saved) -> i32;
        fn cfmakeraw(t: *mut Saved);
        fn ioctl(fd: i32, req: std::ffi::c_ulong, ...) -> i32;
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

    pub fn size() -> (usize, usize) {
        let mut w = WinSize { row: 0, col: 0, x: 0, y: 0 };
        let ok = unsafe { ioctl(1, 0x5413, &mut w as *mut WinSize) } == 0;
        if ok && w.row > 0 && w.col > 0 {
            (w.row as usize, w.col as usize)
        } else {
            (24, 80)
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
}

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;
    use std::io;

    type Handle = *mut c_void;

    #[repr(C)]
    #[derive(Default)]
    struct Info {
        size: [i16; 2],
        cursor: [i16; 2],
        attr: u16,
        window: [i16; 4], // left, top, right, bottom
        max: [i16; 2],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(n: u32) -> Handle;
        fn GetConsoleMode(h: Handle, mode: *mut u32) -> i32;
        fn SetConsoleMode(h: Handle, mode: u32) -> i32;
        fn GetConsoleScreenBufferInfo(h: Handle, info: *mut Info) -> i32;
        fn ReadConsoleW(h: Handle, buf: *mut u16, len: u32, read: *mut u32, ctl: *mut c_void) -> i32;
    }

    const STD_IN: u32 = -10i32 as u32;
    const STD_OUT: u32 = -11i32 as u32;

    pub struct Saved(u32, u32);

    pub fn enable() -> io::Result<Saved> {
        unsafe {
            let (i, o) = (GetStdHandle(STD_IN), GetStdHandle(STD_OUT));
            let (mut im, mut om) = (0, 0);
            if GetConsoleMode(i, &mut im) == 0 || GetConsoleMode(o, &mut om) == 0 {
                return Err(io::Error::last_os_error());
            }
            // Off: processed, line, echo, quick-edit. On: VT input.
            let raw_in = (im & !(0x1 | 0x2 | 0x4 | 0x40)) | 0x80 | 0x200;
            // On: processed output, VT processing, no auto newline return.
            let raw_out = om | 0x1 | 0x4 | 0x8;
            if SetConsoleMode(i, raw_in) == 0 || SetConsoleMode(o, raw_out) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Saved(im, om))
        }
    }

    pub fn restore(s: &Saved) {
        unsafe {
            SetConsoleMode(GetStdHandle(STD_IN), s.0);
            SetConsoleMode(GetStdHandle(STD_OUT), s.1);
        }
    }

    pub fn size() -> (usize, usize) {
        let mut info = Info::default();
        if unsafe { GetConsoleScreenBufferInfo(GetStdHandle(STD_OUT), &mut info) } == 0 {
            return (24, 80);
        }
        let [l, t, r, b] = info.window;
        ((b - t + 1) as usize, (r - l + 1) as usize)
    }

    // ReadConsoleW directly: Rust's stdin treats Ctrl+Z as end-of-file on Windows.
    pub fn read_input() -> io::Result<String> {
        let mut data: Vec<u16> = Vec::new();
        let mut buf = [0u16; 4096];
        loop {
            let mut n = 0;
            let ok = unsafe {
                ReadConsoleW(GetStdHandle(STD_IN), buf.as_mut_ptr(), buf.len() as u32, &mut n, std::ptr::null_mut())
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            data.extend_from_slice(&buf[..n as usize]);
            // Wait for the second half of a surrogate pair.
            match data.last() {
                Some(&u) if !(0xD800..0xDC00).contains(&u) => return Ok(String::from_utf16_lossy(&data)),
                _ => continue,
            }
        }
    }
}
