use super::unix::{home, lock, run};
use super::{Area, Press};
use crate::controller::Blocked;
use crate::typist::{Keys, Sent};
use crate::updater;
use crate::voices::Language;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel};
use objc2::{MainThreadMarker, class, msg_send, sel};
use objc2_app_kit::{NSScreen, NSWorkspace};
use objc2_foundation::{NSArray, NSLocale, NSPoint, NSString, ns_string};
use slint::winit_030::winit;
use std::cell::Cell;
use std::ffi::{c_ulong, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const SYSTEM: &str = "your Mac";
/// Control+Option+Space is Apple's shortcut for the next keyboard language.
pub const SHORTCUT: &str = "Control+Shift+Space";
/// Places on the desktop are in points, which are the same size on all screens.
pub const DESKTOP_IN_POINTS: bool = true;
const APP_ID: &str = "io.github.hoseinzadehashraf.SayItDown";

pub fn data_folder() -> PathBuf {
    home().join("Library/Application Support/Say It Down")
}

/// False if the app is already running.
pub fn is_only_one() -> bool {
    lock(&data_folder().join("running.lock"))
}

type Event = *mut c_void;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> Bool;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> Bool;
    fn CGEventCreate(source: *const c_void) -> Event;
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> Event;
    fn CGEventKeyboardSetUnicodeString(event: Event, length: c_ulong, text: *const u16);
    fn CGEventSetFlags(event: Event, flags: u64);
    fn CGEventPost(tap: u32, event: Event);
    fn CGEventPostToPid(process: i32, event: Event);
    fn CGEventGetLocation(event: Event) -> NSPoint;
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    static kTISPropertyInputSourceLanguages: *const c_void;
    fn TISCopyCurrentKeyboardInputSource() -> *const c_void;
    fn TISGetInputSourceProperty(source: *const c_void, key: *const c_void) -> *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: *const c_void);
}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {}

/// The state of the real keyboard and mouse.
const HARDWARE: i32 = 1;

// Language -------------------------------------------------------------------------------------------------------------

/// Call it on the main thread, as the system wants.
pub fn keyboard_language() -> Option<Language> {
    let tag = unsafe {
        let source = TISCopyCurrentKeyboardInputSource();
        if source.is_null() {
            return None;
        }
        // The one that the layout is for comes first
        let languages = TISGetInputSourceProperty(source, kTISPropertyInputSourceLanguages) as *const NSArray<NSString>;
        let first = languages.as_ref().and_then(|l| l.firstObject()).map(|l| l.to_string());
        CFRelease(source);
        first?
    };
    Some(language(&tag))
}

fn language(tag: &str) -> Language {
    let english = NSLocale::localeWithLocaleIdentifier(ns_string!("en"));
    let name = english.localizedStringForLanguageCode(&NSString::from_str(tag.split('-').next().unwrap_or(tag)));
    Language::new(tag, &name.map_or_else(|| tag.to_string(), |n| n.to_string()))
}

pub fn default_language() -> Language {
    keyboard_language().unwrap_or_else(|| language("en"))
}

// Typing ---------------------------------------------------------------------------------------------------------------

pub struct Keyboard {
    only_into: Option<u32>,
    asked: bool,
}

impl Keyboard {
    /// `only_into`: for tests, the one process that gets the text.
    pub fn new(only_into: Option<u32>) -> Keyboard {
        Keyboard { only_into, asked: false }
    }
}

impl Keys for Keyboard {
    fn send(&mut self, character: &str) -> Sent {
        const SHIFT_CONTROL_OPTION_COMMAND: u64 = 0x1E0000;
        unsafe {
            if !AXIsProcessTrusted().as_bool() {
                if !std::mem::replace(&mut self.asked, true) {
                    ask_to_type();
                }
                return Sent::Blocked(Blocked::Permission);
            }
            if CGEventSourceFlagsState(HARDWARE) & SHIFT_CONTROL_OPTION_COMMAND != 0 {
                return Sent::Later;
            }
            let units: Vec<u16> = character.encode_utf16().collect();
            for down in [true, false] {
                let event = CGEventCreateKeyboardEvent(std::ptr::null(), 0, down);
                if event.is_null() {
                    return Sent::Later;
                }
                CGEventKeyboardSetUnicodeString(event, units.len() as c_ulong, units.as_ptr());
                CGEventSetFlags(event, 0);
                match self.only_into {
                    Some(process) => CGEventPostToPid(process as i32, event),
                    None => CGEventPost(0, event),
                }
                CFRelease(event);
            }
        }
        std::thread::sleep(Duration::from_millis(6));
        Sent::Done
    }
}

