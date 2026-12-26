//! Real key events on X11. Run it on a display of its own, as it types and changes the keyboard:
//! xvfb-run -a cargo test --test x11 -- --ignored --test-threads 1
#![cfg(target_os = "linux")]

use say_it_down::platform::{Keyboard, Press, keyboard_language, watch_shortcut};
use say_it_down::typist::Typist;
use std::io::{Read, Write};
use std::process::Command;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xkb::{self, ConnectionExt as _};
use x11rb::protocol::xproto::*;
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use xkeysym::Keysym;

fn setxkbmap(arguments: &[&str]) {
    // Without any client, the display would start anew and forget the layout
    std::mem::forget(x11rb::connect(None).unwrap());
    assert!(Command::new("setxkbmap").args(arguments).status().unwrap().success());
}

/// A window that has the keyboard and writes down what a text field would get.
struct Field {
    connection: RustConnection,
}

impl Field {
    fn open(process: u32) -> Field {
        let (connection, screen) = x11rb::connect(None).unwrap();
        let root = &connection.setup().roots[screen];
        let window = connection.generate_id().unwrap();
        let events = CreateWindowAux::new().event_mask(EventMask::KEY_PRESS | EventMask::EXPOSURE);
        connection.create_window(0, window, root.root, 0, 0, 200, 100, 0, WindowClass::INPUT_OUTPUT, 0, &events).unwrap().check().unwrap();
        let pid = connection.intern_atom(false, b"_NET_WM_PID").unwrap().reply().unwrap().atom;
        connection.change_property32(PropMode::REPLACE, window, pid, AtomEnum::CARDINAL, &[process]).unwrap();
        connection.map_window(window).unwrap();
        connection.flush().unwrap();
        while !matches!(connection.wait_for_event().unwrap(), Event::Expose(_)) {}
        connection.set_input_focus(InputFocus::POINTER_ROOT, window, 0u32).unwrap().check().unwrap();
        connection.xkb_use_extension(1, 0).unwrap().reply().unwrap();
        Field { connection }
    }

