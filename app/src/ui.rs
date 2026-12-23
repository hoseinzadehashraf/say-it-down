//! The windows, and what connects them and the devices to the controller. All of it runs on the main thread.

use crate::audio::{Microphone, Sound, Source, loudness};
use crate::controller::{Blocked, Controller, Devices, Icon, Shortcut, View};
use crate::meeting::{Meeting, Plan, Progress, Speaker, rename};
use crate::models::{HuggingFace, ModelStore, Problem, Updated, VOICE_DETECTOR, VOICE_PRINTS, voice_prints};
use crate::platform::{self, Area, Press};
use crate::settings::{Folder, Place, Settings};
use crate::speech::{Dictation, Heard, load_model};
use crate::typist::Typist;
use crate::voiceprint::VoicePrinter;
use crate::voices::{self, Language, Voice};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

slint::include_modules!();

const TICK: Duration = Duration::from_millis(150);
/// With push to talk, moving the mouse this soon after pressing drags the button; later, the user is talking.
const DRAG_WITHIN: Duration = Duration::from_millis(250);
/// In logical pixels.
const ROUND: f32 = 56.0;
const EDGE_GAP: f32 = 12.0;
/// The first in the list of languages for a meeting.
const AS_KEYBOARD: &str = "Same as the keyboard";
/// How long quitting waits for the last words of a meeting.
const LAST_WORDS: Duration = Duration::from_secs(5);

/// What other threads tell the main one.
enum News {
    Level(f32),
    MicrophoneStopped(Option<String>),
    Heard(Heard),
    Meeting(Progress),
    Progress(&'static str, u64, u64),
    Downloaded(Voice, Result<(), Problem>),
    VoicePrintsDownloaded(Result<(), Problem>),
    ShowMeeting(PathBuf, Vec<Speaker>),
    UpdatesChecked(bool, Result<Updated, Problem>),
    Press(Press),
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

/// Runs on the main thread, soon.
fn tell(news: News) {
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = APP.with_borrow(Clone::clone) {
            app.receive(news);
        }
    });
}

/// Tells the main thread how far a download is, but not too often.
fn tell_progress(file: &'static str) -> impl Fn(u64, u64) {
    let shown = Cell::new(None::<Instant>);
    move |done, total| {
        if done == total || shown.get().is_none_or(|t| t.elapsed() > Duration::from_millis(100)) {
            shown.set(Some(Instant::now()));
            tell(News::Progress(file, done, total));
        }
    }
}

struct Machine {
    microphone: Microphone,
    dictation: Dictation,
    typist: Typist,
    store: Arc<ModelStore>,
    meeting: Option<Meeting>,
    /// Of `Side::BOTH`.
    meeting_sources: [Source; 2],
    meeting_folder: PathBuf,
}

impl Devices for Machine {
    fn start_microphone(&mut self) -> Result<(), String> {
        self.microphone.start();
        Ok(())
    }
    fn stop_microphone(&mut self) {
        self.microphone.stop();
    }
    fn prepare(&mut self, voice: Voice) {
        self.dictation.prepare(voice);
    }
    fn start_speech(&mut self, voice: Voice) {
        self.dictation.start(voice);
    }
    fn switch_speech(&mut self, voice: Voice) {
        self.dictation.switch_to(voice);
    }
    fn stop_speech(&mut self) {
        self.dictation.stop();
    }
    fn refresh_models(&mut self, files: Vec<String>) {
        self.dictation.refresh(files);
    }
    fn is_installed(&self, file: &str) -> bool {
        self.store.is_installed(file)
    }
    fn forget_model(&mut self, file: &str) {
        self.store.forget(file);
    }
    fn download(&mut self, voice: Voice) {
        let store = self.store.clone();
        std::thread::spawn(move || {
            let result = store.install(voice.file, &tell_progress(voice.file));
            tell(News::Downloaded(voice, result));
        });
    }
    fn has_voice_prints(&self) -> bool {
        self.store.has_voice_prints(&voice_prints())
    }
    fn download_voice_prints(&mut self) {
        let store = self.store.clone();
        std::thread::spawn(move || {
            let verify = |path: &Path| VoicePrinter::load(path).map(drop);
            tell(News::VoicePrintsDownloaded(store.install_voice_prints(&voice_prints(), &verify, &tell_progress(VOICE_PRINTS))));
        });
    }
    fn check_updates(&mut self, asked: bool) {
        let store = self.store.clone();
        std::thread::spawn(move || tell(News::UpdatesChecked(asked, store.update())));
    }
    fn type_text(&mut self, text: String) {
        self.typist.type_text(text);
    }
    fn blocked(&self) -> Option<Blocked> {
        self.typist.blocked()
    }
    fn start_meeting(&mut self, voice: Voice) {
        let (model, detector) = (self.store.path_of(voice.file), self.store.path_of(VOICE_DETECTOR));
        let voices = self.has_voice_prints().then(|| self.store.path_of(VOICE_PRINTS));
        let plan = Plan { sources: self.meeting_sources.clone(), voice, model, detector, voices, folder: self.meeting_folder.clone() };
        self.meeting = Some(Meeting::start(plan, |progress| tell(News::Meeting(progress))));
    }
    fn stop_meeting(&mut self) {
        if let Some(meeting) = &mut self.meeting {
            meeting.stop();
        }
    }
    fn show_meeting(&mut self, path: &Path, speakers: &[Speaker]) {
        tell(News::ShowMeeting(path.into(), speakers.into()));
    }
    fn open_microphone_settings(&mut self) {
        platform::open_microphone_settings();
    }
    fn open_typing_settings(&mut self) {
        platform::open_typing_settings();
    }
}