/// The system shows its own question, once.
fn ask_to_type() {
    unsafe {
        let yes: Retained<AnyObject> = msg_send![class!(NSNumber), numberWithBool: true];
        let options: Retained<AnyObject> = msg_send![class!(NSDictionary), dictionaryWithObject: &*yes, forKey: ns_string!("AXTrustedCheckOptionPrompt")];
        AXIsProcessTrustedWithOptions(Retained::as_ptr(&options) as *const c_void);
    }
}

// The shortcut ---------------------------------------------------------------------------------------------------------

/// Call it on the main thread, which also gets the events.
pub fn watch_shortcut(report: impl Fn(Press) + Send + 'static) {
    use global_hotkey::hotkey::{Code, HotKey, Modifiers};
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
    let manager = GlobalHotKeyManager::new();
    let works = manager.as_ref().is_ok_and(|m| m.register(HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::Space)).is_ok());
    std::mem::forget(manager); // the shortcut ends with it
    report(Press::Works(works));
    let report = std::sync::Mutex::new(report);
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        report.lock().unwrap()(if event.state == HotKeyState::Pressed { Press::Down } else { Press::Up });
    }));
}

// The floating button --------------------------------------------------------------------------------------------------

/// Without an icon in the Dock.
pub fn set_up_event_loop(selector: slint::BackendSelector) -> slint::BackendSelector {
    use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
    let mut builder = winit::event_loop::EventLoop::with_user_event();
    builder.with_activation_policy(ActivationPolicy::Accessory).with_activate_ignoring_other_apps(false);
    selector.with_winit_event_loop_builder(builder)
}

pub fn button_attributes(attributes: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    use winit::platform::macos::WindowAttributesExtMacOS;
    attributes.with_has_shadow(false).with_accepts_first_mouse(true).with_active(false)
}

fn native(window: &winit::window::Window) -> Option<Retained<AnyObject>> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::AppKit(h) => unsafe { msg_send![h.ns_view.as_ptr() as *const AnyObject, window] },
        _ => None,
    }
}

/// A panel can be clicked while another app stays active and keeps the keyboard; a window cannot.
fn panel_class() -> Option<&'static AnyClass> {
    extern "C" fn no(_this: &AnyObject, _selector: Sel) -> Bool {
        Bool::NO
    }
    let mut class = ClassBuilder::new(c"SayItDownPanel", class!(NSPanel))?;
    unsafe {
        class.add_method(sel!(canBecomeKeyWindow), no as extern "C" fn(_, _) -> _);
        class.add_method(sel!(canBecomeMainWindow), no as extern "C" fn(_, _) -> _);
    }
    Some(class.register())
}

pub fn set_up_button(window: &winit::window::Window) {
    const NONACTIVATING_PANEL: usize = 1 << 7;
    const ALL_SPACES_STATIONARY_OVER_FULL_SCREEN: usize = 1 | 1 << 4 | 1 << 8;
    const STATUS_LEVEL: isize = 25;
    let Some(window) = native(window) else { return };
    unsafe {
        if let Some(panel) = panel_class()
            && panel.instance_size() <= window.class().instance_size()
        {
            AnyObject::set_class(&window, panel);
            let style: usize = msg_send![&*window, styleMask];
            let _: () = msg_send![&*window, setStyleMask: style | NONACTIVATING_PANEL];
            // The style only counts for this when a window is made with it
            let prevents_activation = sel!(_setPreventsActivation:);
            if msg_send![&*window, respondsToSelector: prevents_activation] {
                let _: () = msg_send![&*window, _setPreventsActivation: true];
            }
        }
        let _: () = msg_send![&*window, setHidesOnDeactivate: false];
        let _: () = msg_send![&*window, setLevel: STATUS_LEVEL];
        let _: () = msg_send![&*window, setCollectionBehavior: ALL_SPACES_STATIONARY_OVER_FULL_SCREEN];
    }
}

thread_local! {
    static HIT_AREA: Cell<Option<Area>> = const { Cell::new(None) };
}

/// Only this part of the window takes the mouse. The rest is the user's.
pub fn set_hit_area(window: &winit::window::Window, area: Area) {
    HIT_AREA.set(Some(area));
    keep_hit_area(window);
}

