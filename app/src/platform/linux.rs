//! X11, and Wayland desktops with the "portals" for shortcuts and typing (GNOME, KDE). On Wayland our own window still
//! goes through XWayland, because Wayland lets no window choose its place or stay on top.

use super::unix::{home, lock, run};
use super::{Area, Press};
use crate::controller::Blocked;
use crate::typist::{Keys, Sent};
use crate::updater;
use crate::voices::Language;
use slint::winit_030::winit;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xkb::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use xkeysym::Keysym;

pub const SYSTEM: &str = "your computer";
pub const SHORTCUT: &str = "Ctrl+Alt+Space";
pub const DESKTOP_IN_POINTS: bool = false;
/// The name of our .desktop file, by which the portals know us.
const APP_ID: &str = "io.github.hoseinzadehashraf.SayItDown";

fn xdg(variable: &str, otherwise: &str) -> PathBuf {
    std::env::var_os(variable).filter(|v| !v.is_empty()).map_or_else(|| home().join(otherwise), PathBuf::from)
}

pub fn data_folder() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join("say-it-down")
}

fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

/// False if the app is already running.
pub fn is_only_one() -> bool {
    lock(&xdg("XDG_RUNTIME_DIR", ".cache").join("say-it-down.lock"))
}

// X11 ------------------------------------------------------------------------------------------------------------------

struct X {
    connection: RustConnection,
    root: u32,
}

impl X {
    fn open() -> Option<X> {
        let (connection, screen) = x11rb::connect(None).inspect_err(|e| eprintln!("X11: {e}")).ok()?;
        let root = connection.setup().roots[screen].root;
        connection.xkb_use_extension(1, 0).ok()?.reply().ok()?;
        Some(X { connection, root })
    }

    fn atom(&self, name: &str) -> Option<u32> {
        Some(self.connection.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?.atom)
    }

    fn root_property(&self, name: &str) -> Option<xproto::GetPropertyReply> {
        let atom = self.atom(name)?;
        self.connection.get_property(false, self.root, atom, xproto::AtomEnum::ANY, 0, 1024).ok()?.reply().ok()
    }

    /// The layout in use, such as ("us", "") or ("ir", "ku").
    fn layout(&self) -> Option<(String, String)> {
        let group: u8 = self.connection.xkb_get_state(xkb::ID::USE_CORE_KBD.into()).ok()?.reply().ok()?.group.into();
        let rules = self.root_property("_XKB_RULES_NAMES")?.value;
        let mut parts = rules.split(|b| *b == 0).skip(2).map(|p| String::from_utf8_lossy(p).into_owned());
        let mut pick = || parts.next().unwrap_or_default().split(',').nth(group as usize).unwrap_or("").to_string();
        Some((pick(), pick()))
    }

    /// How the mouse and the modifier keys are.
    fn pointer(&self) -> Option<xproto::QueryPointerReply> {
        self.connection.query_pointer(self.root).ok()?.reply().ok()
    }
}

thread_local! {
    /// For the main thread's questions.
    static SCREEN: RefCell<Option<X>> = RefCell::new(X::open());
}

fn with_x<T>(ask: impl FnOnce(&X) -> Option<T>) -> Option<T> {
    SCREEN.with_borrow(|x| ask(x.as_ref()?))
}

// Language -------------------------------------------------------------------------------------------------------------

/// GNOME's input sources, the current one first, such as ("xkb", "us"). Kept up to date by a thread.
static SOURCES: Mutex<Option<Vec<(String, String)>>> = Mutex::new(None);

const GNOME_SOURCES: &str = "org.gnome.desktop.input-sources";

fn is_gnome() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|d| ["GNOME", "Unity"].contains(&d)))
}