/// Pressing the button, and where it is. Places are of its centre, on the desktop.
#[derive(Default)]
struct Mouse {
    pressed: Cell<bool>,
    dragged: Cell<bool>,
    /// The press began on the round button.
    on_disc: Cell<bool>,
    /// The controller was told that the user holds the button.
    holding: Cell<bool>,
    since: Cell<Option<Instant>>,
    grabbed_at: Cell<(i32, i32)>,
    grabbed_centre: Cell<(i32, i32)>,
    /// Of the mouse in our window, for systems that don't tell where it is on the desktop.
    cursor: Cell<(f64, f64)>,
}

struct App {
    controller: RefCell<Controller<Machine>>,
    button: FloatingButton,
    tray: Option<Tray>,
    settings_window: RefCell<Option<SettingsWindow>>,
    has_meetings: bool,
    /// With the text it is about.
    meeting_window: RefCell<Option<(MeetingWindow, PathBuf)>>,
    folder: Folder,
    settings: RefCell<Settings>,
    startup: platform::Startup,
    begin: Instant,
    mouse: Mouse,
    centre: Cell<(i32, i32)>,
    settling: Timer,
    following: Timer,
    ticking: Timer,
    active_window: Cell<usize>,
    /// The shortcut is held to talk, rather than pressed to start or stop.
    shortcut_talks: Cell<bool>,
    placed: Cell<bool>,
}

/// For tests.
pub struct Test {
    /// A recording to play in place of the microphone.
    pub recording: PathBuf,
    /// The only process to type into.
    pub only_into: u32,
    /// A recording of the others in a meeting. Without it the speakers are recorded.
    pub others: Option<PathBuf>,
}

