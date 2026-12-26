use super::{Area, LocalTime, Press};
use crate::controller::Blocked;
use crate::typist::{Keys, Sent};
use crate::updater;
use crate::voices::Language;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Globalization::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const SYSTEM: &str = "Windows";
pub const SHORTCUT: &str = "Ctrl+Alt+Space";
pub const DESKTOP_IN_POINTS: bool = false;

pub fn data_folder() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Say It Down")
}

/// The user may have moved it, such as into OneDrive.
pub fn documents_folder() -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath};
    unsafe {
        let mut path = null_mut();
        let found = SHGetKnownFolderPath(&FOLDERID_Documents, 0, null_mut(), &mut path) >= 0 && !path.is_null();
        let folder = found.then(|| {
            let length = (0..).take_while(|&i| *path.add(i) != 0).count();
            PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(path, length)))
        });
        windows_sys::Win32::System::Com::CoTaskMemFree(path as *const _);
        folder.unwrap_or_else(|| PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Documents"))
    }
}

pub fn local_time() -> LocalTime {
    let mut time = unsafe { std::mem::zeroed::<SYSTEMTIME>() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut time) };
    LocalTime {
        year: time.wYear.into(),
        month: time.wMonth.into(),
        day: time.wDay.into(),
        hour: time.wHour.into(),
        minute: time.wMinute.into(),
        second: time.wSecond.into(),
    }
}

/// False if the app is already running.
pub fn is_only_one() -> bool {
    unsafe {
        let mutex = CreateMutexW(null(), 1, wide("SayItDown.OnlyOne").as_ptr());
        // Ours is never closed: Windows does that when the app ends
        let is_only_one = GetLastError() != ERROR_ALREADY_EXISTS;
        if !is_only_one && !mutex.is_null() {
            CloseHandle(mutex); // or it would exist until we end too
        }
        is_only_one
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

// The window that has the keyboard -------------------------------------------------------------------------------------

fn class_of(window: HWND) -> String {
    let mut name = [0u16; 64];
    let length = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..length.max(0) as usize])
}

/// A console window reports the layout of the program inside it, which is not the one its keys use.
fn is_console(window: HWND) -> bool {
    class_of(window) == "ConsoleWindowClass"
}

/// The control that has the keyboard in the active window, or the window itself.
fn focus_in(window: HWND) -> HWND {
    unsafe {
        let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..std::mem::zeroed() };
        let thread = GetWindowThreadProcessId(window, null_mut());
        if GetGUIThreadInfo(thread, &mut info) != 0 && !info.hwndFocus.is_null() { info.hwndFocus } else { window }
    }
}

/// The layout of the window's keyboard. The focused control can belong to another thread than its window (Store apps,
/// browsers).
fn layout_of(window: HWND) -> HKL {
    unsafe { GetKeyboardLayout(GetWindowThreadProcessId(focus_in(window), null_mut())) }
}

fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, &mut process) };
    process
}

/// None when the active window does not say, as some consoles don't, or when it is one of ours.
pub fn keyboard_language() -> Option<Language> {
    let window = unsafe { GetForegroundWindow() };
    if window.is_null() || is_console(window) || process_of(window) == std::process::id() {
        return None;
    }
    language_of(layout_of(window))
}

pub fn default_language() -> Language {
    keyboard_language().or_else(|| language_of(unsafe { GetKeyboardLayout(0) })).unwrap_or(Language::new("en-US", "English"))
}

/// The low word of a keyboard layout handle is its language.
fn language_of(layout: HKL) -> Option<Language> {
    let id = (layout as usize & 0xFFFF) as u32;
    let mut tag = [0u16; 85];
    let length = unsafe { LCIDToLocaleName(id, tag.as_mut_ptr(), tag.len() as i32, 0) };
    if id == 0 || length <= 1 {
        return None; // a language Windows knows by name only
    }
    let mut name = [0u16; 128];
    let named = unsafe { GetLocaleInfoEx(tag.as_ptr(), LOCALE_SENGLISHLANGUAGENAME, name.as_mut_ptr(), name.len() as i32) };
    let text = |buffer: &[u16], length: i32| String::from_utf16_lossy(&buffer[..(length - 1).max(0) as usize]);
    Some(Language { tag: text(&tag, length), name: text(&name, named) })
}

