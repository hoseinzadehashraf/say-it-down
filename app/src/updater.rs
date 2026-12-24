//! Newer versions of the app itself, from its releases on GitHub. Each system installs them in its own way: see
//! `install_app` in `platform`.

use crate::models::{HostFile, Problem, get, receive};
use crate::platform;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// Only the files of a release update themselves. One that somebody built is not replaced by another.
/// The build of a release sets this; other builds on GitHub leave it empty.
const IS_RELEASE: bool = match option_env!("SAY_IT_DOWN_UPDATES") {
    Some(set) => !set.is_empty(),
    None => false,
};
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The name of the download, for its progress.
pub const APP: &str = "Say It Down";
const RELEASES: &str = "https://api.github.com/repos/hoseinzadehashraf/say-it-down/releases?per_page=10";
/// Where people download it themselves.
pub const DOWNLOADS: &str = "https://github.com/hoseinzadehashraf/say-it-down/releases";

/// Such as 0.2.10, which is after 0.2.9.
type Version = [u32; 3];

fn version(text: &str) -> Option<Version> {
    let numbers: Vec<u32> = text.split('.').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    numbers.try_into().ok()
}

#[derive(Clone, Debug, PartialEq)]
struct Release {
    version: String,
    address: String,
    file: HostFile,
}

pub struct Updater {
    /// The file of this app.
    program: PathBuf,
    /// For downloads.
    folder: PathBuf,
    /// How the name of the file for this system ends, such as ".deb".
    package: &'static str,
    /// The one on disk, which is newer than the running one after an update.
    installed: Mutex<String>,
    found: Mutex<Option<Release>>,
}

impl Updater {
    /// None if this app can't be updated by itself.
    pub fn new(program: &Path, data: &Path) -> Option<Updater> {
        if !IS_RELEASE {
            return None;
        }
        let folder = data.join("update");
        let _ = std::fs::remove_dir_all(&folder); // what a crash left
        platform::tidy_after_update(program);
        let package = platform::package_of(program)?;
        Some(Updater { program: program.into(), folder, package, installed: Mutex::new(VERSION.into()), found: Mutex::new(None) })
    }

    /// The version of the latest release, if it is newer than what is installed.
    pub fn check(&self) -> Result<Option<String>, Problem> {
        let text = get(RELEASES.into())?.text().map_err(|e| Problem::Network(e.to_string()))?;
        let found = newest(&text, &self.installed.lock().unwrap(), self.package)?;
        let version = found.as_ref().map(|r| r.version.clone());
        *self.found.lock().unwrap() = found;
        Ok(version)
    }

    /// Downloads and installs what `check` found. The running app stays the old one until it is started again.
    pub fn install(&self, progress: &dyn Fn(u64, u64)) -> Result<(), Problem> {
        let Some(release) = self.found.lock().unwrap().clone() else { return Err(Problem::Network("no release was found".into())) };
        std::fs::create_dir_all(&self.folder)?;
        let package = self.folder.join(format!("say-it-down{}", self.package));
        let result = get(release.address.clone()).and_then(|from| {
            receive(Box::new(from), &package, "the app", &release.file, &|done| progress(done, release.file.size))?;
            Ok(platform::install_app(&package, &self.program, &release.version)?)
        });
        let _ = std::fs::remove_dir_all(&self.folder);
        result?;
        *self.installed.lock().unwrap() = release.version;
        Ok(())
    }
}

/// The newest release with a file for this system, if it is newer than `than`. `text` is GitHub's list.
fn newest(text: &str, than: &str, package: &str) -> Result<Option<Release>, Problem> {
    #[derive(Deserialize)]
    struct Entry {
        tag_name: String,
        #[serde(default)]
        draft: bool,
        assets: Vec<Asset>,
    }
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        size: u64,
        /// "sha256:" and the checksum.
        digest: Option<String>,
        browser_download_url: String,
    }
    let entries: Vec<Entry> = serde_json::from_str(text).map_err(|e| Problem::Network(e.to_string()))?;
    let release = |entry: Entry| {
        let name = entry.tag_name.strip_prefix('v')?;
        let number = version(name)?;
        let asset = entry.assets.into_iter().find(|a| a.name.ends_with(package))?;
        let sha256 = asset.digest?.strip_prefix("sha256:")?.to_string();
        Some((number, Release { version: name.into(), address: asset.browser_download_url, file: HostFile { size: asset.size, sha256 } }))
    };
    let newest = entries.into_iter().filter(|e| !e.draft).filter_map(release).max_by_key(|(number, _)| *number);
    Ok(newest.filter(|(number, _)| Some(*number) > version(than)).map(|(_, release)| release))
}

/// Fails if this program doesn't start here, or is another version than it should be.
pub fn starts(program: &Path, version: &str) -> std::io::Result<()> {
    let output = Command::new(program).arg("--version").output()?;
    let says = String::from_utf8_lossy(&output.stdout);
    if output.status.success() && says.trim() == version {
        return Ok(());
    }
    Err(std::io::Error::other(format!("the new app doesn't start: {}, '{}'", output.status, says.trim())))
}