pub fn run(test: Option<Test>) -> Result<(), slint::PlatformError> {
    // The hook is asked before a window's own properties are known. The button is our first window.
    let button_made = Cell::new(false);
    let backend = slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into());
    platform::set_up_event_loop(
        backend
            .with_winit_window_attributes_hook(move |attributes| if button_made.replace(true) { attributes } else { platform::button_attributes(attributes) }),
    )
    .select()?;

    let data = platform::data_folder();
    let folder = Folder(if test.is_some() { data.join("Test") } else { data.clone() });
    let mut settings = folder.settings();
    let startup = platform::Startup::new(test.is_some());
    let program = std::env::current_exe().unwrap_or_default();
    if test.is_none() && settings.start_at_login != Some(false) {
        startup.refresh(&program);
        if settings.start_at_login.is_none() {
            settings.start_at_login = Some(true);
            folder.save_settings(&settings);
        }
    }

    let verify = |model: &std::path::Path, detector: &std::path::Path| load_model(model, detector).map(drop);
    let store = Arc::new(ModelStore::new(Box::new(HuggingFace), data.join("models"), Box::new(verify)));
    let documents = if test.is_some() { folder.0.clone() } else { platform::documents_folder() };
    let only_into = test.as_ref().map(|t| t.only_into);
    let (source, others) = match test {
        Some(test) => (Source::Recording(test.recording), test.others.map_or(Source::Speakers, Source::Recording)),
        None => (Source::Microphone, Source::Speakers),
    };
    let has_meetings = platform::HEARS_SPEAKERS || others != Source::Speakers;
    let places = store.clone();
    let dictation = Dictation::new(move |file| places.path_of(file), |heard| tell(News::Heard(heard)));
    let ears = dictation.clone();
    let microphone = Microphone::new(source.clone(), move |sound| match sound {
        Sound::Samples(samples) => {
            tell(News::Level(loudness(&samples)));
            ears.push(samples);
        }
        Sound::Stopped(problem) => tell(News::MicrophoneStopped(problem)),
    });
    let typist = Typist::new(move || platform::Keyboard::new(only_into));
    let machine =
        Machine { microphone, dictation, typist, store, meeting: None, meeting_sources: [source, others], meeting_folder: documents.join("Say It Down") };
    let shortcut = Shortcut { keys: platform::SHORTCUT, works: None };

    let button = FloatingButton::new()?;
    button.window(); // makes the window, before any other
    let app = Rc::new(App {
        controller: RefCell::new(Controller::new(machine, platform::default_language(), shortcut, settings.push_to_talk)),
        button,
        // Some desktops have no place for it: the settings also open from the button
        tray: Tray::new().inspect_err(|e| eprintln!("tray: {e}")).ok(),
        settings_window: RefCell::new(None),
        has_meetings,
        meeting_window: RefCell::new(None),
        folder,
        settings: RefCell::new(settings),
        startup,
        begin: Instant::now(),
        mouse: Mouse::default(),
        centre: Cell::new((0, 0)),
        settling: Timer::default(),
        following: Timer::default(),
        ticking: Timer::default(),
        active_window: Cell::new(0),
        shortcut_talks: Cell::new(false),
        placed: Cell::new(false),
    });
    if cfg!(target_os = "macos")
        && let Some(tray) = &app.tray
    {
        tray.set_name("".into());
    }
    APP.set(Some(app.clone()));
    app.use_meeting_language();
    app.connect();
    app.render();
    app.button.show()?;
    if let Some(tray) = &app.tray
        && let Err(e) = tray.show()
    {
        eprintln!("tray: {e}");
    }
    platform::watch_shortcut(|press| tell(News::Press(press)));

    let result = slint::run_event_loop_until_quit();
    APP.set(None);
    let meeting = app.controller.borrow_mut().devices.meeting.take();
    if let Some(meeting) = meeting {
        let _ = app.button.hide();
        meeting.finish(LAST_WORDS);
    }
    result
}

/// Calls a method of the app from a callback of a window.
macro_rules! forward {
    ($component:expr, $on:ident, |$app:ident $(, $argument:ident)*| $body:expr) => {
        $component.$on(move |$($argument),*| {
            if let Some($app) = APP.with_borrow(Clone::clone) { $body }
        })
    };
}

impl App {
    fn connect(&self) {
        let button = &self.button;
        forward!(button, on_pressed, |app, on_disc| app.press(on_disc));
        forward!(button, on_moved, |app| app.drag());
        forward!(button, on_released, |app| app.release());
        forward!(button, on_cancelled, |app| app.release());
        forward!(button, on_activated, |app| app.control(|c| c.toggle()));
        forward!(button, on_action_clicked, |app| app.control(|c| c.act()));
        forward!(button, on_menu_requested, |app| app.open_settings());
        forward!(button, on_hit_area_changed, |app| app.update_hit_area());
        button.window().on_winit_window_event(|_, event| {
            if let Some(app) = APP.with_borrow(Clone::clone) {
                match event {
                    winit::event::WindowEvent::CursorMoved { position, .. } => app.mouse.cursor.set((position.x, position.y)),
                    winit::event::WindowEvent::ScaleFactorChanged { .. } => {
                        Timer::single_shot(Duration::from_millis(50), move || app.settle(true));
                    }
                    _ => {}
                }
            }
            EventResult::Propagate
        });
        if let Some(tray) = &self.tray {
            forward!(tray, on_icon_clicked, |app| app.open_settings());
            forward!(tray, on_settings_clicked, |app| app.open_settings());
            tray.set_has_meetings(self.has_meetings);
            forward!(tray, on_meeting_clicked, |app| app.control(|c| c.start_or_stop_meeting()));
            forward!(tray, on_update_clicked, |app| app.control(|c| c.check_updates()));
            forward!(tray, on_quit_clicked, |_app| quit());
        }
        self.ticking.start(TimerMode::Repeated, TICK, || {
            if let Some(app) = APP.with_borrow(Clone::clone) {
                app.tick();
            }
        });
    }