/// Here a window takes the mouse everywhere or nowhere: call it often, to follow the mouse.
pub fn keep_hit_area(window: &winit::window::Window) {
    let (Some(area), Some((x, y)), Ok(at)) = (HIT_AREA.get(), cursor(), window.outer_position()) else { return };
    let at = at.to_logical::<f64>(window.scale_factor());
    let (x, y) = (x - at.x as i32, y - at.y as i32);
    let inside = (area.left..area.right).contains(&x) && (area.top..area.bottom).contains(&y);
    if is_mouse_down() != Some(true) {
        let _ = window.set_cursor_hittest(inside);
    }
}

/// It stays above by its level.
pub fn raise(_window: &winit::window::Window) {}

pub fn active_window() -> usize {
    0
}

/// The usable part of the screen nearest to a point. The system counts from the bottom of the first screen.
pub fn work_area(_window: &winit::window::Window, x: i32, y: i32) -> Option<Area> {
    let screens = NSScreen::screens(MainThreadMarker::new()?);
    let height = screens.firstObject()?.frame().size.height;
    let areas = screens.iter().map(|screen| {
        let free = screen.visibleFrame();
        let top = height - free.origin.y - free.size.height;
        Area { left: free.origin.x as i32, top: top as i32, right: (free.origin.x + free.size.width) as i32, bottom: (top + free.size.height) as i32 }
    });
    areas.min_by_key(|a| a.distance(x, y))
}

/// Where the mouse is on the desktop.
pub fn cursor() -> Option<(i32, i32)> {
    unsafe {
        let event = CGEventCreate(std::ptr::null());
        if event.is_null() {
            return None;
        }
        let at = CGEventGetLocation(event);
        CFRelease(event);
        Some((at.x as i32, at.y as i32))
    }
}

/// Whether a mouse button is down, wherever the mouse is.
pub fn is_mouse_down() -> Option<bool> {
    Some(unsafe { CGEventSourceButtonState(HARDWARE, 0) || CGEventSourceButtonState(HARDWARE, 1) })
}

/// False when "Reduce motion" is on in the system's settings.
pub fn is_animated() -> bool {
    !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// The user has said no to the microphone: it would give silence only.
pub fn is_microphone_refused() -> bool {
    const RESTRICTED_OR_DENIED: [isize; 2] = [1, 2];
    let status: isize = unsafe { msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: ns_string!("soun")] };
    RESTRICTED_OR_DENIED.contains(&status)
}

pub fn open_microphone_settings() {
    open("Privacy_Microphone");
}

pub fn open_typing_settings() {
    open("Privacy_Accessibility");
}

fn open(page: &str) {
    let _ = Command::new("open").arg(format!("x-apple.systempreferences:com.apple.preference.security?{page}")).spawn();
}

// Updates of the app ---------------------------------------------------------------------------------------------------

/// The user has to allow the new version to type, so they choose when.
pub const UPDATES_SILENTLY: bool = false;

/// "Say It Down.app", with this program in Contents/MacOS.
fn bundle_of(program: &Path) -> Option<&Path> {
    program.ancestors().nth(3).filter(|b| b.extension().is_some_and(|e| e == "app"))
}

/// Next to the app, so that it can be renamed; the Finder doesn't show it.
fn beside(bundle: &Path, what: &str) -> PathBuf {
    bundle.with_file_name(format!(".Say It Down {what}.app"))
}

pub fn package_of(program: &Path) -> Option<&'static str> {
    bundle_of(program).map(|_| ".dmg")
}

pub fn tidy_after_update(program: &Path) {
    if let Some(bundle) = bundle_of(program) {
        updater::remove(&beside(bundle, "old"));
    }
}