// Typing ---------------------------------------------------------------------------------------------------------------

/// The extra information of the key events that we send, to tell them from the user's.
const MARK: usize = 0x534944;

/// The text control of Notepad in Windows 11. It reads Persian keys on a slower path of its own and drops some at any
/// speed, but takes every character that is sent to it as a message.
const NOTEPAD_TEXT: &str = "RichEditD2DPT";

/// Languages whose keyboards compose text from several keys: a key press is not a character there.
const COMPOSING: [&str; 17] = ["zh", "ja", "ko", "vi", "am", "ti", "hi", "mr", "bn", "gu", "pa", "ta", "te", "kn", "ml", "or", "as"];

pub struct Keyboard {
    only_into: Option<u32>,
    elevated: bool,
    /// The last process looked at, and whether it is elevated.
    checked: (u32, bool),
    /// Windows' timer is made exact while typing: each pause lasts 16 ms otherwise.
    exact: bool,
}

impl Keyboard {
    /// `only_into`: for tests, the one process that may be typed into, so that a test never writes in the user's windows.
    pub fn new(only_into: Option<u32>) -> Keyboard {
        Keyboard { only_into, elevated: is_elevated(unsafe { GetCurrentProcess() }), checked: (0, false), exact: false }
    }

    /// Windows drops the keystrokes we send to an app that runs as administrator when we don't.
    fn may_not_type(&mut self, window: HWND) -> bool {
        let process = process_of(window);
        if let Some(only) = self.only_into {
            return process != only;
        }
        if !self.elevated && process != self.checked.0 {
            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process) };
            self.checked = (process, !handle.is_null() && is_elevated(handle));
            if !handle.is_null() {
                unsafe { CloseHandle(handle) };
            }
        }
        !self.elevated && self.checked.1
    }
}

impl Keys for Keyboard {
    fn send(&mut self, character: &str) -> Sent {
        let window = unsafe { GetForegroundWindow() };
        if self.may_not_type(window) {
            return Sent::Blocked(Blocked::Administrator);
        }
        if [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].into_iter().any(is_down) {
            return Sent::Later;
        }
        if !self.exact {
            self.exact = unsafe { timeBeginPeriod(1) } == 0;
        }

        let focus = focus_in(window);
        if class_of(focus) == NOTEPAD_TEXT {
            for unit in character.encode_utf16() {
                unsafe { PostMessageW(focus, WM_CHAR, unit as usize, 1) };
            }
            return Sent::Done;
        }

        let layout = if is_console(window) { null_mut() } else { layout_of(window) };
        let caps_lock = unsafe { GetKeyState(VK_CAPITAL as i32) } & 1 != 0;
        for (i, step) in keystroke(character, layout, caps_lock).iter().enumerate() {
            let sent = unsafe { SendInput(step.len() as u32, step.as_ptr(), size_of::<INPUT>() as i32) };
            // Nothing is typed while the screen is locked, for one: the text goes on waiting. But a character that has
            // begun is finished, so that Shift is always released.
            if sent == 0 && i == 0 {
                return Sent::Later;
            }
            wait_until_read(focus);
        }
        Sent::Done
    }

    fn pause(&mut self) {
        if std::mem::take(&mut self.exact) {
            unsafe { timeEndPeriod(1) };
        }
    }
}