fn gsettings(arguments: &[&str]) -> Option<String> {
    let output = Command::new("gsettings").args(arguments).stderr(Stdio::null()).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Reads "[('xkb', 'ir'), ('ibus', 'mozc-jp')]".
fn parse_sources(text: &str) -> Vec<(String, String)> {
    let parts: Vec<&str> = text.split('\'').skip(1).step_by(2).collect();
    parts.chunks_exact(2).map(|p| (p[0].to_string(), p[1].to_string())).collect()
}

fn follow_gnome_sources() {
    let read = || {
        let recent = parse_sources(&gsettings(&["get", GNOME_SOURCES, "mru-sources"]).unwrap_or_default());
        // Empty until the user first switches
        if recent.is_empty() { parse_sources(&gsettings(&["get", GNOME_SOURCES, "sources"]).unwrap_or_default()) } else { recent }
    };
    *SOURCES.lock().unwrap() = Some(read());
    std::thread::spawn(move || {
        let monitor = Command::new("gsettings").args(["monitor", GNOME_SOURCES]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
        let Ok(mut monitor) = monitor else { return };
        for line in BufReader::new(monitor.stdout.take().unwrap()).lines().map_while(Result::ok) {
            if line.starts_with("mru-sources") || line.starts_with("sources") {
                *SOURCES.lock().unwrap() = Some(read());
            }
        }
    });
}

/// None when the desktop does not say.
pub fn keyboard_language() -> Option<Language> {
    static START: std::sync::Once = std::sync::Once::new();
    START.call_once(|| {
        if is_wayland() && is_gnome() {
            follow_gnome_sources();
        }
    });
    if let Some(sources) = &*SOURCES.lock().unwrap() {
        let (kind, id) = sources.first()?;
        return if kind == "xkb" {
            let (layout, variant) = id.split_once('+').unwrap_or((id, ""));
            Some(language_of_layout(layout, variant))
        } else {
            language_of_engine(id)
        };
    }
    let (layout, variant) = with_x(X::layout)?;
    (!layout.is_empty()).then(|| language_of_layout(&layout, &variant))
}

pub fn default_language() -> Language {
    keyboard_language().unwrap_or_else(|| {
        let locale = std::env::var("LANG").unwrap_or_default();
        let tag = locale.split('.').next().unwrap_or("").replace('_', "-");
        if tag.is_empty() || tag == "C" || tag == "POSIX" { Language::new("en", "English") } else { Language::new(&tag, &tag) }
    })
}

/// Layouts are mostly named after countries.
#[rustfmt::skip]
const LAYOUTS: &[(&str, &str)] = &[
    ("us", "en"), ("gb", "en"), ("au", "en"), ("nz", "en"), ("za", "en"), ("ng", "en"), ("custom", "en"), ("cm", "en"), ("gh", "en"),
    ("ir", "fa"), ("ru", "ru"), ("ua", "uk"), ("es", "es"), ("latam", "es"), ("it", "it"), ("pt", "pt"), ("br", "pt"),
    ("fr", "fr"), ("be", "nl"), ("ca", "fr"), ("ch", "de"), ("de", "de"), ("at", "de"), ("ara", "ar"), ("eg", "ar"), ("iq", "ar"),
    ("ma", "ar"), ("sy", "ar"), ("dz", "ar"), ("il", "he"), ("pk", "ur"), ("in", "hi"), ("bd", "bn"), ("lk", "si"), ("cn", "zh-Hans"),
    ("tw", "zh-Hant"), ("hk", "yue"), ("jp", "ja"), ("kr", "ko"), ("vn", "vi"), ("th", "th"), ("la", "lo"), ("kh", "km"),
    ("mm", "my"), ("id", "id"), ("my", "ms"), ("tr", "tr"), ("az", "az"), ("pl", "pl"), ("cz", "cs"), ("sk", "sk"), ("bg", "bg"),
    ("rs", "sr"), ("me", "sr-Latn"), ("hr", "hr"), ("ba", "bs"), ("si", "sl"), ("mk", "mk"), ("nl", "nl"), ("se", "sv"), ("no", "nb"),
    ("dk", "da"), ("is", "is"), ("hu", "hu"), ("fi", "fi"), ("ee", "et"), ("lt", "lt"), ("lv", "lv"), ("ro", "ro"), ("md", "ro"),
    ("al", "sq"), ("gr", "el"), ("by", "be"), ("ge", "ka"), ("am", "hy"), ("kz", "kk"), ("kg", "ky"), ("uz", "uz"), ("tj", "tg"),
    ("tm", "tk"), ("mn", "mn"), ("et", "am"),
    ("mt", "mt"), ("ie", "en"), ("fo", "fo"), ("np", "ne"), ("mv", "dv"), ("bt", "dz"), ("ke", "sw"), ("tz", "sw"), ("af", "ps"),
];

/// Variants that write another language than their layout.
#[rustfmt::skip]
const VARIANTS: &[(&str, &str, &str)] = &[
    ("ir", "ku", "ku"), ("iq", "ku", "ku"), ("tr", "ku", "ku-Latn"), ("sy", "ku", "ku-Latn"), ("rs", "latin", "sr-Latn"), ("uz", "latin", "uz-Latn"),
    ("us", "rus", "ru"), ("ua", "rstu_ru", "ru"), ("ru", "tt", "tt"), ("ru", "bak", "ba"), ("ru", "sah", "sah"), ("ru", "kom", "kv"),
    ("no", "nynorsk", "nn"), ("ch", "fr", "fr"), ("ca", "eng", "en"), ("ca", "multix", "fr"), ("es", "cat", "ca"), ("es", "ast", "ast"),
    ("in", "ben", "bn"), ("in", "guj", "gu"), ("in", "guru", "pa"), ("in", "jhelum", "pa"), ("in", "kan", "kn"), ("in", "mal", "ml"),
    ("in", "tam", "ta"), ("in", "tel", "te"), ("in", "ori", "or"), ("in", "asm", "as"), ("in", "mar", "mr"), ("in", "urd", "ur"), ("in", "eng", "en"),
    ("lk", "tam", "ta"), ("lk", "us", "en"), ("af", "fa", "fa"), ("af", "uz", "uz-Arab"), ("ge", "ru", "ru"), ("ge", "os", "os"), ("kz", "ruskaz", "ru"),
    ("cn", "tib", "bo"), ("cn", "ug", "ug"), ("gb", "gla", "gd"), ("gb", "pl", "pl"), ("de", "ru", "ru"), ("de", "tr", "tr"), ("se", "rus", "ru"), ("pl", "ru", "ru"),
];

fn language_of_layout(layout: &str, variant: &str) -> Language {
    let special = VARIANTS.iter().find(|(l, v, _)| {
        *l == layout
            && (variant == *v
                || variant.starts_with(&format!("{v}_"))
                || variant.starts_with(&format!("{v}-"))
                || (v.len() >= 3 && layout == "in" && variant.starts_with(v)))
    });
    let tag = special.map(|s| s.2).or_else(|| LAYOUTS.iter().find(|l| l.0 == layout).map(|l| l.1)).unwrap_or(layout);
    Language::new(tag, &format!("The {} keyboard", layout.to_uppercase()))
}

fn language_of_engine(engine: &str) -> Option<Language> {
    // "xkb:us::eng", or a method such as "mozc-jp" or "m17n:fa:isiri"
    let mut parts = engine.split(':');
    match (parts.next()?, parts.next()) {
        ("xkb", Some(layout)) => return Some(language_of_layout(layout, parts.next().unwrap_or(""))),
        ("m17n", Some(tag)) => return Some(Language::new(tag, tag)),
        _ => {}
    }
    const ENGINES: &[(&str, &str)] = &[
        ("mozc", "ja"),
        ("anthy", "ja"),
        ("kkc", "ja"),
        ("skk", "ja"),
        ("hangul", "ko"),
        ("chewing", "zh-Hant"),
        ("bopomofo", "zh-Hant"),
        ("cangjie", "zh-Hant"),
        ("pinyin", "zh-Hans"),
        ("wubi", "zh-Hans"),
        ("rime", "zh-Hans"),
        ("table:jyutping", "yue"),
        ("Unikey", "vi"),
        ("Bamboo", "vi"),
        ("libthai", "th"),
    ];
    ENGINES.iter().find(|e| engine.contains(e.0)).map(|e| Language::new(e.1, engine))
}

// Typing ---------------------------------------------------------------------------------------------------------------

/// The keys of the shortcut are down. On Wayland text would become shortcuts, and on X11 it would come to us.
static SHORTCUT_HELD: AtomicBool = AtomicBool::new(false);
/// When that last changed. Wayland does not tell which keys are down, and the user may let them go one by one.
static SHORTCUT_CHANGED: Mutex<Option<Instant>> = Mutex::new(None);
const LETTING_GO: Duration = Duration::from_millis(400);
/// The user clicked "Settings": ask the desktop again.
static ASK_AGAIN: AtomicBool = AtomicBool::new(false);

pub enum Keyboard {
    X11(XKeyboard),
    Wayland(Box<PortalKeyboard>),
    None,
}

impl Keyboard {
    /// `only_into`: for tests, the one process that may be typed into. Only known on X11.
    pub fn new(only_into: Option<u32>) -> Keyboard {
        if is_wayland() && only_into.is_none() {
            return Keyboard::Wayland(Box::new(PortalKeyboard { session: None, refused: false }));
        }
        X::open().map_or(Keyboard::None, |x| Keyboard::X11(XKeyboard { x, only_into, borrowed: HashMap::new() }))
    }
}

impl Keys for Keyboard {
    fn send(&mut self, character: &str) -> Sent {
        match self {
            Keyboard::X11(keyboard) => keyboard.send(character).unwrap_or_else(|e| {
                eprintln!("typing: {e}");
                Sent::Later
            }),
            Keyboard::Wayland(keyboard) => keyboard.send(character),
            Keyboard::None => Sent::Blocked(Blocked::Permission),
        }
    }

    fn pause(&mut self) {
        if let Keyboard::X11(keyboard) = self {
            let _ = keyboard.give_back();
        }
    }
}

type Failure = Box<dyn std::error::Error>;

pub struct XKeyboard {
    x: X,
    only_into: Option<u32>,
    /// Keys that the layout leaves unused, given to characters it does not have.
    borrowed: HashMap<char, u8>,
}

impl XKeyboard {
    fn send(&mut self, character: &str) -> Result<Sent, Failure> {
        let Some(c) = character.chars().next() else { return Ok(Sent::Done) };
        if let Some(only) = self.only_into
            && self.active_process()? != Some(only)
        {
            return Ok(Sent::Later);
        }
        // Everything but the locks
        let modifiers = xproto::KeyButMask::SHIFT | xproto::KeyButMask::CONTROL | xproto::KeyButMask::MOD1 | xproto::KeyButMask::MOD4;
        if SHORTCUT_HELD.load(SeqCst) || self.x.pointer().is_some_and(|p| p.mask.intersects(modifiers)) {
            return Ok(Sent::Later);
        }

        let connection = &self.x.connection;
        let (first, last) = (connection.setup().min_keycode, connection.setup().max_keycode);
        let map = connection.get_keyboard_mapping(first, last - first + 1)?.reply()?;
        let per_key = map.keysyms_per_keycode as usize;
        let state = connection.xkb_get_state(xkb::ID::USE_CORE_KBD.into())?.reply()?;
        let caps_lock = state.mods.contains(xproto::ModMask::LOCK);
        let group = u8::from(state.group) as usize;
        let is = |keysym: u32| Keysym::new(keysym).key_char() == Some(c);

        // The first two groups come first in the core map: plain and Shift of each. Caps Lock changes what letters give.
        let on_layout = (group < 2 && !(caps_lock && c.is_alphabetic()))
            .then(|| {
                map.keysyms.chunks(per_key).enumerate().find_map(|(key, symbols)| {
                    let shift = (0..2).find(|level| symbols.get(group * 2 + level).is_some_and(|s| is(*s)))?;
                    // A key with one symbol gives capitals with Shift
                    Some((first + key as u8, shift == 1))
                })
            })
            .flatten();
        let (key, shift) = match on_layout {
            Some(found) => found,
            None => (self.borrow_key(c, &map, first)?, false),
        };

        const SHIFT_LEFT: u32 = 0xFFE1;
        let shift_key = map.keysyms.chunks(per_key).position(|s| s.contains(&SHIFT_LEFT)).map(|k| first + k as u8);
        let connection = &self.x.connection;
        let event = |kind: u8, key: u8| connection.xtest_fake_input(kind, key, 0, self.x.root, 0, 0, 0).map(drop);
        if let Some(shift_key) = shift_key.filter(|_| shift) {
            event(xproto::KEY_PRESS_EVENT, shift_key)?;
        }
        event(xproto::KEY_PRESS_EVENT, key)?;
        event(xproto::KEY_RELEASE_EVENT, key)?;
        if let Some(shift_key) = shift_key.filter(|_| shift) {
            event(xproto::KEY_RELEASE_EVENT, shift_key)?;
        }
        connection.get_input_focus()?.reply()?; // the server has done all of it
        std::thread::sleep(Duration::from_millis(4));
        Ok(Sent::Done)
    }

    fn active_process(&self) -> Result<Option<u32>, Failure> {
        let focus = self.x.connection.get_input_focus()?.reply()?.focus;
        let pid = self.x.atom("_NET_WM_PID").unwrap_or(0);
        let mut window = focus;
        // The focus can be a control inside the window that says whose it is
        while window > 1 && window != self.x.root {
            let property = self.x.connection.get_property(false, window, pid, xproto::AtomEnum::CARDINAL, 0, 1)?.reply()?;
            if let Some(process) = property.value32().and_then(|mut v| v.next()) {
                return Ok(Some(process));
            }
            window = self.x.connection.query_tree(window)?.reply()?.parent;
        }
        Ok(None)
    }

    fn borrow_key(&mut self, c: char, map: &xproto::GetKeyboardMappingReply, first: u8) -> Result<u8, Failure> {
        if let Some(key) = self.borrowed.get(&c) {
            return Ok(*key);
        }
        let per_key = map.keysyms_per_keycode as usize;
        let mut unused = map.keysyms.chunks(per_key).enumerate().filter(|(_, s)| s.iter().all(|s| *s == 0)).map(|(k, _)| first + k as u8);
        let Some(key) = unused.next() else {
            // All are taken: use them anew, once the app has read what was typed
            std::thread::sleep(Duration::from_millis(100));
            let reused = *self.borrowed.values().next().ok_or("the keyboard has no unused key")?;
            self.borrowed.retain(|_, key| *key != reused);
            self.assign(reused, Keysym::from_char(c).raw(), per_key)?;
            self.borrowed.insert(c, reused);
            return Ok(reused);
        };
        self.assign(key, Keysym::from_char(c).raw(), per_key)?;
        self.borrowed.insert(c, key);
        Ok(key)
    }

    fn assign(&self, key: u8, keysym: u32, per_key: usize) -> Result<(), Failure> {
        self.x.connection.change_keyboard_mapping(1, key, per_key as u8, &vec![keysym; per_key])?.check()?;
        std::thread::sleep(Duration::from_millis(30)); // apps read the new map
        Ok(())
    }

    fn give_back(&mut self) -> Result<(), Failure> {
        if self.borrowed.is_empty() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(150)); // an app may only now look up what the last keys mean
        for (_, key) in std::mem::take(&mut self.borrowed) {
            self.x.connection.change_keyboard_mapping(1, key, 1, &[0])?.check()?;
        }
        Ok(())
    }
}

use ashpd::desktop::PersistMode;
use ashpd::desktop::remote_desktop::{DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions};

pub struct PortalKeyboard {
    session: Option<(RemoteDesktop, ashpd::desktop::Session<RemoteDesktop>)>,
    refused: bool,
}

impl PortalKeyboard {
    fn send(&mut self, character: &str) -> Sent {
        if ASK_AGAIN.swap(false, SeqCst) {
            self.refused = false;
        }
        if self.refused {
            return Sent::Blocked(Blocked::Permission);
        }
        let just_up = SHORTCUT_CHANGED.lock().unwrap().is_some_and(|t| t.elapsed() < LETTING_GO);
        if SHORTCUT_HELD.load(SeqCst) || just_up {
            return Sent::Later;
        }
        if self.session.is_none() {
            match pollster::block_on(Self::ask()) {
                Ok(session) => self.session = Some(session),
                Err(e) => {
                    eprintln!("typing: {e}");
                    self.refused = true;
                    return Sent::Blocked(Blocked::Permission);
                }
            }
        }
        let (portal, session) = self.session.as_ref().unwrap();
        let typed = pollster::block_on(async {
            for c in character.chars() {
                let keysym = Keysym::from_char(c).raw() as i32;
                portal.notify_keyboard_keysym(session, keysym, KeyState::Pressed, Default::default()).await?;
                portal.notify_keyboard_keysym(session, keysym, KeyState::Released, Default::default()).await?;
            }
            Ok::<(), ashpd::Error>(())
        });
        if let Err(e) = typed {
            eprintln!("typing: {e}");
            self.session = None; // it ends when the screen is locked or the user stops it
            return Sent::Later;
        }
        std::thread::sleep(Duration::from_millis(4));
        Sent::Done
    }

    /// The desktop asks the user the first time, and gives a token to not ask again.
    async fn ask() -> ashpd::Result<(RemoteDesktop, ashpd::desktop::Session<RemoteDesktop>)> {
        introduce().await;
        let token_file = data_folder().join("typing-permission");
        let token = std::fs::read_to_string(&token_file).ok();
        let portal = RemoteDesktop::new().await?;
        let session = portal.create_session(Default::default()).await?;
        let options = SelectDevicesOptions::default()
            .set_devices(DeviceType::KEYBOARD)
            .set_persist_mode(PersistMode::ExplicitlyRevoked)
            .set_restore_token(token.as_deref());
        portal.select_devices(&session, options).await?;
        let answer = portal.start(&session, None, Default::default()).await?.response()?;
        if let Some(token) = answer.restore_token() {
            let _ = std::fs::create_dir_all(data_folder());
            let _ = std::fs::write(token_file, token);
        }
        Ok((portal, session))
    }
}

/// Tells the portals who we are, which they look up in our .desktop file. Older ones manage without.
async fn introduce() {
    static KNOWN: AtomicBool = AtomicBool::new(false);
    if !KNOWN.swap(true, SeqCst)
        && let Ok(id) = ashpd::AppID::try_from(APP_ID)
        && let Err(e) = ashpd::register_host_app(id).await
    {
        eprintln!("portal: {e}");
    }
}

// The shortcut ---------------------------------------------------------------------------------------------------------

pub fn watch_shortcut(report: impl Fn(Press) + Send + 'static) {
    let run = move || {
        let result = if is_wayland() { pollster::block_on(watch_portal(&report)) } else { watch_x11(&report) };
        if let Err(e) = result {
            eprintln!("shortcut: {e}");
            report(Press::Works(false));
        }
    };
    std::thread::Builder::new().name("shortcut".into()).spawn(run).expect("a thread for the shortcut");
}

fn watch_x11(report: &impl Fn(Press)) -> Result<(), Failure> {
    let x = X::open().ok_or("no X11 display")?;
    let connection = &x.connection;
    // Else a held key looks as if it were released again and again
    let repeat = xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT;
    connection
        .xkb_per_client_flags(xkb::ID::USE_CORE_KBD.into(), repeat, repeat, xkb::BoolCtrl::default(), xkb::BoolCtrl::default(), xkb::BoolCtrl::default())?
        .reply()?;

    const SPACE: u32 = 0x20;
    let (first, last) = (connection.setup().min_keycode, connection.setup().max_keycode);
    let map = connection.get_keyboard_mapping(first, last - first + 1)?.reply()?;
    let space = map.keysyms.chunks(map.keysyms_per_keycode as usize).position(|s| s.contains(&SPACE)).ok_or("no Space key")? as u8 + first;
    let keys = xproto::ModMask::CONTROL | xproto::ModMask::M1;
    let (caps_lock, number_lock) = (xproto::ModMask::LOCK, xproto::ModMask::M2);
    let locks = [xproto::ModMask::from(0u16), caps_lock, number_lock, caps_lock | number_lock];
    let grabs = locks.map(|l| connection.grab_key(false, x.root, keys | l, space, xproto::GrabMode::ASYNC, xproto::GrabMode::ASYNC));
    let works = grabs.into_iter().all(|g| g.is_ok_and(|g| g.check().is_ok()));
    report(Press::Works(works));
    if !works {
        return Ok(());
    }
    let mut held = false;
    loop {
        match connection.wait_for_event()? {
            // Space goes on repeating when Ctrl or Alt is let go first
            x11rb::protocol::Event::KeyPress(e) if e.detail == space && !held && e.state.contains(xproto::KeyButMask::CONTROL | xproto::KeyButMask::MOD1) => {
                held = true;
                SHORTCUT_HELD.store(true, SeqCst);
                report(Press::Down);
            }
            // Until Space is up, every key comes to us: Ctrl and Alt too
            x11rb::protocol::Event::KeyRelease(e) => {
                if std::mem::take(&mut held) {
                    report(Press::Up);
                }
                if e.detail == space {
                    SHORTCUT_HELD.store(false, SeqCst);
                }
            }
            _ => {}
        }
    }
}

async fn watch_portal(report: &impl Fn(Press)) -> Result<(), Failure> {
    use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
    use futures_util::{StreamExt, stream::select};
    introduce().await;
    let portal = GlobalShortcuts::new().await?;
    let session = portal.create_session(Default::default()).await?;
    let shortcut = NewShortcut::new("talk", "Dictate").preferred_trigger("CTRL+ALT+space");
    let bound = portal.bind_shortcuts(&session, &[shortcut], None, Default::default()).await?.response()?;
    report(Press::Works(!bound.shortcuts().is_empty()));
    let down = portal.receive_activated().await?.map(|_| true);
    let up = portal.receive_deactivated().await?.map(|_| false);
    let mut changes = std::pin::pin!(select(down, up));
    while let Some(down) = changes.next().await {
        SHORTCUT_HELD.store(down, SeqCst);
        *SHORTCUT_CHANGED.lock().unwrap() = Some(Instant::now());
        report(if down { Press::Down } else { Press::Up });
    }
    Err("the desktop ended the shortcut".into())
}

// The floating button --------------------------------------------------------------------------------------------------

pub fn set_up_event_loop(selector: slint::BackendSelector) -> slint::BackendSelector {
    use winit::platform::x11::EventLoopBuilderExtX11;
    if std::env::var_os("DISPLAY").is_none() {
        return selector;
    }
    let mut builder = winit::event_loop::EventLoop::with_user_event();
    builder.with_x11();
    selector.with_winit_event_loop_builder(builder)
}

/// The window manager leaves the window alone: it keeps its place, stays on top and never gets the keyboard.
pub fn button_attributes(attributes: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    use winit::platform::x11::{WindowAttributesExtX11, WindowType};
    attributes.with_override_redirect(true).with_x11_window_type(vec![WindowType::Utility]).with_active(false)
}

pub fn set_up_button(_window: &winit::window::Window) {}

fn id_of(window: &winit::window::Window) -> Option<u32> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(h) => Some(h.window as u32),
        RawWindowHandle::Xcb(h) => Some(h.window.get()),
        _ => None,
    }
}