    fn control(&self, action: impl FnOnce(&mut Controller<Machine>)) {
        action(&mut self.controller.borrow_mut());
        self.render();
    }

    fn receive(&self, news: News) {
        if let News::Level(level) = news {
            if !self.controller.borrow().is_recording() {
                self.control(|c| c.sound_came());
            }
            self.button.set_level(if self.controller.borrow().is_recording() { level } else { 0.0 });
            return;
        }
        if let News::Meeting(Progress::Level(level)) = news {
            if self.controller.borrow().view().listening {
                self.button.set_level(level);
            }
            return;
        }
        if let News::ShowMeeting(path, speakers) = news {
            return self.open_meeting(path, &speakers);
        }
        self.control(|c| match news {
            News::Level(_) | News::ShowMeeting(..) => {}
            News::VoicePrintsDownloaded(result) => c.voice_prints_downloaded(result),
            News::Meeting(progress) => c.meeting_goes_on(progress),
            News::MicrophoneStopped(problem) => c.microphone_stopped(problem),
            News::Heard(heard) => c.heard(heard),
            News::Progress(file, done, total) => c.download_progress(file, done, total),
            News::Downloaded(voice, result) => c.downloaded(voice, result),
            News::UpdatesChecked(asked, result) => c.updates_checked(asked, result),
            News::Press(Press::Works(works)) => c.shortcut_works(works),
            News::Press(Press::Down) => {
                self.shortcut_talks.set(self.settings.borrow().push_to_talk || c.is_in_meeting());
                if self.shortcut_talks.get() { c.hold(true) } else { c.toggle() }
            }
            News::Press(Press::Up) => {
                if self.shortcut_talks.get() {
                    c.let_go(false);
                }
            }
        });
    }

    fn tick(&self) {
        if !self.placed.get() && self.button.window().has_winit_window() {
            self.placed.set(true);
            self.button.window().with_winit_window(platform::set_up_button);
            self.settle(true);
            self.update_hit_area();
            self.button.set_placed(true);
        }
        let active = platform::active_window();
        if self.active_window.replace(active) != active {
            self.button.window().with_winit_window(platform::raise);
        }
        // The release is not reported if the screen is locked meanwhile, for one
        let held_long = self.mouse.since.get().is_some_and(|t| t.elapsed() > DRAG_WITHIN);
        if self.mouse.holding.get() && held_long && platform::is_mouse_down() == Some(false) {
            self.release();
        }
        self.button.window().with_winit_window(platform::keep_hit_area);
        let animated = platform::is_animated();
        self.button.global::<Theme>().set_animated(animated);
        self.control(|c| c.tick(self.begin.elapsed(), platform::keyboard_language()));
    }

    fn render(&self) {
        let controller = self.controller.borrow();
        show(&self.button, &controller.view());
        if let Some(tray) = &self.tray {
            let (recording, in_meeting) = (controller.is_recording(), controller.is_in_meeting());
            tray.set_recording(recording || in_meeting);
            tray.set_in_meeting(in_meeting);
            let hint = match (in_meeting, recording) {
                (true, _) => "writing a meeting".to_string(),
                (_, true) => format!("recording {}", controller.language_name()),
                _ => controller.language_name().to_string(),
            };
            tray.set_hint(format!("Say It Down: {hint}").into());
        }
        if let Some(window) = &*self.settings_window.borrow() {
            window.set_in_meeting(controller.is_in_meeting());
            window.set_has_last_meeting(controller.has_last_meeting());
        }
    }

    // The mouse on the button ------------------------------------------------------------------------------------------

    /// Where the mouse is on the desktop.
    fn cursor(&self) -> (i32, i32) {
        platform::cursor().unwrap_or_else(|| {
            let window = self.button.window().position();
            let (x, y) = self.mouse.cursor.get();
            (window.x + x as i32, window.y + y as i32)
        })
    }

