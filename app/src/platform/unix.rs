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

/// In the browser.
pub fn open_page(address: &str) {
    open_file(Path::new(address));
}

/// Runs a program of the system to its end.
pub fn run(command: &mut std::process::Command) -> std::io::Result<()> {
    let output = command.output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(std::io::Error::other(format!("{}: {}, {}", command.get_program().display(), output.status, String::from_utf8_lossy(&output.stderr).trim())))
}

/// Only the rights of the file protect it here: see `write_private`.
pub fn protect(secret: &[u8]) -> std::io::Result<Vec<u8>> {
    Ok(secret.into())
}

pub fn unprotect(secret: &[u8]) -> Option<Vec<u8>> {
    Some(secret.into())
}

/// Nobody else on this computer can read the file.
pub fn write_private(file: &Path, content: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::remove_file(file); // it may have other rights
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(file)?.write_all(content)
}

/// Asks the user for a file. Not needed yet: the window with the meetings is on Windows only.
pub fn choose_recording(_owner: usize, _kinds: &[&str]) -> Option<PathBuf> {
    None
}

/// What people call the place of `discard`.
pub const BIN: &str = "Trash";

/// Moves a file to the bin of the desktop.
pub fn discard(path: &Path) -> std::io::Result<()> {
    let (program, first) = if cfg!(target_os = "macos") { ("trash", None) } else { ("gio", Some("trash")) };
    let status = std::process::Command::new(program).args(first).arg(path).status()?;
    if status.success() { Ok(()) } else { Err(std::io::Error::other(format!("{program}: {status}"))) }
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