/// A window answers a message only when it comes back for the next one, so it has dealt with what it took before. It
/// answers before it takes waiting keys: the first answer can come before our key was read, the later ones not.
fn wait_until_read(window: HWND) {
    for _ in 0..3 {
        let mut result = 0;
        unsafe { SendMessageTimeoutW(window, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 500, &mut result) };
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The key events that type one character, in steps that the app must each read before the next: it may look at Shift
/// only when it gets to the key. Where the layout has a key for the character, that key is pressed, as on a real
/// keyboard. Otherwise, or when `layout` is not known (null), Windows is given the character itself.
fn keystroke(character: &str, layout: HKL, caps_lock: bool) -> Vec<Vec<INPUT>> {
    let units: Vec<u16> = character.encode_utf16().collect();
    if let [unit] = units[..]
        && let Some((key, shift)) = key_for(unit, layout, caps_lock)
    {
        let scan = unsafe { MapVirtualKeyExW(key as u32, MAPVK_VK_TO_VSC, layout) } as u16;
        let press = vec![event(key, scan, 0), event(key, scan, KEYEVENTF_KEYUP)];
        return if shift { vec![vec![event(VK_SHIFT, 0x2A, 0)], press, vec![event(VK_SHIFT, 0x2A, KEYEVENTF_KEYUP)]] } else { vec![press] };
    }
    vec![units.iter().flat_map(|u| [event(0, *u, KEYEVENTF_UNICODE), event(0, *u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)]).collect()]
}

fn key_for(unit: u16, layout: HKL, caps_lock: bool) -> Option<(u16, bool)> {
    let language = language_of(layout)?;
    if COMPOSING.contains(&language.primary()) {
        return None;
    }
    // Caps Lock changes what the letter keys give, by rules of each layout
    let character = char::from_u32(unit as u32)?;
    if caps_lock && (character.is_uppercase() || character.is_lowercase()) {
        return None;
    }
    let found = unsafe { VkKeyScanExW(unit, layout) };
    let (key, modifiers) = (found as u16 & 0xFF, found >> 8);
    if found == -1 || !(0..=1).contains(&modifiers) {
        return None; // no key, or one with AltGr
    }
    let dead_key = unsafe { MapVirtualKeyExW(key as u32, MAPVK_VK_TO_CHAR, layout) } & 0x8000_0000 != 0;
    (!dead_key).then_some((key, modifiers == 1))
}

fn event(key: u16, scan: u16, flags: u32) -> INPUT {
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: MARK } } }
}

fn is_elevated(process: HANDLE) -> bool {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return true; // more privileged than we may ask about
        }
        let (mut elevation, mut length) = (TOKEN_ELEVATION { TokenIsElevated: 0 }, 0);
        let known = GetTokenInformation(token, TokenElevation, &mut elevation as *mut _ as *mut _, size_of::<TOKEN_ELEVATION>() as u32, &mut length);
        CloseHandle(token);
        known != 0 && elevation.TokenIsElevated != 0
    }
}

// The shortcut ---------------------------------------------------------------------------------------------------------

fn is_down(key: u16) -> bool {
    unsafe { GetAsyncKeyState(key as i32) < 0 }
}

/// Whether a mouse button is down, wherever the mouse is.
pub fn is_mouse_down() -> Option<bool> {
    Some(is_down(VK_LBUTTON) || is_down(VK_RBUTTON))
}

#[derive(Default)]
struct Held {
    held: Cell<bool>,
    space_down: Cell<bool>,
    space_seen: Cell<Option<Instant>>,
    hook: Cell<HHOOK>,
}

thread_local! {
    static HELD: Held = Held::default();
}

/// Watches Ctrl+Alt+Space on a thread of its own. Windows tells only that it was pressed, so the keys are watched until
/// they are let go.
pub fn watch_shortcut(report: impl Fn(Press) + Send + 'static) {
    let run = move || unsafe {
        let works = RegisterHotKey(null_mut(), 1, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_SPACE as u32) != 0;
        report(Press::Works(works));
        let mut message = std::mem::zeroed();
        while works && GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            if message.message == WM_HOTKEY {
                HELD.with(|h| {
                    if !h.held.replace(true) {
                        h.space_down.set(true);
                        h.space_seen.set(Some(Instant::now()));
                        if h.hook.get().is_null() {
                            h.hook.set(SetWindowsHookExW(WH_KEYBOARD_LL, Some(swallow_space), null_mut(), 0));
                        }
                        report(Press::Down);
                    }
                });
                watch_release(&report);
            }
        }
    };
    std::thread::Builder::new().name("shortcut".into()).spawn(run).expect("a thread for the shortcut");
}

