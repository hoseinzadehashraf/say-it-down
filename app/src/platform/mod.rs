//! What differs between systems. Each module offers the same functions.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(unix)]
pub use unix::{BIN, choose_recording, discard, documents_folder, local_time, open_file, open_page, protect, unprotect, write_private};
#[cfg(windows)]
pub use windows::*;

/// Whether what the speakers play can be recorded, which a meeting needs.
pub const HEARS_SPEAKERS: bool = cfg!(windows);

/// Tells the app that it was started again after an update.
pub const RESTARTED: &str = "--restarted";

/// The time on the user's clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalTime {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl LocalTime {
    /// What the clock shows so many seconds later, such as "10:02:14".
    pub fn after(&self, seconds: u32) -> String {
        let time = (self.hour * 60 + self.minute) * 60 + self.second + seconds;
        format!("{:02}:{:02}:{:02}", time / 3600 % 24, time / 60 % 60, time % 60)
    }
}

/// What the user does with the shortcut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    /// Whether we got it from the system.
    Works(bool),
    Down,
    Up,
}

/// In the units of the desktop: pixels, or points if `DESKTOP_IN_POINTS`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Area {
    /// How far a point is outside.
    pub fn distance(&self, x: i32, y: i32) -> i64 {
        let outside = |v: i32, from: i32, to: i32| (v.clamp(from, to) as i64 - v as i64).abs();
        outside(x, self.left, self.right) + outside(y, self.top, self.bottom)
    }
}