    fn press(&self, on_disc: bool) {
        let mouse = &self.mouse;
        mouse.grabbed_at.set(self.cursor());
        mouse.grabbed_centre.set(self.centre.get());
        mouse.pressed.set(true);
        mouse.dragged.set(false);
        mouse.on_disc.set(on_disc);
        mouse.since.set(Some(Instant::now()));
        // The window moves along, so the mouse hardly moves in it, and we are not told of all its moves
        self.following.start(TimerMode::Repeated, Duration::from_millis(8), || {
            if let Some(app) = APP.with_borrow(Clone::clone) {
                app.drag();
            }
        });
        if on_disc && self.settings.borrow().push_to_talk && !self.controller.borrow().is_in_meeting() {
            mouse.holding.set(true);
            self.control(|c| c.hold(false));
        }
    }

    fn drag(&self) {
        let mouse = &self.mouse;
        if !mouse.pressed.get() {
            return;
        }
        let (at, grabbed) = (self.cursor(), mouse.grabbed_at.get());
        let (dx, dy) = (at.0 - grabbed.0, at.1 - grabbed.1);
        if !mouse.dragged.get() {
            if ((dx.abs() + dy.abs()) as f32) < 5.0 * self.scale() {
                return;
            }
            if mouse.holding.get() && mouse.since.get().is_some_and(|t| t.elapsed() > DRAG_WITHIN) {
                return;
            }
            mouse.dragged.set(true);
            self.settling.stop();
            self.button.set_dragged(true);
            if mouse.holding.replace(false) {
                self.control(|c| c.let_go(true));
            }
        }
        let centre = mouse.grabbed_centre.get();
        self.move_to(centre.0 + dx, centre.1 + dy);
    }

    fn release(&self) {
        let mouse = &self.mouse;
        if !mouse.pressed.get() {
            return;
        }
        self.drag();
        self.following.stop();
        mouse.pressed.set(false);
        if mouse.holding.replace(false) {
            self.control(|c| c.let_go(false));
        } else if mouse.dragged.replace(false) {
            self.button.set_dragged(false);
            self.settle(false);
        } else if mouse.on_disc.get() {
            self.control(|c| c.toggle());
        }
    }

    // Place ------------------------------------------------------------------------------------------------------------

    /// How large a logical pixel is on the desktop.
    fn scale(&self) -> f32 {
        if platform::DESKTOP_IN_POINTS { 1.0 } else { self.button.window().scale_factor() }
    }

    fn move_to(&self, x: i32, y: i32) {
        self.centre.set((x, y));
        let window = self.button.window();
        let size = window.size().to_logical(window.scale_factor());
        let half = |length: f32| (length * self.scale() / 2.0) as i32;
        let (left, top) = (x - half(size.width), y - half(size.height));
        if platform::DESKTOP_IN_POINTS {
            window.set_position(slint::LogicalPosition::new(left as f32, top as f32));
        } else {
            window.set_position(slint::PhysicalPosition::new(left, top));
        }
    }