/// Returns once Space is up as well.
unsafe fn watch_release(report: &impl Fn(Press)) {
    unsafe {
        let timer = SetTimer(null_mut(), 0, 20, None);
        let mut message = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            let done = HELD.with(|h| {
                if h.held.get() && !(h.space_down.get() && is_down(VK_CONTROL) && is_down(VK_MENU) && is_down(VK_SPACE)) {
                    h.held.set(false);
                    h.space_seen.set(Some(Instant::now()));
                    report(Press::Up);
                }
                // A held key repeats at least twice a second. We are not told of its release over an app that runs as
                // administrator, and must not go on swallowing the Space key then.
                let still_down = h.space_down.get() && h.space_seen.get().is_some_and(|t| t.elapsed() < Duration::from_secs(1));
                !h.held.get() && !still_down
            });
            if done {
                break;
            }
        }
        KillTimer(null_mut(), timer);
        UnhookWindowsHookEx(HELD.with(|h| h.hook.replace(null_mut())));
    }
}

/// When Ctrl or Alt is let go before Space, the Space key still repeats, and would type spaces into the user's text.
/// Those we type ourselves pass, and don't count as the user letting go.
unsafe extern "system" fn swallow_space(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    let key = unsafe { &*(data as *const KBDLLHOOKSTRUCT) };
    let swallow = HELD.with(|h| {
        if code < 0 || key.vkCode != VK_SPACE as u32 || key.dwExtraInfo == MARK || !h.space_down.get() {
            return false;
        }
        h.space_seen.set(Some(Instant::now()));
        let down = matches!(message as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        h.space_down.set(down);
        down
    });
    if swallow { 1 } else { unsafe { CallNextHookEx(null_mut(), code, message, data) } }
}

// The floating button --------------------------------------------------------------------------------------------------

fn handle_of(window: &slint::winit_030::winit::window::Window) -> HWND {
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get() as HWND,
        _ => null_mut(),
    }
}

/// Where the mouse is on the desktop.
pub fn cursor() -> Option<(i32, i32)> {
    let mut point = POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut point) } != 0).then_some((point.x, point.y))
}

pub fn set_up_event_loop(selector: slint::BackendSelector) -> slint::BackendSelector {
    selector
}

pub fn button_attributes(attributes: slint::winit_030::winit::window::WindowAttributes) -> slint::winit_030::winit::window::WindowAttributes {
    use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;
    attributes.with_skip_taskbar(true).with_active(false)
}

/// Makes a window that never becomes the active one, so the keyboard stays with the app the user is typing in.
pub fn set_up_button(window: &slint::winit_030::winit::window::Window) {
    let window = handle_of(window);
    unsafe {
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
        SetWindowLongPtrW(window, GWL_EXSTYLE, (style | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) as isize) & !(WS_EX_APPWINDOW as isize));
        SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    }
}

/// Only these parts of the window, in its own pixels, are shown and take the mouse. The rest is the user's.
pub fn set_hit_area(window: &slint::winit_030::winit::window::Window, areas: &[Area]) {
    unsafe {
        let all = CreateRectRgn(0, 0, 0, 0);
        for area in areas {
            let part = CreateRectRgn(area.left, area.top, area.right, area.bottom);
            CombineRgn(all, all, part, RGN_OR);
            DeleteObject(part);
        }
        SetWindowRgn(handle_of(window), all, 0); // which owns it from now on
    }
}

pub fn keep_hit_area(_window: &slint::winit_030::winit::window::Window) {}

/// Other always-on-top windows can cover us: call it when the active window has changed.
pub fn raise(window: &slint::winit_030::winit::window::Window) {
    unsafe { SetWindowPos(handle_of(window), HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
}

/// Something that differs when another window becomes the active one.
pub fn active_window() -> usize {
    unsafe { GetForegroundWindow() as usize }
}

/// The usable part of the screen nearest to a point.
pub fn work_area(_window: &slint::winit_030::winit::window::Window, x: i32, y: i32) -> Option<Area> {
    unsafe {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..std::mem::zeroed() };
        let found = GetMonitorInfoW(MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST), &mut info) != 0;
        let work = info.rcWork;
        found.then_some(Area { left: work.left, top: work.top, right: work.right, bottom: work.bottom })
    }
}

/// False when "Animation effects" is off in Windows settings.
pub fn is_animated() -> bool {
    let mut on = 1i32;
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut _ as *mut _, 0) };
    on != 0
}

