//! What Linux and macOS have in common.

use std::path::{Path, PathBuf};

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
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