    /// Goes to the nearer side of the screen; the pill opens towards the middle.
    fn settle(&self, at_start: bool) {
        let window = self.button.window();
        let saved = if at_start { self.folder.place().map(|p| (p.x, p.y)) } else { None };
        let (x, y) = saved.unwrap_or(if at_start { (i32::MAX / 2, i32::MAX / 2) } else { self.centre.get() });
        let Some(area) = window.with_winit_window(|w| platform::work_area(w, x, y)).flatten() else { return };
        let gap = ((ROUND / 2.0 + EDGE_GAP) * self.scale()).round() as i32;
        // The first time, a little above the lower right corner
        let y = if at_start && saved.is_none() { area.bottom - 3 * gap } else { y };
        let on_left = x < (area.left + area.right) / 2;
        let to = if on_left { area.left + gap } else { area.right - gap };
        let y = y.clamp(area.top + gap, (area.bottom - gap).max(area.top + gap));
        self.button.set_on_left(on_left);
        if at_start || !platform::is_animated() {
            self.move_to(to, y);
            self.settled(at_start);
            return;
        }
        let start = Instant::now();
        self.settling.start(TimerMode::Repeated, Duration::from_millis(8), move || {
            let Some(app) = APP.with_borrow(Clone::clone) else { return };
            let t = (start.elapsed().as_secs_f32() / 0.26).min(1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            app.move_to(x + ((to - x) as f32 * eased).round() as i32, y);
            if t == 1.0 {
                app.settling.stop();
                app.settled(false);
            }
        });
    }

    fn settled(&self, at_start: bool) {
        self.update_hit_area();
        if !at_start {
            let (x, y) = self.centre.get();
            self.folder.save_place(Place { x, y });
        }
    }

    fn update_hit_area(&self) {
        let scale = self.scale();
        let pixels = |logical: f32| (logical * scale).round() as i32;
        let (left, width) = (self.button.get_hit_left(), self.button.get_hit_width());
        let (top, bottom) = (self.button.get_hit_top(), self.button.get_hit_bottom());
        let area = Area { left: pixels(left), top: pixels(top), right: pixels(left + width), bottom: pixels(bottom) };
        self.button.window().with_winit_window(|w| platform::set_hit_area(w, area));
    }

    // Settings ---------------------------------------------------------------------------------------------------------

    fn open_settings(&self) {
        if self.settings_window.borrow().is_none() {
            let window = match SettingsWindow::new() {
                Ok(window) => window,
                Err(e) => return eprintln!("settings: {e}"),
            };
            window.set_shortcut(platform::SHORTCUT.into());
            window.set_system(platform::SYSTEM.into());
            window.set_version(env!("CARGO_PKG_VERSION").into());
            window.set_has_meetings(self.has_meetings);
            forward!(window, on_meeting_clicked, |app| app.control(|c| c.start_or_stop_meeting()));
            forward!(window, on_last_meeting_clicked, |app| app.control(|c| c.show_last_meeting()));
            let languages = voices::all().into_iter().map(|(_, name)| name.into());
            window.set_meeting_languages(ModelRc::new(VecModel::from_iter([AS_KEYBOARD.into()].into_iter().chain(languages))));
            window.on_find_language(|query| {
                let keyboard = AS_KEYBOARD.to_lowercase().contains(&query.trim().to_lowercase()).then_some(0);
                let found = voices::find(&query).into_iter().map(|i| i as i32 + 1);
                ModelRc::new(VecModel::from_iter(keyboard.into_iter().chain(found)))
            });
            forward!(window, on_meeting_language_changed, |app, index| {
                let language = usize::try_from(index - 1).ok().and_then(|i| voices::all().get(i).map(|l| l.0.to_string()));
                app.change_settings(|s| s.meeting_language = language);
                app.use_meeting_language();
            });
            forward!(window, on_push_to_talk_changed, |app, on| {
                app.change_settings(|s| s.push_to_talk = on);
                app.control(|c| c.set_push_to_talk(on));
            });
            forward!(window, on_start_at_login_changed, |app, on| {
                app.startup.set(on, &std::env::current_exe().unwrap_or_default());
                app.change_settings(|s| s.start_at_login = Some(on));
            });
            forward!(window, on_update_clicked, |app| app.control(|c| c.check_updates()));
            forward!(window, on_quit_clicked, |_app| quit());
            forward!(window, on_closed, |app| app.close_settings());
            *self.settings_window.borrow_mut() = Some(window);
        }
        let window = self.settings_window.borrow();
        let window = window.as_ref().unwrap();
        window.set_push_to_talk(self.settings.borrow().push_to_talk);
        window.set_start_at_login(self.startup.is_on());
        window.set_in_meeting(self.controller.borrow().is_in_meeting());
        window.set_has_last_meeting(self.controller.borrow().has_last_meeting());
        let chosen = self.settings.borrow().meeting_language.clone();
        window.set_meeting_language(voices::all().iter().position(|l| Some(l.0) == chosen.as_deref()).map_or(0, |i| i as i32 + 1));
        window.global::<Theme>().set_animated(platform::is_animated());
        if let Err(e) = window.show() {
            eprintln!("settings: {e}");
        }
        bring_to_front(window);
    }

    fn use_meeting_language(&self) {
        let language = self.settings.borrow().meeting_language.as_ref().map(|tag| Language::new(tag, "")).filter(|l| l.voice().is_some());
        self.controller.borrow_mut().set_meeting_language(language);
    }

    // The last meeting ---------------------------------------------------------------------------------------------------

    fn open_meeting(&self, path: PathBuf, speakers: &[Speaker]) {
        if self.meeting_window.borrow().is_none() {
            let window = match MeetingWindow::new() {
                Ok(window) => window,
                Err(e) => return eprintln!("meeting: {e}"),
            };
            forward!(window, on_save_clicked, |app| app.save_names());
            forward!(window, on_open_clicked, |app| {
                if let Some((_, path)) = &*app.meeting_window.borrow() {
                    platform::open_file(path);
                }
            });
            forward!(window, on_closed, |app| {
                if let Some((window, _)) = &*app.meeting_window.borrow() {
                    let _ = window.hide();
                }
            });
            *self.meeting_window.borrow_mut() = Some((window, PathBuf::new()));
        }
        let mut shown = self.meeting_window.borrow_mut();
        let (window, of) = shown.as_mut().unwrap();
        *of = path;
        window.set_file(of.file_name().unwrap_or_default().to_string_lossy().as_ref().into());
        window.set_speakers(rows(speakers));
        window.set_message("".into());
        window.global::<Theme>().set_animated(platform::is_animated());
        if let Err(e) = window.show() {
            eprintln!("meeting: {e}");
        }
        bring_to_front(window);
    }

    fn save_names(&self) {
        let shown = self.meeting_window.borrow();
        let Some((window, path)) = &*shown else { return };
        let mut names = vec![];
        let mut speakers: Vec<Speaker> = vec![];
        for row in window.get_speakers().iter() {
            // A colon ends the name in the text
            let new = row.new_name.replace(':', " ").split_whitespace().collect::<Vec<_>>().join(" ");
            let new = if new.is_empty() { row.name.to_string() } else { new };
            if new != row.name.as_str() {
                names.push((row.name.to_string(), new.clone()));
            }
            if !speakers.iter().any(|s| s.name == new) {
                speakers.push(Speaker { name: new, said: row.said.to_string() });
            }
        }
        if names.is_empty() {
            return window.set_message("Write a name first".into());
        }
        match rename(path, &names) {
            Ok(()) => {
                window.set_speakers(rows(&speakers));
                window.set_message("The names are in the text".into());
                self.controller.borrow_mut().meeting_renamed(speakers);
            }
            Err(e) => {
                eprintln!("{}: {e}", path.display());
                window.set_message("Couldn't change the file. Is it open in another app, or gone?".into());
            }
        }
    }

    fn close_settings(&self) {
        if let Some(window) = &*self.settings_window.borrow() {
            let _ = window.hide();
        }
    }

    fn change_settings(&self, change: impl FnOnce(&mut Settings)) {
        let mut settings = self.settings.borrow_mut();
        change(&mut settings);
        self.folder.save_settings(&settings);
    }
}

fn rows(speakers: &[Speaker]) -> ModelRc<SpeakerRow> {
    let row = |s: &Speaker| SpeakerRow { name: s.name.as_str().into(), said: s.said.as_str().into(), new_name: "".into() };
    ModelRc::new(VecModel::from_iter(speakers.iter().map(row)))
}

fn bring_to_front(window: &(impl ComponentHandle + 'static)) {
    let window = window.as_weak();
    // The first time, the window is only made once we return
    Timer::single_shot(Duration::from_millis(30), move || {
        let Some(window) = window.upgrade() else { return };
        window.window().with_winit_window(|w| {
            // The system may not let us become the active app, but this puts us in front in any case
            w.set_window_level(winit::window::WindowLevel::AlwaysOnTop);
            w.set_window_level(winit::window::WindowLevel::Normal);
            w.focus_window();
        });
    });
}

fn quit() {
    let _ = slint::quit_event_loop();
}

pub fn show(button: &FloatingButton, view: &View) {
    button.set_symbol(match view.icon {
        Icon::Mic => Symbol::Mic,
        Icon::MicOff => Symbol::MicOff,
        Icon::Stop => Symbol::Stop,
        Icon::Download => Symbol::Download,
        Icon::Alert => Symbol::Alert,
        Icon::Check => Symbol::Check,
    });
    button.set_label(view.label.as_str().into());
    button.set_heading(view.title.as_str().into());
    button.set_detail(view.detail.as_str().into());
    button.set_speech(view.speech.as_str().into());
    button.set_right_to_left(view.right_to_left);
    button.set_wants_open(view.open);
    button.set_listening(view.listening);
    button.set_problem(view.problem);
    button.set_progress(view.progress.unwrap_or(-1.0));
    button.set_action(view.action.into());
    button.set_purpose(view.purpose.into());
    if !view.listening {
        button.set_level(0.0);
    }
}