/// Windows says so itself when the microphone is opened.
pub fn is_microphone_refused() -> bool {
    false
}

pub fn open_microphone_settings() {
    open("ms-settings:privacy-microphone");
}

pub fn open_typing_settings() {}

/// In the app that the user has for it.
pub fn open_file(path: &Path) {
    open(&path.display().to_string());
}

/// Only this user of Windows can read it again, on this computer.
pub fn protect(secret: &[u8]) -> std::io::Result<Vec<u8>> {
    crypt(secret, true).ok_or_else(std::io::Error::last_os_error)
}

pub fn unprotect(secret: &[u8]) -> Option<Vec<u8>> {
    crypt(secret, false)
}

fn crypt(from: &[u8], protects: bool) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};
    let from = CRYPT_INTEGER_BLOB { cbData: from.len() as u32, pbData: from.as_ptr() as *mut u8 };
    let mut to = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
    unsafe {
        let worked = if protects {
            CryptProtectData(&from, null(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut to)
        } else {
            CryptUnprotectData(&from, null_mut(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut to)
        };
        if worked == 0 || to.pbData.is_null() {
            return None;
        }
        let result = std::slice::from_raw_parts(to.pbData, to.cbData as usize).to_vec();
        LocalFree(to.pbData.cast());
        Some(result)
    }
}

/// The content is protected already.
pub fn write_private(file: &Path, content: &[u8]) -> std::io::Result<()> {
    crate::models::save(file, content)
}

/// What people call the place of `discard`.
pub const BIN: &str = "Recycle Bin";

/// Moves a file to the Recycle Bin. Windows asks first if it has none for this disk.
pub fn discard(path: &Path) -> std::io::Result<()> {
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW, SHFileOperationW,
    };
    // It is a list, which ends with an empty one
    let mut files = wide(&path.display().to_string());
    files.push(0);
    let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_WANTNUKEWARNING;
    let mut what = SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: files.as_ptr(), fFlags: flags as u16, ..unsafe { std::mem::zeroed() } };
    let code = unsafe { SHFileOperationW(&mut what) };
    if code == 0 && what.fAnyOperationsAborted == 0 { Ok(()) } else { Err(std::io::Error::other(format!("not deleted, code {code}"))) }
}

/// Asks the user for a file with one of these `kinds`, the ends of their names. `owner`: our window, which waits so long.
/// None if they cancelled it.
pub fn choose_recording(owner: usize, kinds: &[&str]) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    // Pairs of a name and what it allows, and an empty one at the end
    let kinds = kinds.iter().map(|kind| format!("*.{kind}")).collect::<Vec<_>>().join(";");
    let filter = wide(&format!("Recordings and videos\0{kinds}\0All files\0*.*\0"));
    let title = wide("Import a recording");
    let mut path = vec![0u16; 32_768];
    let owner = owner as HWND;
    let mut what = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: if process_of(owner) == std::process::id() { owner } else { null_mut() },
        lpstrFilter: filter.as_ptr(),
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        lpstrTitle: title.as_ptr(),
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR,
        ..unsafe { std::mem::zeroed() }
    };
    let chosen = unsafe {
        // The dialog shows folders with parts of other programs, which need this
        let has_com = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) >= 0;
        let chosen = GetOpenFileNameW(&mut what) != 0;
        if !chosen && CommDlgExtendedError() != 0 {
            eprintln!("choosing a file: error {}", CommDlgExtendedError());
        }
        if has_com {
            CoUninitialize();
        }
        chosen
    };
    let length = path.iter().position(|c| *c == 0).unwrap_or(0);
    (chosen && length > 0).then(|| std::ffi::OsString::from_wide(&path[..length]).into())
}

fn open(address: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    unsafe { ShellExecuteW(null_mut(), null(), wide(address).as_ptr(), null(), null(), SW_SHOWNORMAL) };
}

/// In the browser.
pub fn open_page(address: &str) {
    open(address);
}

// Updates of the app ---------------------------------------------------------------------------------------------------

/// Nothing asks the user, so it needs no question either.
pub const UPDATES_SILENTLY: bool = true;

