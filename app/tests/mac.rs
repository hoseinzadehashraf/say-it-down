//! The whole app on a real Mac: it takes the mouse and the keyboard for a minute, so run it only on a machine for tests.
//! The terminal needs Accessibility. SAY_IT_DOWN_PICTURES is a folder for screenshots:
//! SAY_IT_DOWN_PICTURES=/tmp cargo test --test mac -- --ignored --nocapture
#![cfg(target_os = "macos")]

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> *mut c_void;
    fn CGEventCreateMouseEvent(source: *const c_void, kind: u32, at: Point, button: u32) -> *mut c_void;
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *mut c_void);
    fn CGMainDisplayID() -> u32;
    fn CGDisplayPixelsWide(display: u32) -> usize;
}

fn wait(milliseconds: u64) {
    std::thread::sleep(Duration::from_millis(milliseconds));
}

fn run(program: &str, arguments: &[&str]) -> String {
    let output = Command::new(program).args(arguments).output().unwrap();
    String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).trim().to_string()
}

fn script(text: &str) -> String {
    run("osascript", &["-e", text])
}

fn picture(name: &str) {
    if let Some(folder) = std::env::var_os("SAY_IT_DOWN_PICTURES") {
        run("screencapture", &["-x", Path::new(&folder).join(format!("{name}.png")).to_str().unwrap()]);
    }
}

/// Control, Shift and Space
fn shortcut(down: bool) {
    const CONTROL: (u16, u64) = (59, 0x40000);
    const SHIFT: (u16, u64) = (56, 0x20000);
    const SPACE: u16 = 49;
    let both = CONTROL.1 | SHIFT.1;
    let steps = if down { [(CONTROL.0, CONTROL.1), (SHIFT.0, both), (SPACE, both)] } else { [(SPACE, both), (SHIFT.0, CONTROL.1), (CONTROL.0, 0)] };
    for (key, flags) in steps {
        unsafe {
            let event = CGEventCreateKeyboardEvent(std::ptr::null(), key, down);
            CGEventSetFlags(event, flags);
            CGEventPost(0, event);
        }
        wait(40);
    }
}

fn mouse(kind: u32, at: Point) {
    unsafe { CGEventPost(0, CGEventCreateMouseEvent(std::ptr::null(), kind, at, 0)) };
    wait(40);
}

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "takes the mouse and the keyboard"]
fn types_while_the_shortcut_or_the_button_is_held() {
    let folder = tempfile::tempdir().unwrap();
    let speech = folder.path().join("speech.wav");
    let said = run(
        "say",
        &["-o", speech.to_str().unwrap(), "--data-format=LEF32@16000", "The meeting starts at nine tomorrow morning. Please bring the report with you."],
    );
    assert!(speech.exists(), "{said}");
    let note = folder.path().join("note.txt");
    std::fs::write(&note, "").unwrap();
    run("open", &["-a", "TextEdit", note.to_str().unwrap()]);
    wait(4000);
    let editor = run("pgrep", &["-x", "TextEdit"]);

    let data = PathBuf::from(std::env::var_os("HOME").unwrap()).join("Library/Application Support/Say It Down");
    std::fs::create_dir_all(data.join("Test")).unwrap();
    std::fs::write(data.join("Test/place.json"), r#"{"X":5000,"Y":300}"#).unwrap();
    let app = Command::new(env!("CARGO_BIN_EXE_say-it-down")).arg("--test-recording").arg(&speech).arg(&editor).spawn().unwrap();
    let _app = Running(app);
    let start = Instant::now();
    wait(3000);
    picture("1-start");
    while !data.join("models/models.json").exists() && start.elapsed() < Duration::from_secs(90) {
        wait(500);
    }
    wait(3000);
    picture("2-ready");
    let front = || script("tell application \"System Events\" to name of first process whose frontmost is true");
    let text = || script("tell application \"System Events\" to value of text area 1 of scroll area 1 of window 1 of process \"TextEdit\"");
    eprintln!("in front: {}", front());

    shortcut(true);
    wait(1500);
    picture("3-shortcut-held");
    wait(6500);
    shortcut(false);
    wait(3000);
    picture("4-let-go");
    let with_keys = text();
    eprintln!("typed with the shortcut: {with_keys}");

    // Next to the right edge of the screen, at the height given above
    let button = Point { x: unsafe { CGDisplayPixelsWide(CGMainDisplayID()) } as f64 - 40.0, y: 300.0 };
    const MOVED: u32 = 5;
    const DOWN: u32 = 1;
    const UP: u32 = 2;
    mouse(MOVED, button);
    wait(600);
    mouse(DOWN, button);
    wait(1500);
    picture("5-button-held");
    let front_while_held = front();
    wait(6500);
    mouse(UP, button);
    wait(3000);
    picture("6-button-let-go");
    let with_mouse = text();
    eprintln!("then with the button: {with_mouse}; in front: {front_while_held}");

    assert!(with_keys.to_lowercase().contains("meeting"), "shortcut: {with_keys}");
    assert!(with_mouse.to_lowercase().matches("meeting").count() == 2, "button: {with_mouse}");
    assert_eq!(front_while_held, "TextEdit");
}