/// Puts a file or folder in the place of another one, which may be running and is then kept as `old`.
pub fn swap(new: &Path, place: &Path, old: &Path) -> std::io::Result<()> {
    remove(old);
    if old.exists() {
        // It is still running, and what is in its place is a later one that is not
        return std::fs::rename(new, place);
    }
    std::fs::rename(place, old)?;
    std::fs::rename(new, place).inspect_err(|_| drop(std::fs::rename(old, place)))
}

pub fn remove(path: &Path) {
    let _ = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, files: &[&str]) -> String {
        let file = |name: &&str| format!(r#"{{"name":"{name}","size":5,"digest":"sha256:ab","browser_download_url":"https://host/{tag}/{name}"}}"#);
        format!(r#"{{"tag_name":"{tag}","draft":false,"assets":[{}]}}"#, files.iter().map(file).collect::<Vec<_>>().join(","))
    }

    #[test]
    fn finds_the_newest_release_for_this_system() {
        let all = ["say-it-down.exe", "say-it-down_1_amd64.deb", "SHA256SUMS"];
        let text = format!("[{},{},{}]", release("v0.2.9", &all), release("v0.2.10", &all), release("v0.3.0", &["say-it-down.exe"]));
        let find = |than, package| newest(&text, than, package).unwrap().map(|r| r.version);
        assert_eq!(find("0.2.9", ".deb").as_deref(), Some("0.2.10"), "10 is after 9, and 0.3.0 has no file for us");
        assert_eq!(find("0.2.9", ".exe").as_deref(), Some("0.3.0"));
        assert_eq!(find("0.3.0", ".exe"), None, "the same");
        assert_eq!(find("0.4.0", ".exe"), None, "never an older one");
        assert_eq!(find("0.2.9", ".rpm"), None);
        let found = newest(&text, "0.2.9", ".deb").unwrap().unwrap();
        assert_eq!(found.address, "https://host/v0.2.10/say-it-down_1_amd64.deb");
        assert_eq!(found.file, HostFile { size: 5, sha256: "ab".into() });
    }

    #[test]
    fn leaves_out_what_it_cannot_check_or_read() {
        let entry = release("v1.0.0", &["say-it-down.exe"]);
        let find = |entry: &str| newest(&format!("[{entry}]"), "0.2.0", ".exe").unwrap();
        assert!(find(&entry).is_some());
        assert_eq!(find(&entry.replace(r#""sha256:ab""#, "null")), None, "without a checksum");
        assert_eq!(find(&entry.replace("false", "true")), None, "a draft");
        assert_eq!(find(&entry.replace("v1.0.0", "nightly")), None);
        assert!(matches!(newest(r#"{"message":"rate limit"}"#, "0.2.0", ".exe"), Err(Problem::Network(_))));
    }

    #[test]
    #[ignore = "needs the internet"]
    fn finds_the_real_releases() {
        let text = get(RELEASES.into()).unwrap().text().unwrap();
        for package in [".exe", ".dmg", ".deb", ".rpm"] {
            let found = newest(&text, "0.0.1", package).unwrap().unwrap();
            assert!(found.file.size > 1_000_000 && found.file.sha256.len() == 64, "{found:?}");
        }
    }

    /// A program of the system that goes on for a while.
    fn sleeper(place: &Path) -> std::process::Child {
        let (from, arguments) =
            if cfg!(windows) { (r"C:\Windows\System32\PING.EXE", ["-n", "30", "127.0.0.1"].as_slice()) } else { ("/bin/sleep", ["30"].as_slice()) };
        std::fs::copy(from, place).unwrap();
        Command::new(place).args(arguments).stdout(std::process::Stdio::null()).spawn().unwrap()
    }

    #[test]
    fn replaces_a_running_program_twice() {
        let folder = tempfile::tempdir().unwrap();
        let [new, place, old] = ["new.exe", "app.exe", "old.exe"].map(|name| folder.path().join(name));
        let mut running = sleeper(&place);
        for content in ["second", "third"] {
            std::fs::write(&new, content).unwrap();
            swap(&new, &place, &old).unwrap();
            assert_eq!(std::fs::read_to_string(&place).unwrap(), content);
            assert!(!new.exists());
        }
        running.kill().unwrap();
        running.wait().unwrap();
    }

    #[test]
    fn keeps_the_app_if_the_new_one_cannot_be_put_there() {
        let folder = tempfile::tempdir().unwrap();
        let [new, place, old] = ["new", "app", "old"].map(|name| folder.path().join(name));
        std::fs::write(&place, "first").unwrap();
        assert!(swap(&new, &place, &old).is_err(), "there is no new one");
        assert_eq!(std::fs::read_to_string(&place).unwrap(), "first");
    }

    #[cfg(unix)]
    #[test]
    fn tries_the_new_app_first() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        // Another test that starts a program at this moment can keep the file open for a while
        let program = folder.path().join("app");
        std::fs::write(&program, "#!/bin/sh\n[ \"$1\" = --version ] && echo 0.2.3\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let answer = (0..20).find_map(|_| match starts(&program, "0.2.3") {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(100));
                None
            }
            answer => Some(answer),
        });
        answer.unwrap().unwrap();
        assert!(starts(&program, "0.2.4").is_err(), "another version");
        assert!(starts(&folder.path().join("none"), "0.2.3").is_err());
    }
}