pub fn package_of(_program: &Path) -> Option<&'static str> {
    Some(".exe")
}

/// Windows lets a running program be renamed, but not deleted.
fn old(program: &Path) -> PathBuf {
    program.with_extension("old.exe")
}

pub fn tidy_after_update(program: &Path) {
    let old = old(program);
    if old.exists() {
        // The one that started us may still be closing
        std::thread::spawn(move || (0..20).any(|_| (std::thread::sleep(Duration::from_millis(500)), std::fs::remove_file(&old).is_ok()).1));
    }
}

pub fn install_app(package: &Path, program: &Path, version: &str) -> std::io::Result<()> {
    let new = program.with_extension("new.exe");
    let result = std::fs::copy(package, &new).and_then(|_| updater::starts(&new, version)).and_then(|()| updater::swap(&new, program, &old(program)));
    updater::remove(&new);
    result
}

pub fn restart(program: &Path) -> std::io::Result<()> {
    std::process::Command::new(program).arg(super::RESTARTED).spawn().map(drop)
}

/// The rights that the user gave stay.
pub fn new_version_starts() {}

// Starting with Windows ------------------------------------------------------------------------------------------------

/// The usual "Run" list. The user can also turn us off in Task Manager.
pub struct Startup {
    /// The user's part of the registry; tests give a key inside it.
    root: String,
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Task Manager notes what the user switched off: an odd first byte means off.
const APPROVALS: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const NAME: &str = "Say It Down";

impl Startup {
    /// `test`: a list of its own, so that a test does not change the user's.
    pub fn new(test: bool) -> Startup {
        Startup { root: if test { r"Software\Say It Down\Test\".into() } else { String::new() } }
    }

    fn get(&self, key: &str) -> Option<Vec<u8>> {
        let (mut value, mut length) = (vec![0u8; 2048], 2048);
        let key = wide(&format!("{}{key}", self.root));
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                wide(NAME).as_ptr(),
                RRF_RT_REG_SZ | RRF_RT_REG_BINARY,
                null_mut(),
                value.as_mut_ptr() as *mut _,
                &mut length,
            )
        };
        value.truncate(length as usize);
        (status == ERROR_SUCCESS).then_some(value)
    }

    pub fn is_on(&self) -> bool {
        let switched_off = self.get(APPROVALS).is_some_and(|v| v.first().is_some_and(|b| b & 1 == 1));
        self.get(RUN).is_some() && !switched_off
    }

