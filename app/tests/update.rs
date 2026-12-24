//! Replaces a running program with the real app, as an update on Windows does.
#![cfg(windows)]

use say_it_down::{platform, updater};
use std::path::Path;
use std::process::{Command, Stdio};

#[test]
fn installs_the_app_over_a_running_one() {
    let folder = tempfile::tempdir().unwrap();
    let [program, package, old] = ["app.exe", "package.exe", "app.old.exe"].map(|name| folder.path().join(name));
    let app = Path::new(env!("CARGO_BIN_EXE_say-it-down"));
    std::fs::copy(r"C:\Windows\System32\PING.EXE", &program).unwrap();
    std::fs::copy(app, &package).unwrap();
    let size = |path: &Path| std::fs::metadata(path).unwrap().len();
    let before = size(&program);
    let mut running = Command::new(&program).args(["-n", "60", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();

    let refused = platform::install_app(&package, &program, "99.0.0");
    assert!(refused.is_err(), "another version than the release says");
    std::fs::write(&package, "not a program").unwrap();
    assert!(platform::install_app(&package, &program, updater::VERSION).is_err());
    assert_eq!(size(&program), before, "the old one stays");

    std::fs::copy(app, &package).unwrap();
    platform::install_app(&package, &program, updater::VERSION).unwrap();
    assert_eq!(size(&program), size(app));
    assert!(running.try_wait().unwrap().is_none(), "the old one still runs");
    updater::starts(&program, updater::VERSION).unwrap();

    running.kill().unwrap();
    running.wait().unwrap();
    platform::tidy_after_update(&program);
    assert!((0..50).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(200));
        !old.exists()
    }));
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2, "nothing else is left");
}