/// Copies the app out of a disk image.
fn unpack(image: &Path, to: &Path) -> std::io::Result<()> {
    let volume = image.with_extension("volume");
    std::fs::create_dir_all(&volume)?;
    run(Command::new("hdiutil").args(["attach", "-quiet", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"]).arg(&volume).arg(image))?;
    let copied = run(Command::new("ditto").arg(volume.join("Say It Down.app")).arg(to));
    if let Err(e) = run(Command::new("hdiutil").args(["detach", "-quiet", "-force"]).arg(&volume)) {
        eprintln!("update: {e}");
    }
    copied
}

pub fn install_app(package: &Path, program: &Path, version: &str) -> std::io::Result<()> {
    let bundle = bundle_of(program).ok_or_else(|| std::io::Error::other("not in an app"))?;
    let (new, old) = (beside(bundle, "new"), beside(bundle, "old"));
    updater::remove(&new);
    let result = unpack(package, &new)
        .and_then(|()| run(Command::new("codesign").args(["--verify", "--strict"]).arg(&new)))
        .and_then(|()| updater::starts(&new.join("Contents/MacOS/say-it-down"), version))
        .and_then(|()| updater::swap(&new, bundle, &old));
    updater::remove(&new);
    result
}

/// Through the system, so that it asks for permissions in the name of the app.
pub fn restart(program: &Path) -> std::io::Result<()> {
    let bundle = bundle_of(program).ok_or_else(|| std::io::Error::other("not in an app"))?;
    run(Command::new("open").arg("-n").arg(bundle).args(["--args", super::RESTARTED]))
}

/// Without an Apple certificate, the Mac takes each version for another app. The list still shows the old one as
/// allowed, which does nothing and keeps the Mac from asking again: take it out.
pub fn new_version_starts() {
    if let Err(e) = run(Command::new("tccutil").args(["reset", "Accessibility", APP_ID])) {
        eprintln!("permissions: {e}");
    }
}

// Starting with the Mac ------------------------------------------------------------------------------------------------

/// A "launch agent" of the user, which System Settings lists under Login Items.
pub struct Startup {
    folder: PathBuf,
}

impl Startup {
    /// `test`: a folder of its own, so that a test does not change the user's.
    pub fn new(test: bool) -> Startup {
        Startup { folder: if test { data_folder().join("Test/LaunchAgents") } else { home().join("Library/LaunchAgents") } }
    }

    fn file(&self) -> PathBuf {
        self.folder.join(format!("{APP_ID}.plist"))
    }

    pub fn is_on(&self) -> bool {
        self.file().exists()
    }

    /// Adds this program to the folder, or corrects its place there if it was moved.
    pub fn refresh(&self, program: &Path) {
        self.set(true, program);
    }

    pub fn set(&self, on: bool, program: &Path) {
        let result = if on {
            std::fs::create_dir_all(&self.folder).and_then(|()| std::fs::write(self.file(), agent(program)))
        } else {
            std::fs::remove_file(self.file())
        };
        if let Err(e) = result {
            eprintln!("startup: {e}");
        }
    }
}

fn agent(program: &Path) -> String {
    let program = program.display().to_string().replace('&', "&amp;").replace('<', "&lt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>{APP_ID}</string>
    <key>ProgramArguments</key><array><string>{program}</string></array>
    <key>RunAtLoad</key><true/>
    <key>ProcessType</key><string>Interactive</string>
</dict>
</plist>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_a_language() {
        let persian = language("fa");
        assert_eq!((persian.tag.as_str(), persian.name.as_str()), ("fa", "Persian"));
        assert!(persian.voice().is_some());
        assert_eq!(language("zh-Hans").name, "Chinese");
    }

    #[test]
    fn takes_a_new_version_out_of_its_disk_image() {
        let folder = tempfile::tempdir().unwrap();
        let write = |app: &Path, content: &str| {
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(app.join("Contents/MacOS/say-it-down"), content).unwrap();
        };
        let (source, bundle) = (folder.path().join("source"), folder.path().join("Applications/Say It Down.app"));
        write(&source.join("Say It Down.app"), "new");
        write(&bundle, "old");
        let program = bundle.join("Contents/MacOS/say-it-down");
        assert_eq!(package_of(&program), Some(".dmg"));
        assert_eq!(package_of(Path::new("/usr/local/bin/say-it-down")), None);

        let image = folder.path().join("say-it-down.dmg");
        run(Command::new("hdiutil").args(["create", "-quiet", "-volname", "Say It Down", "-srcfolder"]).arg(&source).arg(&image)).unwrap();
        unpack(&image, &beside(&bundle, "new")).unwrap();
        updater::swap(&beside(&bundle, "new"), &bundle, &beside(&bundle, "old")).unwrap();
        assert_eq!(std::fs::read_to_string(&program).unwrap(), "new");
        tidy_after_update(&program);
        assert_eq!(std::fs::read_dir(bundle.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn starts_with_the_mac_until_turned_off() {
        let folder = tempfile::tempdir().unwrap();
        let startup = Startup { folder: folder.path().join("LaunchAgents") };
        assert!(!startup.is_on());
        startup.refresh(Path::new("/Applications/A & B.app/Contents/MacOS/say-it-down"));
        assert!(startup.is_on());
        let valid = Command::new("plutil").arg("-lint").arg(startup.file()).status().unwrap();
        assert!(valid.success());
        startup.set(false, Path::new("/x"));
        assert!(!startup.is_on());
    }

    #[test]
    fn knows_where_the_mouse_is() {
        assert!(cursor().is_some());
    }
}
