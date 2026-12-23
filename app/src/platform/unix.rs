//! What Linux and macOS have in common.

use super::LocalTime;
use std::path::{Path, PathBuf};

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

pub fn documents_folder() -> PathBuf {
    home().join("Documents")
}

pub fn local_time() -> LocalTime {
    let time = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut time = std::mem::zeroed::<libc::tm>();
        libc::localtime_r(&now, &mut time);
        time
    };
    let [year, month, day] = [time.tm_year + 1900, time.tm_mon + 1, time.tm_mday].map(|n| n as u32);
    let [hour, minute, second] = [time.tm_hour, time.tm_min, time.tm_sec].map(|n| n as u32);
    LocalTime { year, month, day, hour, minute, second }
}

/// In the app that the user has for it.
pub fn open_file(path: &Path) {
    let _ = std::process::Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" }).arg(path).spawn();
}

/// False if another process has locked the file. The lock ends with this process.
pub fn lock(file: &Path) -> bool {
    use std::os::fd::AsRawFd;
    let _ = std::fs::create_dir_all(file.parent().unwrap_or(Path::new("/")));
    let Ok(file) = std::fs::File::create(file) else { return true };
    let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    std::mem::forget(file);
    locked
}