    /// Adds this program to the list, or corrects its place there if it was moved.
    pub fn refresh(&self, program: &Path) {
        let command = wide(&format!("\"{}\"", program.display()));
        let key = wide(&format!("{}{RUN}", self.root));
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), wide(NAME).as_ptr(), REG_SZ, command.as_ptr() as *const _, command.len() as u32 * 2) };
    }

    pub fn set(&self, on: bool, program: &Path) {
        let delete = |key: &str| unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(&format!("{}{key}", self.root)).as_ptr(), wide(NAME).as_ptr()) };
        delete(APPROVALS);
        if on {
            self.refresh(program);
        } else {
            delete(RUN);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only builds the key events; nothing is typed. None if this PC does not have the keyboard layout.
    fn layout(language: u32) -> Option<HKL> {
        const WITHOUT_TELLING_THE_SHELL: u32 = 0x80;
        let layout = unsafe { LoadKeyboardLayoutW(wide(&format!("{language:08X}")).as_ptr(), WITHOUT_TELLING_THE_SHELL) };
        (layout as usize as u32 & 0xFFFF == language).then_some(layout)
    }

    /// "K" and the key code for a key, "S" for Shift, "U" and the character for one given as itself.
    fn describe(character: &str, layout: HKL, caps_lock: bool) -> String {
        let events = keystroke(character, layout, caps_lock).concat();
        let keys = events.iter().map(|e| unsafe { e.Anonymous.ki }).filter(|k| k.dwFlags & KEYEVENTF_KEYUP == 0);
        let names = keys.map(|k| match k {
            k if k.dwFlags & KEYEVENTF_UNICODE != 0 => format!("U{:04X}", k.wScan),
            k if k.wVk == VK_SHIFT => "S".into(),
            k => format!("K{:02X}", k.wVk),
        });
        names.collect::<Vec<_>>().join(" ")
    }

    /// It stays in the Recycle Bin of whoever runs this.
    #[test]
    #[ignore = "puts a file into the Recycle Bin"]
    fn discards_a_file_into_the_real_bin() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("say-it-down test, سلام.txt");
        std::fs::write(&file, "test").unwrap();
        discard(&file).unwrap();
        assert!(!file.exists());
        assert!(discard(&file).is_err());
    }

    #[test]
    fn finds_the_documents_folder_and_the_time() {
        assert!(documents_folder().is_absolute());
        assert!((1..=12).contains(&local_time().month));
    }

    #[test]
    fn presses_the_keys_of_an_english_keyboard() {
        let Some(english) = layout(0x409) else { return };
        // Persian: the sentence was, but the layout has changed since
        for (character, expected) in [("a", "K41"), ("A", "S K41"), (" ", "K20"), ("?", "S KBF"), ("é", "U00E9"), ("ش", "U0634"), ("😀", "UD83D UDE00")] {
            assert_eq!(describe(character, english, false), expected);
        }
        assert_eq!(describe("a", english, true), "U0061", "Caps Lock");
        assert_eq!(describe("1", english, true), "K31", "Caps Lock");
        assert_eq!(describe("a", null_mut(), false), "U0061", "unknown layout");
    }

    #[test]
    fn presses_the_keys_of_a_persian_keyboard() {
        let Some(persian) = layout(0x429) else { return };
        for letter in "ابپتثجچحخدذرزژسشصضطظعغفقکگلمنوهی،؟. ".chars() {
            let keys = describe(&letter.to_string(), persian, false);
            assert!(keys.trim_start_matches("S ").starts_with('K'), "{letter} is on the keyboard: {keys}");
        }
        assert_eq!(describe("a", persian, false), "U0061");
    }

    #[test]
    fn releases_every_key_it_presses() {
        let Some(english) = layout(0x409) else { return };
        let events = keystroke("A", english, false).concat();
        let events: Vec<_> = events.iter().map(|e| unsafe { (e.Anonymous.ki.wVk, e.Anonymous.ki.dwFlags & KEYEVENTF_KEYUP != 0) }).collect();
        assert_eq!(events, [(VK_SHIFT, false), (0x41, false), (0x41, true), (VK_SHIFT, true)]);
    }

    #[test]
    fn reads_the_language_of_a_layout() {
        for (layout, tag, name) in [(0x04090409, "en-US", "English"), (0x04290429, "fa-IR", "Persian"), (0xF0C00429usize, "fa-IR", "Persian")] {
            assert_eq!(language_of(layout as HKL), Some(Language::new(tag, name)));
        }
        assert_eq!(language_of(null_mut()), None);
    }

    #[test]
    fn starts_with_windows_until_turned_off_here_or_in_task_manager() {
        // A key of its own: the real startup list is not touched
        let folder = format!(r"Software\SayItDown.Tests\{}", std::process::id());
        let startup = Startup { root: format!(r"{folder}\") };
        assert!(!startup.is_on());
        startup.set(true, Path::new(r"C:\a b\say-it-down.exe"));
        assert!(startup.is_on());
        let command = startup.get(RUN).unwrap();
        assert_eq!(command, wide("\"C:\\a b\\say-it-down.exe\"").iter().flat_map(|u| u.to_le_bytes()).collect::<Vec<_>>());

        let task_manager = |first: u8| unsafe {
            let key = wide(&format!(r"{folder}\{APPROVALS}"));
            RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), wide(NAME).as_ptr(), REG_BINARY, [first, 0, 0, 0].as_ptr() as *const _, 4);
        };
        task_manager(2);
        assert!(startup.is_on());
        task_manager(3);
        startup.refresh(Path::new("moved.exe"));
        assert!(!startup.is_on());
        startup.set(true, Path::new("moved.exe"));
        assert!(startup.is_on());
        startup.set(false, Path::new("moved.exe"));
        assert!(!startup.is_on());
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&folder).as_ptr()) };
    }
}
