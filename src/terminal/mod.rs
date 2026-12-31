//! Everything that talks to the terminal. Operating-system code is in
//! linux.rs and windows.rs.
//! Both platforms are put into "virtual terminal" mode, so the rest of the
//! editor only deals with ANSI escape sequences.

use std::io::{self, Write};

pub mod input;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as sys;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as sys;

// Alternate screen, bracketed paste, mouse clicks and drags.
const ENTER: &str = "\x1b[?1049h\x1b[?2004h\x1b[?1002h\x1b[?1006h";
const LEAVE: &str = "\x1b[0 q\x1b[?1006l\x1b[?1002l\x1b[?2004l\x1b[?1049l\x1b[0m\x1b[?25h";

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

pub use sys::{read_input, size, survive_ctrl_c, wait_input};

/// Local hour (0-23) and minute.
pub fn time() -> (u32, u32) {
    sys::local_time()
}

/// Local time such as "4:05 PM".
pub fn clock() -> String {
    let (hour, minute) = sys::local_time();
    twelve_hour(hour, minute)
}

fn twelve_hour(hour: u32, minute: u32) -> String {
    let half = if hour < 12 { "AM" } else { "PM" };
    format!("{}:{minute:02} {half}", (hour + 11) % 12 + 1)
}

#[cfg(test)]
mod tests {
    #[test]
    fn clock_format() {
        assert_eq!(super::twelve_hour(0, 5), "12:05 AM");
        assert_eq!(super::twelve_hour(12, 0), "12:00 PM");
        assert_eq!(super::twelve_hour(16, 46), "4:46 PM");
        assert!(super::clock().ends_with('M'));
    }
}