/// Only these parts of the window, in its own pixels, take the mouse. The rest is the user's.
pub fn set_hit_area(window: &winit::window::Window, areas: &[Area]) {
    with_x(|x| {
        x.connection.extension_information(shape::X11_EXTENSION_NAME).ok()??;
        let part = |area: &Area| xproto::Rectangle {
            x: area.left as i16,
            y: area.top as i16,
            width: (area.right - area.left).max(1) as u16,
            height: (area.bottom - area.top).max(1) as u16,
        };
        let parts: Vec<_> = areas.iter().map(part).collect();
        x.connection.shape_rectangles(shape::SO::SET, shape::SK::INPUT, xproto::ClipOrdering::UNSORTED, id_of(window)?, 0, 0, &parts).ok()?;
        x.connection.flush().ok()
    });
}

pub fn keep_hit_area(_window: &winit::window::Window) {}

/// Other always-on-top windows can cover us: call it when the active window has changed.
pub fn raise(window: &winit::window::Window) {
    with_x(|x| {
        let above = xproto::ConfigureWindowAux::new().stack_mode(xproto::StackMode::ABOVE);
        x.connection.configure_window(id_of(window)?, &above).ok()?;
        x.connection.flush().ok()
    });
}

/// Something that differs when another window becomes the active one.
pub fn active_window() -> usize {
    with_x(|x| x.root_property("_NET_ACTIVE_WINDOW")?.value32()?.next()).unwrap_or(0) as usize
}

