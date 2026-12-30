//! Windows console code.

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

#[repr(C)]
#[derive(Default)]
struct SystemTime {
    year: u16,
    month: u16,
    weekday: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    millis: u16,
}

/// INPUT_RECORD, laid out for its keyboard form.
#[repr(C)]
#[derive(Default)]
struct Record {
    kind: u16,
    pad: u16,
    down: i32,
    repeat: u16,
    key: u16,
    scan: u16,
    ch: u16,
    modifiers: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn SetConsoleCtrlHandler(handler: extern "system" fn(u32) -> i32, add: i32) -> i32;
    fn GetLocalTime(t: *mut SystemTime);
    fn WaitForSingleObject(h: Handle, ms: u32) -> u32;
    fn PeekConsoleInputW(h: Handle, rec: *mut Record, len: u32, read: *mut u32) -> i32;
    fn ReadConsoleInputW(h: Handle, rec: *mut Record, len: u32, read: *mut u32) -> i32;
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
        // Off: processed, line, echo, quick-edit. On: mouse, VT input.
        let raw_in = (im & !(0x1 | 0x2 | 0x4 | 0x40)) | 0x10 | 0x80 | 0x200;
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

extern "system" fn stay_open(event: u32) -> i32 {
    (event <= 1) as i32 // Ctrl+C and Ctrl+Break are handled; closing still closes
}

/// Ctrl+C stops the compiler or your program, but not the editor.
pub fn survive_ctrl_c() {
    unsafe { SetConsoleCtrlHandler(stay_open, 1) };
}

pub fn size() -> (usize, usize) {
    let mut info = Info::default();
    if unsafe { GetConsoleScreenBufferInfo(GetStdHandle(STD_OUT), &mut info) } == 0 {
        return (24, 80);
    }
    let [l, t, r, b] = info.window;
    ((b - t + 1) as usize, (r - l + 1) as usize)
}

pub fn local_time() -> (u32, u32) {
    let mut t = SystemTime::default();
    unsafe { GetLocalTime(&mut t) };
    (t.hour as u32, t.minute as u32)
}

/// True once a key press is waiting; false after `ms` milliseconds without one.
pub fn wait_input(ms: u32) -> io::Result<bool> {
    unsafe {
        let h = GetStdHandle(STD_IN);
        loop {
            if WaitForSingleObject(h, ms) != 0 {
                return Ok(false);
            }
            let (mut rec, mut n) = (Record::default(), 0);
            if PeekConsoleInputW(h, &mut rec, 1, &mut n) == 0 {
                return Err(io::Error::last_os_error());
            }
            if n == 0 {
                return Ok(false);
            }
            // Shift, Ctrl, Alt, Caps Lock, Windows keys, Num and Scroll Lock.
            let modifier = matches!(rec.key, 0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0x90 | 0x91);
            let is_key = rec.kind == 1;
            if is_key
                && ((rec.down != 0 && (rec.ch != 0 || !modifier)) || rec.ch != 0 && rec.key == 0x12)
            {
                return Ok(true);
            }
            // Key releases, focus and resize events carry no text: discard,
            // otherwise ReadConsoleW would sit waiting and stop the clock.
            ReadConsoleInputW(h, &mut rec, 1, &mut n);
            if rec.kind == 4 {
                return Ok(false); // resized: redraw now
            }
        }
    }
}

// ReadConsoleW directly: Rust's stdin treats Ctrl+Z as end-of-file on Windows.
pub fn read_input() -> io::Result<String> {
    let mut data: Vec<u16> = Vec::new();
    let mut buf = [0u16; 4096];
    loop {
        let mut n = 0;
        let ok = unsafe {
            ReadConsoleW(
                GetStdHandle(STD_IN),
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut n,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        data.extend_from_slice(&buf[..n as usize]);
        // Wait for the second half of a surrogate pair.
        match data.last() {
            Some(&u) if !(0xD800..0xDC00).contains(&u) => {
                return Ok(String::from_utf16_lossy(&data))
            }
            _ => continue,
        }
    }
}
