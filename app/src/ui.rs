//! The windows, and what connects them and the devices to the controller. All of it runs on the main thread.

use crate::audio::{Microphone, Sound, Source, loudness};
use crate::controller::{Blocked, Controller, Devices, Icon, Pair, Shortcut, View, What};
use crate::meeting::{End, Meeting, Plan, Progress};
use crate::models::{HuggingFace, ModelStore, Problem, Updated, VOICE_DETECTOR, VOICE_PRINTS, voice_prints};
use crate::people::People;
use crate::platform::{self, Area, Press};
use crate::settings::{Folder, LanguagePair, Place, Settings};
use crate::speech::{Dictation, Heard, load_model};
use crate::transcripts::{Exported, Line, Saved, recover};
use crate::translate::{Interpreter, Outcome, Service};
use crate::typist::Typist;
use crate::updater::{self, Updater};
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

/// Calls a method of the app from a callback of a window.
macro_rules! forward {
    ($component:expr, $on:ident, |$app:ident $(, $argument:ident)*| $body:expr) => {
        $component.$on(move |$($argument),*| {
            if let Some($app) = APP.with_borrow(Clone::clone) { $body }
        })
    };
}

mod meetings;
mod translation;

/// The file with the voices of people.
const VOICES: &str = "voices.json";

use meetings::Meetings;
use translation::{Purpose, Translation};

const TICK: Duration = Duration::from_millis(150);
/// With push to talk, moving the mouse this soon after pressing drags the button; later, the user is talking.
const DRAG_WITHIN: Duration = Duration::from_millis(250);
/// In logical pixels.
const EDGE_GAP: f32 = 12.0;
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
    ShowMeeting(PathBuf),
    /// The user chose a recording.
    Import(PathBuf),
    /// All that are in the folder.
    Meetings(Vec<Saved>),
    /// The text of one, if it could be read.
    MeetingRead(PathBuf, Option<Vec<Line>>),
    Exported(PathBuf, Result<Exported, String>),
    Deleted(PathBuf, Result<(), String>),
    Translation(Outcome),
    /// The user wants this service, which translated something as a trial, or did not.
    ServiceTried(Service, Purpose, Result<(), String>),
    /// What was dictated, in the language to type it in, or why it is not.
    Interpreted(Result<String, String>),
    SetUpTranslation,
    /// The models, and the version of a newer app.
    UpdatesChecked(bool, Result<Updated, Problem>, Result<Option<String>, Problem>),
    AppInstalled(Result<(), Problem>),
    Restart,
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
    pub interpreter: Interpreter,
    store: Arc<ModelStore>,
    /// None if this app can't be updated by itself.
    updater: Option<Arc<Updater>>,
    meeting: Option<Meeting>,
    /// Of `Side::BOTH`.
    meeting_sources: [Source; 2],
    meeting_folder: PathBuf,
    /// What is not in its text yet.
    meeting_draft: PathBuf,
    people: People,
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
    fn start_speech(&mut self, voice: Voice, to: Option<Voice>) {
        self.dictation.start(voice, to);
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
    fn check_updates(&mut self, asked: bool, app: bool) {
        let (store, updater) = (self.store.clone(), self.updater.clone().filter(|_| app));
        std::thread::spawn(move || {
            let app = updater.map_or(Ok(None), |u| u.check());
            tell(News::UpdatesChecked(asked, store.update(), app));
        });
    }
    fn updates_silently(&self) -> bool {
        platform::UPDATES_SILENTLY
    }
    fn install_update(&mut self) {
        let Some(updater) = self.updater.clone() else { return };
        std::thread::spawn(move || tell(News::AppInstalled(updater.install(&tell_progress(updater::APP)))));
    }
    fn restart(&mut self) {
        tell(News::Restart);
    }
    fn open_downloads(&mut self) {
        platform::open_page(updater::DOWNLOADS);
    }
    fn type_text(&mut self, text: String) {
        self.typist.type_text(text);
    }
    fn translate(&mut self, text: String, to: &Voice) {
        self.interpreter.translate(to.exact_name(), text);
    }
    fn blocked(&self) -> Option<Blocked> {
        self.typist.blocked()
    }
    fn start_meeting(&mut self, voice: Voice, what: What) {
        let (model, detector) = (self.store.path_of(voice.file), self.store.path_of(VOICE_DETECTOR));
        let voices = self.has_voice_prints().then(|| self.store.path_of(VOICE_PRINTS));
        let (sources, folder, draft) = (self.meeting_sources.clone(), self.meeting_folder.clone(), self.meeting_draft.clone());
        let (onto, recording) = match what {
            What::New => (None, None),
            What::Onto(path) => (Some(path), None),
            What::Import(path) => (None, Some(path)),
        };
        let plan = Plan { sources, voice, model, detector, voices, folder, onto, draft, people: self.people.clone() };
        let report = |progress| tell(News::Meeting(progress));
        self.meeting = Some(match recording {
            Some(recording) => Meeting::import(plan, recording, report),
            None => Meeting::start(plan, report),
        });
    }
    fn stop_meeting(&mut self) {
        if let Some(meeting) = &mut self.meeting {
            meeting.stop();
        }
    }
    fn show_meeting(&mut self, path: &Path) {
        tell(News::ShowMeeting(path.into()));
    }
    fn open_microphone_settings(&mut self) {
        platform::open_microphone_settings();
    }
    fn open_typing_settings(&mut self) {
        platform::open_typing_settings();
    }
    fn open_translation_settings(&mut self) {
        tell(News::SetUpTranslation);
    }
}