    /// Looks each key up as it comes, as apps do.
    fn read(&self, until: impl Fn() -> bool) -> String {
        let mut text = String::new();
        loop {
            let finished = until();
            while let Some(event) = self.connection.poll_for_event().unwrap() {
                if let Event::KeyPress(key) = event {
                    let map = self.connection.get_keyboard_mapping(key.detail, 1).unwrap().reply().unwrap().keysyms;
                    let state = u16::from(key.state);
                    let level = ((state >> 13 & 3) * 2 + (state & 1)) as usize;
                    let symbol = Keysym::new(*map.get(level).unwrap_or(&0));
                    text.extend(symbol.key_char());
                }
            }
            if finished {
                return text;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

fn typed(text: &str) -> String {
    let field = Field::open(std::process::id());
    let typist = Typist::new(|| Keyboard::new(Some(std::process::id())));
    typist.type_text(text.into());
    let start = Instant::now();
    field.read(|| !typist.is_typing() || start.elapsed() > Duration::from_secs(20))
}

#[test]
#[ignore = "needs a display of its own"]
fn types_what_the_layout_has_and_what_it_lacks() {
    setxkbmap(&["us"]);
    assert_eq!(keyboard_language().unwrap().tag, "en");
    let english = "The meeting starts at 10:30, doesn't it? (Yes!) ";
    assert_eq!(typed(english), english);
    let mixed = "Café in Zürich, فارسی and 😀. ";
    assert_eq!(typed(mixed), mixed);

    setxkbmap(&["ir"]);
    assert_eq!(keyboard_language().unwrap().tag, "fa");
    let persian = "سلام، این یک آزمایش است. می\u{200C}شود؟ ";
    assert_eq!(typed(persian), persian);
}

#[test]
#[ignore = "needs a display of its own"]
fn follows_a_switch_between_two_layouts() {
    setxkbmap(&["us,ir"]);
    assert_eq!(keyboard_language().unwrap().tag, "en");
    let (connection, _) = x11rb::connect(None).unwrap();
    connection.xkb_use_extension(1, 0).unwrap().reply().unwrap();
    let none = ModMask::from(0u16);
    connection.xkb_latch_lock_state(xkb::ID::USE_CORE_KBD.into(), none, none, true, xkb::Group::M2, none, false, 0).unwrap().check().unwrap();
    assert_eq!(keyboard_language().unwrap().tag, "fa");
    let persian = "سلام دنیا ";
    assert_eq!(typed(persian), persian);
    setxkbmap(&["us"]);
}

#[test]
#[ignore = "needs a display of its own"]
fn never_types_into_another_process() {
    setxkbmap(&["us"]);
    let field = Field::open(1);
    // No process has this number, so the text never comes out, also not in the next test
    let typist = Typist::new(|| Keyboard::new(Some(u32::MAX)));
    typist.type_text("secret".into());
    let start = Instant::now();
    assert_eq!(field.read(|| start.elapsed() > Duration::from_secs(1)), "");
    assert!(typist.is_typing());
}

#[test]
#[ignore = "needs a display of its own"]
fn reports_when_the_shortcut_is_held_and_let_go() {
    setxkbmap(&["us"]);
    let (send, receive) = channel();
    watch_shortcut(move |press| send.send(press).unwrap());
    let next = || receive.recv_timeout(Duration::from_secs(3));
    assert_eq!(next(), Ok(Press::Works(true)));

    let (connection, screen) = x11rb::connect(None).unwrap();
    let root = connection.setup().roots[screen].root;
    let key = |kind: u8, code: u8| {
        connection.xtest_fake_input(kind, code, 0, root, 0, 0, 0).unwrap().check().unwrap();
        std::thread::sleep(Duration::from_millis(30));
    };
    const CONTROL: u8 = 37;
    const ALT: u8 = 64;
    const SPACE: u8 = 65;
    // Space or Ctrl can be let go first
    for release in [[SPACE, ALT, CONTROL], [CONTROL, ALT, SPACE]] {
        for code in [CONTROL, ALT, SPACE] {
            key(KEY_PRESS_EVENT, code);
        }
        assert_eq!(next(), Ok(Press::Down));
        std::thread::sleep(Duration::from_millis(900)); // long enough for the key to repeat
        assert!(receive.try_recv().is_err(), "nothing while held");
        for code in release {
            key(KEY_RELEASE_EVENT, code);
        }
        assert_eq!(next(), Ok(Press::Up));
        std::thread::sleep(Duration::from_millis(100));
        assert!(receive.try_recv().is_err(), "one release");
    }
}

/// Set SAY_IT_DOWN_SPEECH to a 16 kHz mono float .wav with English in it, and XDG_DATA_HOME to a folder for the model.
#[test]
#[ignore = "needs a display of its own, a recording and the internet"]
fn the_app_types_what_is_said_while_the_shortcut_is_held() {
    let Some(speech) = std::env::var_os("SAY_IT_DOWN_SPEECH") else { return eprintln!("skipped: no recording") };
    setxkbmap(&["us"]);
    let field = Field::open(std::process::id());
    let mut app = Command::new(env!("CARGO_BIN_EXE_say-it-down")).arg("--test-recording").arg(speech).arg(std::process::id().to_string()).spawn().unwrap();
    let (connection, screen) = x11rb::connect(None).unwrap();
    let root = connection.setup().roots[screen].root;
    let wait = |seconds: u64| {
        let start = Instant::now();
        field.read(|| start.elapsed() > Duration::from_secs(seconds))
    };
    wait(std::env::var("SAY_IT_DOWN_WAIT").ok().and_then(|s| s.parse().ok()).unwrap_or(4));
    for key in [37, 64, 65] {
        connection.xtest_fake_input(KEY_PRESS_EVENT, key, 0, root, 0, 0, 0).unwrap().check().unwrap();
    }
    wait(7);
    for key in [65, 64, 37] {
        connection.xtest_fake_input(KEY_RELEASE_EVENT, key, 0, root, 0, 0, 0).unwrap().check().unwrap();
    }
    let text = wait(4);
    app.kill().unwrap();
    app.wait().unwrap();
    eprintln!("typed: {text}");
    assert!(text.to_lowercase().contains("meeting"), "{text}");
}

/// A service that answers every request with the same sentence. Returns its address.
fn stand_in_service(answer: &'static str) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for connection in listener.incoming() {
            let mut connection = connection.unwrap();
            let (mut request, mut buffer) = (vec![], [0; 4096]);
            loop {
                let text = String::from_utf8_lossy(&request).to_lowercase();
                let length = text.split("content-length:").nth(1).and_then(|t| t.lines().next()?.trim().parse::<usize>().ok());
                if text.find("\r\n\r\n").is_some_and(|end| request.len() >= end + 4 + length.unwrap_or(0)) {
                    break;
                }
                let read = connection.read(&mut buffer).unwrap();
                request.extend(&buffer[..read]);
            }
            let body = format!(r#"{{"choices":[{{"message":{{"content":"1: {answer}"}}}}]}}"#);
            write!(connection, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    address
}

/// Like the test above. The mouse is on the button for English to German, while the keyboard is set to Persian.
#[test]
#[ignore = "needs a display of its own, a recording and the internet"]
fn the_app_types_a_translation_while_the_button_of_a_pair_is_held() {
    let (Some(speech), Some(data)) = (std::env::var_os("SAY_IT_DOWN_SPEECH"), std::env::var_os("XDG_DATA_HOME")) else {
        return eprintln!("skipped: no recording");
    };
    setxkbmap(&["ir"]);
    let folder = std::path::Path::new(&data).join("say-it-down/Test");
    std::fs::create_dir_all(&folder).unwrap();
    let address = stand_in_service("Größe, سلام.");
    let settings = format!(r#"{{"pairs":[{{"from":"fa","to":"en"}},{{"from":"en","to":"de"}}],"translate_address":"{address}","translate_model":"m"}}"#);
    std::fs::write(folder.join("settings.json"), settings).unwrap();
    std::fs::write(folder.join("place.json"), r#"{"X":5000,"Y":300}"#).unwrap();

    let field = Field::open(std::process::id());
    let mut app = Command::new(env!("CARGO_BIN_EXE_say-it-down")).arg("--test-recording").arg(speech).arg(std::process::id().to_string()).spawn().unwrap();
    let (connection, screen) = x11rb::connect(None).unwrap();
    let screen = &connection.setup().roots[screen];
    let wait = |milliseconds: u64| {
        let start = Instant::now();
        field.read(|| start.elapsed() > Duration::from_millis(milliseconds))
    };
    wait(std::env::var("SAY_IT_DOWN_WAIT").ok().and_then(|s| s.parse().ok()).unwrap_or(4) * 1000);
    // The second one above the lowest, next to the right edge
    let (x, y) = (screen.width_in_pixels as i16 - 40, 300 - 2 * 62);
    connection.xtest_fake_input(MOTION_NOTIFY_EVENT, 0, 0, screen.root, x, y, 0).unwrap().check().unwrap();
    wait(400);
    connection.xtest_fake_input(BUTTON_PRESS_EVENT, 1, 0, screen.root, 0, 0, 0).unwrap().check().unwrap();
    let while_held = wait(8000);
    connection.xtest_fake_input(BUTTON_RELEASE_EVENT, 1, 0, screen.root, 0, 0, 0).unwrap().check().unwrap();
    let text = while_held + &wait(4000);
    app.kill().unwrap();
    app.wait().unwrap();
    setxkbmap(&["us"]);
    eprintln!("typed: {text}");
    assert!(text.starts_with("Größe, سلام. "), "{text}");
    assert_eq!(text.replace("Größe, سلام. ", ""), "", "only translations");
}