/// The usable part of the screen nearest to a point.
pub fn work_area(window: &winit::window::Window, x: i32, y: i32) -> Option<Area> {
    let screens = window.available_monitors().map(|m| {
        let (at, size) = (m.position(), m.size());
        Area { left: at.x, top: at.y, right: at.x + size.width as i32, bottom: at.y + size.height as i32 }
    });
    let screen = screens.min_by_key(|a| a.distance(x, y))?;
    // What the panels leave free
    let free = with_x(|x| {
        let area: Vec<u32> = x.root_property("_NET_WORKAREA")?.value32()?.take(4).collect();
        let [left, top, width, height] = area[..] else { return None };
        Some(Area { left: left as i32, top: top as i32, right: (left + width) as i32, bottom: (top + height) as i32 })
    });
    let both =
        free.map(|f| Area { left: screen.left.max(f.left), top: screen.top.max(f.top), right: screen.right.min(f.right), bottom: screen.bottom.min(f.bottom) });
    Some(both.filter(|b| b.right - b.left > 200 && b.bottom - b.top > 200).unwrap_or(screen))
}

/// Where the mouse is on the desktop.
pub fn cursor() -> Option<(i32, i32)> {
    with_x(X::pointer).map(|p| (p.root_x as i32, p.root_y as i32))
}