/// Pressing the button, and where it is. Places are of its centre, on the desktop.
#[derive(Default)]
struct Mouse {
    pressed: Cell<bool>,
    dragged: Cell<bool>,
    /// Which button it is on, from the lowest up.
    at: Cell<usize>,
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
    meetings: Meetings,
    people: People,
    translation: Translation,
    folder: Folder,
    settings: RefCell<Settings>,
    startup: platform::Startup,
    /// The file of this app, as it was at the start: an update can rename it.
    program: PathBuf,
    can_update: bool,
    /// Another one is to be started once this one has ended.
    restarts: Cell<bool>,
    begin: Instant,
    mouse: Mouse,
    /// Of the lowest button.
    centre: Cell<(i32, i32)>,
    /// How wide each button is now, with its pill, in logical pixels.
    reach: RefCell<Vec<f32>>,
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

/// Returns the program to start now, after an update.
pub fn run(test: Option<Test>) -> Result<Option<PathBuf>, slint::PlatformError> {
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

    let updater = if test.is_none() { Updater::new(&program, &data).map(Arc::new) } else { None };
    if updater.is_some() && settings.last_version.as_deref() != Some(updater::VERSION) {
        platform::new_version_starts();
        settings.last_version = Some(updater::VERSION.into());
        folder.save_settings(&settings);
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
    let (meeting_folder, meeting_draft) = (documents.join("Say It Down"), folder.0.join("meeting.json"));
    // If the app was gone in the middle of a meeting
    let recovered = recover(&meeting_draft);
    let people = People::open(folder.0.join(VOICES), settings.remember_voices);
    people.tidy(&meeting_folder);
    let can_update = updater.is_some();
    let machine = Machine {
        microphone,
        dictation,
        typist,
        interpreter: Interpreter::new(|result| tell(News::Interpreted(result))),
        store,
        updater,
        meeting: None,
        meeting_sources: [source, others],
        meeting_folder,
        meeting_draft,
        people: people.clone(),
    };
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
        meetings: Meetings::default(),
        people,
        translation: Translation::new(&folder.0),
        folder,
        settings: RefCell::new(settings),
        startup,
        program,
        can_update,
        restarts: Cell::new(false),
        begin: Instant::now(),
        mouse: Mouse::default(),
        centre: Cell::new((0, 0)),
        reach: RefCell::default(),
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
    app.use_pairs();
    app.controller.borrow_mut().set_keeps_updated(app.settings.borrow().keep_updated);
    app.connect();
    if let Some(path) = recovered {
        app.controller.borrow_mut().meeting_recovered(path);
    }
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
    result?;
    Ok(app.restarts.get().then(|| app.program.clone()))
}

impl App {
    fn connect(&self) {
        let button = &self.button;
        forward!(button, on_pressed, |app, at, on_disc| app.press(at as usize, on_disc));
        forward!(button, on_moved, |app| app.drag());
        forward!(button, on_released, |app| app.release());
        forward!(button, on_cancelled, |app| app.release());
        forward!(button, on_activated, |app, at| app.control(|c| c.click(at as usize)));
        forward!(button, on_action_clicked, |app, at| app.control(|c| c.act(at as usize)));
        forward!(button, on_menu_requested, |app, at| {
            app.open_settings();
            app.show_pairs_page(at > 0);
        });
        forward!(button, on_reach_changed, |app, at, reach| {
            if let Some(known) = app.reach.borrow_mut().get_mut(at as usize) {
                *known = reach;
            }
            app.update_hit_area();
        });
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
            forward!(tray, on_meetings_clicked, |app| app.open_meetings());
            forward!(tray, on_stop_clicked, |app| app.control(|c| c.stop_meeting()));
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
            if self.controller.borrow().is_live() {
                self.button.set_level(level);
            }
            return;
        }
        match news {
            News::ShowMeeting(path) => {
                self.open_meetings();
                return self.choose_meeting(path);
            }
            News::Restart => {
                self.restarts.set(true);
                return quit();
            }
            News::Import(path) => return self.control(|c| c.import(path)),
            News::Meetings(all) => return self.meetings_listed(all),
            News::MeetingRead(path, lines) => return self.meeting_read(path, lines),
            News::Exported(path, result) => return self.exported(&path, result),
            News::Deleted(path, result) => return self.deleted(&path, result),
            News::Translation(outcome) => return self.translated(outcome),
            News::ServiceTried(service, purpose, result) => return self.service_tried(service, purpose, result),
            News::SetUpTranslation => {
                self.open_settings();
                return self.set_up_service(Purpose::Dictation);
            }
            News::Meeting(progress) => {
                self.meeting_goes_on(&progress);
                return self.control(|c| c.meeting_goes_on(progress));
            }
            _ => {}
        }
        self.control(|c| match news {
            News::Level(_)
            | News::ShowMeeting(_)
            | News::Import(_)
            | News::Meetings(_)
            | News::MeetingRead(..)
            | News::Exported(..)
            | News::Deleted(..)
            | News::Translation(_)
            | News::ServiceTried(..)
            | News::SetUpTranslation
            | News::Restart
            | News::Meeting(_) => {}
            News::VoicePrintsDownloaded(result) => c.voice_prints_downloaded(result),
            News::MicrophoneStopped(problem) => c.microphone_stopped(problem),
            News::Heard(heard) => c.heard(heard),
            News::Interpreted(result) => c.translated(result),
            News::Progress(file, done, total) => c.download_progress(file, done, total),
            News::Downloaded(voice, result) => c.downloaded(voice, result),
            News::UpdatesChecked(asked, models, app) => c.updates_checked(asked, models, app),
            News::AppInstalled(result) => c.app_installed(result),
            News::Press(Press::Works(works)) => c.shortcut_works(works),
            News::Press(Press::Down) => {
                self.shortcut_talks.set(self.settings.borrow().push_to_talk || c.is_in_meeting());
                if self.shortcut_talks.get() { c.hold_keys() } else { c.toggle() }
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
        let language = platform::keyboard_language();
        self.keep_earlier_choice(&language.clone().unwrap_or_else(platform::default_language));
        self.control(|c| c.tick(self.begin.elapsed(), language));
    }

    fn render(&self) {
        let controller = self.controller.borrow();
        let views = controller.views();
        show(&self.button, &views);
        if self.reach.borrow().len() != views.len() {
            self.reach.borrow_mut().resize(views.len(), self.button.get_round());
            if self.placed.get() {
                self.settle(true);
            }
        }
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
        drop(controller);
        self.render_meetings();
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

    fn press(&self, at: usize, on_disc: bool) {
        let mouse = &self.mouse;
        mouse.at.set(at);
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
            self.control(|c| c.hold_button(at));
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
            self.control(|c| c.click(mouse.at.get()));
        }
    }

    // Place ------------------------------------------------------------------------------------------------------------

    /// How large a logical pixel is on the desktop.
    fn scale(&self) -> f32 {
        if platform::DESKTOP_IN_POINTS { 1.0 } else { self.button.window().scale_factor() }
    }

    /// How far the highest button is above the lowest, in logical pixels.
    fn stack(&self) -> f32 {
        self.reach.borrow().len().saturating_sub(1) as f32 * self.button.get_step()
    }

    fn move_to(&self, x: i32, y: i32) {
        self.centre.set((x, y));
        let window = self.button.window();
        let width = window.size().to_logical(window.scale_factor()).width;
        let above = self.button.get_margin() + self.button.get_round() / 2.0 + self.stack();
        let (left, top) = (x - (width * self.scale() / 2.0) as i32, y - (above * self.scale()) as i32);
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
        let gap = ((self.button.get_round() / 2.0 + EDGE_GAP) * self.scale()).round() as i32;
        // The first time, a little above the lower right corner
        let y = if at_start && saved.is_none() { area.bottom - 3 * gap } else { y };
        let on_left = x < (area.left + area.right) / 2;
        let to = if on_left { area.left + gap } else { area.right - gap };
        let highest = area.top + gap + (self.stack() * self.scale()).round() as i32;
        let y = y.min(area.bottom - gap).max(highest);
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
        /// For the shadow.
        const AROUND: f32 = 10.0;
        const BELOW: f32 = 12.0;
        let button = &self.button;
        let scale = self.scale();
        let pixels = |logical: f32| (logical * scale).round() as i32;
        let (round, on_left, highest) = (button.get_round(), button.get_on_left(), button.get_margin() + self.stack());
        let middle = button.window().size().to_logical(button.window().scale_factor()).width / 2.0;
        let area = |(i, reach): (usize, &f32)| {
            let top = highest - i as f32 * button.get_step();
            let (left, right) =
                if on_left { (middle - round / 2.0, middle - round / 2.0 + reach) } else { (middle + round / 2.0 - reach, middle + round / 2.0) };
            Area { left: pixels(left - AROUND), top: pixels(top - AROUND), right: pixels(right + AROUND), bottom: pixels(top + round + BELOW) }
        };
        let areas: Vec<_> = self.reach.borrow().iter().enumerate().map(area).collect();
        button.window().with_winit_window(|w| platform::set_hit_area(w, &areas));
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
            window.set_version(updater::VERSION.into());
            window.set_can_update(self.can_update);
            window.set_updates_silently(platform::UPDATES_SILENTLY);
            window.set_has_meetings(self.has_meetings);
            forward!(window, on_meetings_clicked, |app| app.open_meetings());
            forward!(window, on_push_to_talk_changed, |app, on| {
                app.change_settings(|s| s.push_to_talk = on);
                app.control(|c| c.set_push_to_talk(on));
            });
            self.prepare_pairs(&window);
            forward!(window, on_start_at_login_changed, |app, on| {
                app.startup.set(on, &app.program);
                app.change_settings(|s| s.start_at_login = Some(on));
            });
            forward!(window, on_keep_updated_changed, |app, on| {
                app.change_settings(|s| s.keep_updated = on);
                app.controller.borrow_mut().set_keeps_updated(on);
            });
            forward!(window, on_remember_voices_changed, |app, on| {
                app.change_settings(|s| s.remember_voices = on);
                app.people.remember(app.folder.0.join(VOICES), on);
                app.show_people();
            });
            forward!(window, on_forget_clicked, |app, name| {
                app.people.forget(&name);
                app.show_people();
            });
            forward!(window, on_update_clicked, |app| app.control(|c| c.check_updates()));
            forward!(window, on_quit_clicked, |_app| quit());
            forward!(window, on_closed, |app| app.close_settings());
            *self.settings_window.borrow_mut() = Some(window);
        }
        let window = self.settings_window.borrow();
        let window = window.as_ref().unwrap();
        window.set_push_to_talk(self.settings.borrow().push_to_talk);
        window.set_remember_voices(self.settings.borrow().remember_voices);
        window.set_start_at_login(self.startup.is_on());
        window.set_keep_updated(self.settings.borrow().keep_updated);
        self.render_pairs();
        window.global::<Theme>().set_animated(platform::is_animated());
        if let Err(e) = window.show() {
            eprintln!("settings: {e}");
        }
        bring_to_front(window);
        self.show_people();
    }

    fn use_meeting_language(&self) {
        let language = self.settings.borrow().meeting_language.as_ref().map(|tag| Language::new(tag, "")).filter(|l| l.voice().is_some());
        self.controller.borrow_mut().set_meeting_language(language);
    }

    fn close_settings(&self) {
        if let Some(window) = &*self.settings_window.borrow() {
            let _ = window.hide();
        }
    }

    /// Whose voices are kept, in the settings.
    fn show_people(&self) {
        if let Some(window) = &*self.settings_window.borrow() {
            window.set_people(ModelRc::new(VecModel::from_iter(self.people.names().into_iter().map(slint::SharedString::from))));
        }
    }

    fn change_settings(&self, change: impl FnOnce(&mut Settings)) {
        let mut settings = self.settings.borrow_mut();
        change(&mut settings);
        self.folder.save_settings(&settings);
    }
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

/// One view for each round button, from the lowest up.
pub fn show(button: &FloatingButton, views: &[View]) {
    let state = |view: &View| ButtonState {
        symbol: match view.icon {
            Icon::Mic => Symbol::Mic,
            Icon::MicOff => Symbol::MicOff,
            Icon::Stop => Symbol::Stop,
            Icon::Download => Symbol::Download,
            Icon::Alert => Symbol::Alert,
            Icon::Check => Symbol::Check,
        },
        label: view.label.as_str().into(),
        heading: view.title.as_str().into(),
        detail: view.detail.as_str().into(),
        speech: view.speech.as_str().into(),
        right_to_left: view.right_to_left,
        wants_open: view.open,
        listening: view.listening,
        problem: view.problem,
        progress: view.progress.unwrap_or(-1.0),
        action: view.action.into(),
        purpose: view.purpose.into(),
    };
    let shown = button.get_buttons();
    if let Some(shown) = shown.as_any().downcast_ref::<VecModel<ButtonState>>() {
        // Those that stay go on as they are, such as open under the mouse
        while shown.row_count() > views.len() {
            shown.remove(shown.row_count() - 1);
        }
        for (i, new) in views.iter().map(state).enumerate() {
            match shown.row_data(i) {
                Some(old) if old == new => {}
                Some(_) => shown.set_row_data(i, new),
                None => shown.push(new),
            }
        }
    } else {
        button.set_buttons(ModelRc::new(VecModel::from_iter(views.iter().map(state))));
    }
    if !views.iter().any(|v| v.listening) {
        button.set_level(0.0);
    }
}
