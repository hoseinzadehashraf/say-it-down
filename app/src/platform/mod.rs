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
#[cfg(windows)]
pub use windows::*;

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