/// Whether a mouse button is down, if the desktop says it.
pub fn is_mouse_down() -> Option<bool> {
    let buttons = xproto::KeyButMask::BUTTON1 | xproto::KeyButMask::BUTTON3;
    with_x(X::pointer).filter(|_| !is_wayland()).map(|p| p.mask.intersects(buttons))
}

/// False when animations are off in the desktop's settings.
pub fn is_animated() -> bool {
    static ANIMATED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ANIMATED.get_or_init(|| gsettings(&["get", "org.gnome.desktop.interface", "enable-animations"]).is_none_or(|v| v != "false"))
}

pub fn is_microphone_refused() -> bool {
    false
}

pub fn open_microphone_settings() {
    let _ = Command::new(if is_gnome() { "gnome-control-center" } else { "pavucontrol" }).args(is_gnome().then_some("sound")).spawn();
}

pub fn open_typing_settings() {
    ASK_AGAIN.store(true, SeqCst);
}

// Updates of the app ---------------------------------------------------------------------------------------------------

/// The system asks for the password.
pub const UPDATES_SILENTLY: bool = false;

/// The kind of package that brought this program. None if it was put there in another way.
pub fn package_of(program: &Path) -> Option<&'static str> {
    let owns = |manager: &str, question: &str| run(Command::new(manager).arg(question).arg(program)).is_ok();
    if owns("dpkg-query", "-S") {
        Some(".deb")
    } else if owns("rpm", "-qf") {
        Some(".rpm")
    } else {
        None
    }
}

pub fn tidy_after_update(_program: &Path) {}

pub fn install_app(package: &Path, program: &Path, version: &str) -> std::io::Result<()> {
    let manager = if package.extension().is_some_and(|e| e == "deb") { "apt-get" } else { "dnf" };
    run(Command::new("pkexec").args([manager, "install", "-y"]).arg(package))?;
    updater::starts(program, version)
}

/// In the place of this process, so that the desktop still knows it as the one it started.
pub fn restart(program: &Path) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    Err(Command::new(program).arg(super::RESTARTED).exec())
}

/// The rights that the user gave stay.
pub fn new_version_starts() {}

// Starting with the desktop --------------------------------------------------------------------------------------------

/// The desktop's "autostart" folder.
pub struct Startup {
    folder: PathBuf,
    applications: PathBuf,
}

fn entry(program: &Path) -> String {
    let program = program.display().to_string().replace('\\', r"\\").replace('"', "\\\"");
    format!(
        "[Desktop Entry]\nType=Application\nName=Say It Down\nComment=Types what you say\nExec=\"{program}\"\nIcon=say-it-down\nCategories=Utility;Accessibility;\n"
    )
}

impl Startup {
    /// `test`: a folder of its own, so that a test does not change the user's.
    pub fn new(test: bool) -> Startup {
        if test {
            let folder = data_folder().join("Test");
            return Startup { folder: folder.join("autostart"), applications: folder.join("applications") };
        }
        Startup { folder: xdg("XDG_CONFIG_HOME", ".config").join("autostart"), applications: xdg("XDG_DATA_HOME", ".local/share").join("applications") }
    }

    fn file(&self) -> PathBuf {
        self.folder.join(format!("{APP_ID}.desktop"))
    }

    pub fn is_on(&self) -> bool {
        // Desktops switch an entry off with a line in it
        std::fs::read_to_string(self.file()).is_ok_and(|t| !t.contains("Hidden=true") && !t.contains("X-GNOME-Autostart-enabled=false"))
    }

    /// Adds this program to the folder, or corrects its place there if it was moved.
    pub fn refresh(&self, program: &Path) {
        if !self.file().exists() || self.is_on() {
            self.set(true, program);
        }
    }

    pub fn set(&self, on: bool, program: &Path) {
        let write = |path: PathBuf| std::fs::create_dir_all(path.parent().unwrap()).and_then(|()| std::fs::write(path, entry(program)));
        // The portals and the application menu look for us here
        let listed = write(self.applications.join(format!("{APP_ID}.desktop")));
        let started = if on { write(self.file()) } else { std::fs::remove_file(self.file()) };
        for problem in [listed.err(), started.err().filter(|_| on)].into_iter().flatten() {
            eprintln!("startup: {problem}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_language_of_a_layout() {
        for (layout, variant, tag) in [
            ("us", "", "en"),
            ("us", "intl", "en"),
            ("ir", "", "fa"),
            ("ir", "pes_keypad", "fa"),
            ("ir", "ku", "ku"),
            ("de", "nodeadkeys", "de"),
            ("in", "tam_tamilnet", "ta"),
            ("in", "", "hi"),
            ("rs", "latin", "sr-Latn"),
            ("rs", "", "sr"),
            ("ch", "fr", "fr"),
        ] {
            assert_eq!(language_of_layout(layout, variant).tag, tag, "{layout} {variant}");
        }
        assert!(language_of_layout("ir", "").voice().is_some_and(|v| v.name == "Persian"));
        assert_eq!(language_of_engine("mozc-jp").unwrap().tag, "ja");
        assert_eq!(language_of_engine("xkb:ir::per").unwrap().tag, "fa");
    }

    #[test]
    fn reads_gnome_input_sources() {
        assert_eq!(parse_sources("[('xkb', 'ir'), ('ibus', 'mozc-jp')]"), [("xkb".into(), "ir".into()), ("ibus".into(), "mozc-jp".into())]);
        assert!(parse_sources("@a(ss) []").is_empty());
    }

    #[test]
    fn starts_with_the_desktop_until_turned_off_here_or_there() {
        let folder = tempfile::tempdir().unwrap();
        let startup = Startup { folder: folder.path().join("autostart"), applications: folder.path().join("applications") };
        assert!(!startup.is_on());
        startup.refresh(Path::new("/opt/a b/say-it-down"));
        assert!(startup.is_on());
        assert!(std::fs::read_to_string(startup.file()).unwrap().contains("Exec=\"/opt/a b/say-it-down\"\n"));
        std::fs::write(startup.file(), entry(Path::new("/x")) + "X-GNOME-Autostart-enabled=false\n").unwrap();
        startup.refresh(Path::new("/moved"));
        assert!(!startup.is_on());
        startup.set(true, Path::new("/moved"));
        assert!(startup.is_on());
        startup.set(false, Path::new("/moved"));
        assert!(!startup.is_on());
        assert!(folder.path().join("applications").join(format!("{APP_ID}.desktop")).exists());
    }
}
