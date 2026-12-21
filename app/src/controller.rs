//! Connects the keyboard language, the models, the microphone and the typing, and decides what the button shows.
//! Everything here runs on one thread and is told the time, so that it can be tested without a computer around it.

use crate::models::{Problem, Updated};
use crate::speech::Heard;
use crate::voices::{Language, Voice};
use std::collections::HashMap;
use std::time::Duration;

const UPDATE_EVERY: Duration = Duration::from_secs(24 * 3600);
/// So that passing through a language on the way to another does not download it.
const BEFORE_DOWNLOAD: Duration = Duration::from_millis(900);
/// A shorter hold is taken for a click by someone who does not know they must hold.
const TAP: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Icon {
    Mic,
    MicOff,
    Stop,
    Download,
    Alert,
    Check,
}

/// Why text cannot be typed now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Blocked {
    /// The active window belongs to an app that runs as administrator.
    Administrator,
    /// The system asks the user to allow us to type.
    Permission,
}

/// Everything the floating button shows at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub icon: Icon,
    pub label: String,
    pub title: String,
    pub detail: String,
    /// The live words. They take the place of title and detail, and the newest must stay visible.
    pub speech: String,
    pub right_to_left: bool,
    /// Whether the pill is open; it also opens under the mouse.
    pub open: bool,
    /// Sound comes from the microphone: the user can speak.
    pub listening: bool,
    pub problem: bool,
    /// From 0 to 1 while downloading.
    pub progress: Option<f32>,
    /// The button inside the pill, such as "Retry".
    pub action: &'static str,
    /// What a click on the round button does, for screen readers.
    pub purpose: &'static str,
}

impl View {
    fn new(icon: Icon, label: &str, title: impl Into<String>, detail: impl Into<String>) -> View {
        View {
            icon,
            label: label.into(),
            title: title.into(),
            detail: detail.into(),
            speech: String::new(),
            right_to_left: false,
            open: false,
            listening: false,
            problem: false,
            progress: None,
            action: "",
            purpose: "Dictate",
        }
    }
}

/// The rest of the app, as the controller uses it. Nothing here may block.
pub trait Devices {
    fn start_microphone(&mut self) -> Result<(), String>;
    /// The last samples still come, then `microphone_stopped`.
    fn stop_microphone(&mut self);

    fn prepare(&mut self, voice: Voice);
    fn start_speech(&mut self, voice: Voice);
    fn switch_speech(&mut self, voice: Voice);
    fn stop_speech(&mut self);
    fn refresh_models(&mut self, files: Vec<String>);

    fn is_installed(&self, file: &str) -> bool;
    fn forget_model(&mut self, file: &str);
    /// Reports back with `download_progress` and `downloaded`.
    fn download(&mut self, voice: Voice);
    /// Reports back with `updates_checked`.
    fn check_updates(&mut self, asked: bool);

    fn type_text(&mut self, text: String);
    /// Why typed text is still waiting, if it is.
    fn blocked(&self) -> Option<Blocked>;

    fn open_microphone_settings(&mut self);
    fn open_typing_settings(&mut self);
}

/// A model being downloaded, or one whose download failed.
#[derive(Default)]
struct Download {
    done: u64,
    total: u64,
    problem: Option<(String, &'static str)>,
    can_retry: bool,
}

/// What the button in the pill does.
#[derive(Clone, Debug, PartialEq)]
enum Action {
    Retry,
    MicrophoneSettings,
    TypingSettings,
}

/// A message that is shown for a while.
struct Notice {
    view: View,
    until: Duration,
    action: Option<Action>,
}

/// The state of the shortcut. The keys are the ones the user sees, such as "Ctrl+Alt+Space".
pub struct Shortcut {
    pub keys: &'static str,
    /// None until the system has answered.
    pub works: Option<bool>,
}

pub struct Controller<D: Devices> {
    pub devices: D,
    now: Duration,
    shortcut: Shortcut,
    push_to_talk: bool,

    language: Language,
    voice: Option<Voice>,
    language_since: Duration,
    /// The user clicked: download without waiting.
    download_now: bool,
    downloads: HashMap<&'static str, Download>,
    last_update_check: Option<Duration>,

    listening: bool,
    /// Sound comes from the microphone. Over a remote desktop or Bluetooth it can take a second after the start.
    sound_comes: bool,
    finishing: bool,
    hearing: String,
    /// The microphone was told to stop and has not yet; whether to start it again then.
    microphone_stopping: bool,
    start_again: bool,
    /// Since when the user holds the shortcut or the button to talk; None if they don't, or if we were already listening.
    held_since: Option<Duration>,
    holding_keys: bool,
    pressed_unready: bool,
    /// The finished sentences while the shortcut is held: they can be typed only once its keys are up.
    unwritten: String,
    notice: Option<Notice>,
}

impl<D: Devices> Controller<D> {
    pub fn new(devices: D, language: Language, shortcut: Shortcut, push_to_talk: bool) -> Controller<D> {
        let mut controller = Controller {
            devices,
            now: Duration::ZERO,
            shortcut,
            push_to_talk,
            language: Language::new("", ""),
            voice: None,
            language_since: Duration::ZERO,
            download_now: false,
            downloads: HashMap::new(),
            last_update_check: None,
            listening: false,
            sound_comes: false,
            finishing: false,
            hearing: String::new(),
            microphone_stopping: false,
            start_again: false,
            held_since: None,
            holding_keys: false,
            pressed_unready: false,
            unwritten: String::new(),
            notice: None,
        };
        controller.set_language(language);
        controller
    }

    /// Call several times a second, with the time since the start and the keyboard language, if the active window says it.
    pub fn tick(&mut self, now: Duration, language: Option<Language>) {
        self.now = now;
        if let Some(language) = language
            && language.tag != self.language.tag
        {
            self.set_language(language);
        }
        if let Some(voice) = self.voice.clone()
            && !self.devices.is_installed(voice.file)
            && !self.downloads.contains_key(voice.file)
            && (self.download_now || now - self.language_since >= BEFORE_DOWNLOAD)
        {
            self.download(voice);
        }
        if self.last_update_check.is_none_or(|last| now - last >= UPDATE_EVERY) {
            self.last_update_check = Some(now);
            self.devices.check_updates(false);
        }
        if self.notice.as_ref().is_some_and(|n| now >= n.until) {
            self.notice = None;
        }
    }

    // Settings -----------------------------------------------------------------------------------------------------

    pub fn set_push_to_talk(&mut self, on: bool) {
        if on != self.push_to_talk {
            self.stop_listening();
            self.push_to_talk = on;
        }
    }

    pub fn shortcut_works(&mut self, works: bool) {
        self.shortcut.works = Some(works);
        if !works {
            let how = if self.push_to_talk { "Hold" } else { "Click" };
            let title = format!("Can't use {}", self.shortcut.keys);
            let view = View::new(Icon::Alert, &self.label(), title, format!("Another app may use it. {how} this button to talk."));
            self.tell(view, 8, None);
        }
    }

    fn how_to_start(&self) -> String {
        let keys = self.shortcut.keys;
        match (self.push_to_talk, self.shortcut.works == Some(true)) {
            (true, true) => format!("Hold {keys} to talk"),
            (true, false) => "Hold to talk".into(),
            (false, true) => format!("Click or press {keys}"),
            (false, false) => "Click to speak".into(),
        }
    }

    // Language -----------------------------------------------------------------------------------------------------

    fn set_language(&mut self, language: Language) {
        let voice = language.voice();
        self.language = language;
        self.language_since = self.now;
        self.download_now = false;
        if voice.is_some() && voice == self.voice {
            return; // another region of the same language
        }
        self.voice = voice.clone();
        self.notice = None;
        match voice {
            None => {
                self.stop_listening();
                self.show_unsupported();
            }
            Some(voice) if self.devices.is_installed(voice.file) => {
                if self.listening {
                    self.devices.switch_speech(voice)
                } else {
                    self.devices.prepare(voice)
                }
            }
            Some(_) => self.stop_listening(),
        }
    }

    fn show_unsupported(&mut self) {
        let view = self.unsupported();
        self.tell(view, 6, None);
    }

    fn unsupported(&self) -> View {
        View::new(Icon::MicOff, &self.label(), format!("{} isn't supported", self.language.name), "There is no speech model for it")
    }

    fn label(&self) -> String {
        self.voice.as_ref().map_or_else(|| self.language.label(), |v| v.label.clone())
    }

    pub fn language_name(&self) -> &str {
        self.voice.as_ref().map_or(&self.language.name, |v| v.name)
    }

    // Listening ----------------------------------------------------------------------------------------------------

    /// Whether the user can speak now.
    pub fn is_recording(&self) -> bool {
        self.listening && self.sound_comes
    }

    /// The first sound came from the microphone.
    pub fn sound_came(&mut self) {
        self.sound_comes = self.listening;
    }

    /// The user began to hold the shortcut or the round button to talk.
    pub fn hold(&mut self, with_keys: bool) {
        self.holding_keys = with_keys;
        self.pressed_unready = !self.is_ready();
        if self.listening || (self.pressed_unready && !with_keys) {
            return; // the user may be about to drag the button
        }
        self.held_since = Some(self.now);
        self.start_again = self.microphone_stopping;
        self.try_listen();
    }

    /// They let go, or turned out to be dragging the button.
    pub fn let_go(&mut self, dragged: bool) {
        if self.pressed_unready && !self.holding_keys && !dragged && !self.is_ready() {
            self.try_listen(); // retries a download, or says what is wrong
        }
        let tapped = self.listening && self.held_since.is_some_and(|since| self.now - since < TAP);
        let too_early = self.listening && self.held_since.is_some() && !self.sound_comes;
        self.held_since = None;
        self.start_again = false;
        self.stop_listening();
        if tapped && !dragged {
            let what = if self.holding_keys { self.shortcut.keys } else { "the button" };
            let view = View::new(Icon::Mic, &self.label(), "Keep holding while you talk", format!("Let go of {what} to stop"));
            self.tell(view, 4, None);
        } else if too_early && !dragged {
            let view = View::new(Icon::Mic, &self.label(), "The microphone was still starting", "Speak when you see “Recording…”");
            self.tell(view, 4, None);
        }
        self.holding_keys = false;
    }

    /// A click on the round button, or a press of the shortcut, without push to talk.
    pub fn toggle(&mut self) {
        if self.listening { self.stop_listening() } else { self.try_listen() }
    }

    fn is_ready(&self) -> bool {
        self.voice.as_ref().is_some_and(|v| !self.downloads.contains_key(v.file) && self.devices.is_installed(v.file))
    }

    fn try_listen(&mut self) {
        if self.microphone_stopping {
            return;
        }
        let Some(voice) = self.voice.clone() else { return self.show_unsupported() };
        if let Some(download) = self.downloads.get(voice.file) {
            if download.can_retry {
                self.download(voice);
            }
        } else if self.devices.is_installed(voice.file) {
            self.start_listening(voice);
        } else {
            self.download_now = true;
        }
    }

    fn start_listening(&mut self, voice: Voice) {
        self.notice = None;
        self.hearing.clear();
        self.unwritten.clear();
        self.listening = true;
        self.sound_comes = false;
        self.devices.start_speech(voice);
        if let Err(problem) = self.devices.start_microphone() {
            self.microphone_stopped(Some(problem));
        }
    }

    fn stop_listening(&mut self) {
        if self.listening {
            self.listening = false;
            self.finishing = true;
            self.microphone_stopping = true;
            self.devices.stop_microphone();
        }
    }

    pub fn microphone_stopped(&mut self, problem: Option<String>) {
        self.listening = false;
        self.microphone_stopping = false;
        self.finishing = true;
        self.devices.stop_speech();
        if let Some(problem) = problem {
            eprintln!("microphone: {problem}");
            let mut view = View::new(Icon::Alert, &self.label(), "Can't use the microphone", "Is it connected and allowed?");
            view.problem = true;
            view.action = "Settings";
            self.tell(view, 15, Some(Action::MicrophoneSettings));
        } else if self.start_again {
            self.try_listen();
        }
        self.start_again = false;
    }

    pub fn heard(&mut self, heard: Heard) {
        match heard {
            Heard::Said(voice, mut text) => {
                if voice.spaced {
                    text.push(' ');
                }
                if self.holding_keys {
                    self.unwritten += &text;
                }
                self.devices.type_text(text);
            }
            Heard::Hearing(words) => self.hearing = words,
            Heard::Stopped => {
                self.finishing = false;
                self.hearing.clear();
                self.unwritten.clear();
            }
            Heard::Failed(voice, reason) => {
                eprintln!("{}: {reason}", voice.file);
                self.stop_listening();
                if !self.downloads.contains_key(voice.file) {
                    let problem = Some((format!("{} model is damaged", voice.name), "Download it again to use it"));
                    self.downloads.insert(voice.file, Download { problem, can_retry: true, ..Download::default() });
                    self.devices.forget_model(voice.file);
                }
            }
        }
    }

    // Models -------------------------------------------------------------------------------------------------------

    fn download(&mut self, voice: Voice) {
        self.download_now = false;
        self.downloads.insert(voice.file, Download::default());
        self.devices.download(voice);
    }

    pub fn download_progress(&mut self, file: &str, done: u64, total: u64) {
        if let Some(download) = self.downloads.get_mut(file) {
            (download.done, download.total) = (done, total);
        }
    }

    pub fn downloaded(&mut self, voice: Voice, result: Result<(), Problem>) {
        let Err(problem) = result else {
            self.downloads.remove(voice.file);
            if let Some(current) = self.voice.clone().filter(|v| v.file == voice.file) {
                let view = View::new(Icon::Check, &current.label, format!("{} is ready", current.name), self.how_to_start());
                self.devices.prepare(current);
                self.tell(view, 5, None);
            }
            return;
        };
        eprintln!("{}: {problem}", voice.file);
        let (title, advice, can_retry) = match problem {
            Problem::Unreadable(_) => (format!("{} needs a newer Say It Down", voice.name), "Its speech model has a new format", false),
            Problem::Disk(_) => (format!("Couldn't download {}", voice.name), "Check the free space on your disk", true),
            Problem::Network(_) => (format!("Couldn't download {}", voice.name), "Check your internet connection", true),
        };
        self.downloads.insert(voice.file, Download { problem: Some((title, advice)), can_retry, ..Download::default() });
    }

    /// The user asks for newer models.
    pub fn check_updates(&mut self) {
        self.last_update_check = Some(self.now);
        let view = View::new(Icon::Download, &self.label(), "Checking for updates…", "");
        self.tell(view, 60, None);
        self.devices.check_updates(true);
    }

    pub fn updates_checked(&mut self, asked: bool, result: Result<Updated, Problem>) {
        let (icon, title, detail, seconds, problem) = match result {
            Ok(updated) if !updated.files.is_empty() => {
                self.devices.refresh_models(updated.files);
                if let Some(voice) = self.voice.clone().filter(|v| !self.listening && self.devices.is_installed(v.file)) {
                    self.devices.prepare(voice);
                }
                (Icon::Check, "Speech models updated", "", 4, false)
            }
            Ok(updated) if asked && updated.needs_newer_app => (Icon::Alert, "A newer model is available", "It needs a newer Say It Down", 6, false),
            Ok(_) if asked => (Icon::Check, "Speech models are up to date", "", 4, false),
            Err(problem) => {
                eprintln!("updates: {problem}");
                if !asked {
                    return;
                }
                (Icon::Alert, "Couldn't check for updates", "Check your internet connection", 6, true)
            }
            Ok(_) => return,
        };
        let mut view = View::new(icon, &self.label(), title, detail);
        view.problem = problem;
        self.tell(view, seconds, None);
    }

    // What the button shows ----------------------------------------------------------------------------------------

    fn tell(&mut self, mut view: View, seconds: u64, action: Option<Action>) {
        view.open = true;
        self.notice = Some(Notice { view, until: self.now + Duration::from_secs(seconds), action });
    }

    /// The button in the pill was clicked.
    pub fn act(&mut self) {
        match self.shown().1 {
            Some(Action::Retry) => {
                if let Some(voice) = self.voice.clone() {
                    self.download(voice);
                }
            }
            Some(Action::MicrophoneSettings) => self.devices.open_microphone_settings(),
            Some(Action::TypingSettings) => self.devices.open_typing_settings(),
            None => {}
        }
    }

    pub fn view(&self) -> View {
        self.shown().0
    }

    fn shown(&self) -> (View, Option<Action>) {
        let label = self.label();
        let held = self.held_since.is_some();
        // A held button has nothing to click to stop
        let recording = if held || !self.listening { Icon::Mic } else { Icon::Stop };

        if let Some(blocked) = self.devices.blocked() {
            let (title, detail, action) = match blocked {
                Blocked::Administrator => ("Can't type into this app", "It runs as administrator. Click another app.", None),
                Blocked::Permission => ("Allow Say It Down to type", "Your text waits until you do", Some(Action::TypingSettings)),
            };
            if self.listening || self.finishing || action.is_some() {
                let mut view = View::new(recording, &label, title, detail);
                (view.open, view.listening, view.purpose) = (true, self.is_recording(), "Stop dictation");
                view.action = if action.is_some() { "Settings" } else { "" };
                return (view, action);
            }
        }

        if self.listening || (self.finishing && self.notice.is_none()) {
            let name = self.language_name();
            let (title, detail) = match (self.listening, held) {
                (true, _) if !self.sound_comes => ("One moment…", "The microphone is starting".into()),
                (true, true) => ("Recording…", format!("Speak {name}, let go to stop")),
                (true, false) => ("Recording…", format!("Speak {name}")),
                (false, _) => ("Finishing…", String::new()),
            };
            let mut view = View::new(recording, &label, title, detail);
            view.speech = format!("{}{}", self.unwritten, self.hearing);
            view.open = self.listening || !view.speech.is_empty();
            view.listening = self.is_recording();
            view.right_to_left = self.voice.as_ref().is_some_and(|v| v.right_to_left);
            view.purpose = "Stop dictation";
            return (view, None);
        }

        if let Some(notice) = &self.notice {
            return (notice.view.clone(), notice.action.clone());
        }

        let Some(voice) = &self.voice else { return (self.unsupported(), None) };

        if let Some(download) = self.downloads.get(voice.file) {
            if let Some((title, advice)) = &download.problem {
                let mut view = View::new(Icon::Alert, &label, title, *advice);
                (view.open, view.problem, view.purpose) = (true, true, "Retry download");
                view.action = if download.can_retry { "Retry" } else { "" };
                return (view, download.can_retry.then_some(Action::Retry));
            }
            let (done, total) = (download.done as f32, download.total as f32);
            let detail = if total == 0.0 {
                "Starting download…".to_string()
            } else if done >= total {
                "Almost ready…".to_string()
            } else {
                format!("Downloading, {:.0} of {:.0} MB", done / 1e6, total / 1e6)
            };
            let mut view = View::new(Icon::Download, &label, format!("{} isn't downloaded yet", voice.name), detail);
            (view.open, view.purpose) = (true, "Downloading");
            view.progress = Some(if total == 0.0 { 0.0 } else { done / total });
            return (view, None);
        }

        if !self.devices.is_installed(voice.file) {
            return (View::new(Icon::Download, &label, format!("{} isn't downloaded yet", voice.name), "Click to download"), None);
        }
        (View::new(Icon::Mic, &label, voice.name, self.how_to_start()), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        log: Vec<String>,
        installed: Vec<String>,
        blocked: Option<Blocked>,
        no_microphone: bool,
    }

    impl Fake {
        fn note(&mut self, what: impl Into<String>) {
            self.log.push(what.into());
        }
    }

    impl Devices for Fake {
        fn start_microphone(&mut self) -> Result<(), String> {
            self.note("mic on");
            if self.no_microphone { Err("none".into()) } else { Ok(()) }
        }
        fn stop_microphone(&mut self) {
            self.note("mic off");
        }
        fn prepare(&mut self, voice: Voice) {
            self.note(format!("prepare {}", voice.code));
        }
        fn start_speech(&mut self, voice: Voice) {
            self.note(format!("start {}", voice.code));
        }
        fn switch_speech(&mut self, voice: Voice) {
            self.note(format!("switch {}", voice.code));
        }
        fn stop_speech(&mut self) {
            self.note("stop");
        }
        fn refresh_models(&mut self, files: Vec<String>) {
            self.note(format!("refresh {}", files.join(" ")));
        }
        fn is_installed(&self, file: &str) -> bool {
            self.installed.iter().any(|f| f == file)
        }
        fn forget_model(&mut self, file: &str) {
            self.installed.retain(|f| f != file);
        }
        fn download(&mut self, voice: Voice) {
            self.note(format!("download {}", voice.file));
        }
        fn check_updates(&mut self, asked: bool) {
            self.note(format!("updates {asked}"));
        }
        fn type_text(&mut self, text: String) {
            self.note(format!("type '{text}'"));
        }
        fn blocked(&self) -> Option<Blocked> {
            self.blocked
        }
        fn open_microphone_settings(&mut self) {
            self.note("microphone settings");
        }
        fn open_typing_settings(&mut self) {
            self.note("typing settings");
        }
    }

    fn english() -> Language {
        Language::new("en-US", "English")
    }

    fn persian() -> Language {
        Language::new("fa-IR", "Persian")
    }

    fn at(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    /// English is installed, one second after the start.
    fn ready(push_to_talk: bool) -> Controller<Fake> {
        let fake = Fake { installed: vec!["en-ru-uk.tzf".into()], ..Fake::default() };
        let mut c = Controller::new(fake, english(), Shortcut { keys: "Ctrl+Alt+Space", works: None }, push_to_talk);
        c.shortcut_works(true);
        c.tick(at(1000), None);
        c.devices.log.clear();
        c
    }

    fn log(c: &mut Controller<Fake>) -> Vec<String> {
        std::mem::take(&mut c.devices.log)
    }

    fn said(c: &mut Controller<Fake>, text: &str) {
        let voice = c.voice.clone().unwrap();
        c.heard(Heard::Said(voice, text.into()));
        c.heard(Heard::Hearing(String::new()));
    }

    #[test]
    fn push_to_talk_records_while_held() {
        for with_keys in [true, false] {
            let mut c = ready(true);
            assert_eq!(c.view().detail, "Hold Ctrl+Alt+Space to talk");
            c.hold(with_keys);
            c.sound_came();
            let view = c.view();
            assert!(view.listening && view.open);
            assert_eq!((view.title.as_str(), view.detail.as_str(), view.icon), ("Recording…", "Speak English, let go to stop", Icon::Mic));
            c.tick(at(3000), None);
            c.heard(Heard::Hearing("Hello".into()));
            assert_eq!(c.view().speech, "Hello");
            c.let_go(false);
            assert!(!c.view().listening);
            c.microphone_stopped(None);
            said(&mut c, "Hello.");
            c.heard(Heard::Stopped);
            assert_eq!(log(&mut c), ["start en", "mic on", "mic off", "stop", "type 'Hello. '"]);
            assert_eq!(c.view().title, "English");
        }
    }

    #[test]
    fn finished_sentences_stay_visible_while_the_keys_are_held() {
        let mut c = ready(true);
        c.hold(true);
        said(&mut c, "One.");
        c.heard(Heard::Hearing("Two".into()));
        assert_eq!(c.view().speech, "One. Two");

        let mut c = ready(true);
        c.hold(false); // the mouse does not keep it from being typed
        said(&mut c, "One.");
        c.heard(Heard::Hearing("Two".into()));
        assert_eq!(c.view().speech, "Two");
    }

    #[test]
    fn says_recording_only_once_sound_comes() {
        for push_to_talk in [true, false] {
            let mut c = ready(push_to_talk);
            for _ in 0..2 {
                if push_to_talk {
                    c.hold(true)
                } else {
                    c.toggle()
                }
                let view = c.view();
                assert_eq!((view.title.as_str(), view.open, view.listening), ("One moment…", true, false));
                c.sound_came();
                let view = c.view();
                assert_eq!((view.title.as_str(), view.open, view.listening), ("Recording…", true, true));
                if push_to_talk {
                    c.let_go(true)
                } else {
                    c.toggle()
                }
                c.sound_came(); // the last samples
                assert!(!c.is_recording());
                c.microphone_stopped(None);
                c.heard(Heard::Stopped);
            }
        }
    }

    #[test]
    fn letting_go_before_sound_comes_is_explained() {
        let mut c = ready(true);
        c.hold(true);
        c.tick(at(1700), None);
        c.let_go(false);
        assert_eq!(c.view().title, "The microphone was still starting");
    }

    #[test]
    fn a_tap_explains_holding_but_a_drag_does_not() {
        let mut c = ready(true);
        c.hold(true);
        c.tick(at(1100), None);
        c.let_go(false);
        assert_eq!(c.view().title, "Keep holding while you talk");
        assert_eq!(c.view().detail, "Let go of Ctrl+Alt+Space to stop");
        c.tick(at(6000), None);
        c.microphone_stopped(None);
        c.heard(Heard::Stopped);
        assert_eq!(c.view().title, "English");

        let mut c = ready(true);
        c.hold(false);
        c.tick(at(1100), None);
        c.let_go(true);
        assert_ne!(c.view().title, "Keep holding while you talk");
    }

    #[test]
    fn holding_again_at_once_starts_as_soon_as_the_microphone_has_stopped() {
        let mut c = ready(true);
        c.hold(true);
        c.tick(at(3000), None);
        c.let_go(false);
        c.hold(true);
        assert!(!c.listening);
        c.microphone_stopped(None);
        assert!(c.listening);
        c.heard(Heard::Stopped); // of the first time
        c.sound_came();
        assert!(c.view().listening);
        assert_eq!(log(&mut c), ["start en", "mic on", "mic off", "stop", "start en", "mic on"]);
    }

    #[test]
    fn without_push_to_talk_a_press_starts_and_the_next_stops() {
        let mut c = ready(false);
        assert_eq!(c.view().detail, "Click or press Ctrl+Alt+Space");
        c.toggle();
        c.sound_came();
        assert_eq!((c.view().detail.as_str(), c.view().icon), ("Speak English", Icon::Stop));
        c.toggle();
        assert!(!c.listening);
        assert_eq!(log(&mut c), ["start en", "mic on", "mic off"]);
    }

    #[test]
    fn changing_the_setting_stops_a_recording() {
        let mut c = ready(false);
        c.toggle();
        c.set_push_to_talk(true);
        assert!(!c.listening);
        c.microphone_stopped(None);
        c.heard(Heard::Stopped);
        assert_eq!(c.view().detail, "Hold Ctrl+Alt+Space to talk");
    }

    #[test]
    fn a_missing_model_is_downloaded_after_a_moment() {
        let mut c = ready(true);
        c.tick(at(2000), Some(persian()));
        assert_eq!(c.view().title, "Persian isn't downloaded yet");
        assert!(log(&mut c).is_empty(), "the user may only be passing through");
        c.tick(at(3000), Some(persian()));
        assert_eq!(log(&mut c), ["download fa.tzf"]);
        c.download_progress("fa.tzf", 14_000_000, 38_000_000);
        assert_eq!(c.view().detail, "Downloading, 14 of 38 MB");
        assert_eq!(c.view().progress, Some(14.0 / 38.0));
        c.hold(true);
        assert!(!c.listening);
        c.let_go(false);

        c.devices.installed.push("fa.tzf".into());
        let voice = persian().voice().unwrap();
        c.downloaded(voice, Ok(()));
        assert_eq!(c.view().title, "Persian is ready");
        assert_eq!(log(&mut c), ["prepare fa"]);
    }

    #[test]
    fn a_failed_download_can_be_retried_but_not_by_dragging() {
        let mut c = ready(true);
        c.tick(at(2000), Some(persian()));
        c.tick(at(3000), None);
        let voice = persian().voice().unwrap();
        c.downloaded(voice.clone(), Err(Problem::Network("offline".into())));
        let view = c.view();
        assert_eq!((view.title.as_str(), view.detail.as_str(), view.action), ("Couldn't download Persian", "Check your internet connection", "Retry"));
        log(&mut c);
        c.hold(false);
        c.let_go(true);
        assert!(log(&mut c).is_empty());
        c.hold(false);
        c.let_go(false);
        assert_eq!(log(&mut c), ["download fa.tzf"]);
        c.downloaded(voice.clone(), Err(Problem::Disk(std::io::Error::other("full"))));
        assert_eq!(c.view().detail, "Check the free space on your disk");
        c.act();
        assert_eq!(log(&mut c), ["download fa.tzf"]);
        c.downloaded(voice, Err(Problem::Unreadable("new".into())));
        assert_eq!((c.view().title.as_str(), c.view().action), ("Persian needs a newer Say It Down", ""));
    }

    #[test]
    fn switching_language_while_speaking_goes_on_in_the_new_one() {
        let mut c = ready(false);
        c.devices.installed.push("fa.tzf".into());
        c.toggle();
        c.tick(at(2000), Some(persian()));
        assert!(c.listening);
        assert_eq!(log(&mut c), ["start en", "mic on", "switch fa"]);
        assert!(c.view().right_to_left);

        c.tick(at(3000), Some(Language::new("cy-GB", "Welsh")));
        assert!(!c.listening);
        c.microphone_stopped(None);
        c.heard(Heard::Stopped);
        assert_eq!(c.view().title, "Welsh isn't supported");
        assert_eq!(c.view().label, "CY");
    }

    #[test]
    fn another_region_of_the_language_changes_nothing() {
        let mut c = ready(false);
        c.toggle();
        c.tick(at(2000), Some(Language::new("en-GB", "English")));
        assert!(c.listening);
        assert_eq!(log(&mut c), ["start en", "mic on"]);
    }

    #[test]
    fn a_microphone_that_does_not_start_is_explained() {
        let mut c = ready(true);
        c.devices.no_microphone = true;
        c.hold(true);
        c.let_go(false);
        c.heard(Heard::Stopped);
        let view = c.view();
        assert_eq!((view.title.as_str(), view.action, view.problem), ("Can't use the microphone", "Settings", true));
        c.act();
        assert_eq!(log(&mut c), ["start en", "mic on", "stop", "microphone settings"]);
        c.hold(true);
        assert_eq!(log(&mut c), ["start en", "mic on", "stop"], "it can be tried again");
    }

    #[test]
    fn a_damaged_model_can_be_downloaded_again() {
        let mut c = ready(false);
        c.toggle();
        c.heard(Heard::Failed(english().voice().unwrap(), "damaged".into()));
        c.microphone_stopped(None);
        c.heard(Heard::Stopped);
        assert_eq!(c.view().title, "English model is damaged");
        log(&mut c);
        c.act();
        assert_eq!(log(&mut c), ["download en-ru-uk.tzf"]);
    }

    #[test]
    fn says_why_text_is_not_typed() {
        let mut c = ready(false);
        c.toggle();
        c.sound_came();
        c.devices.blocked = Some(Blocked::Administrator);
        assert_eq!(c.view().title, "Can't type into this app");
        assert!(c.view().listening);

        let mut c = ready(false);
        c.devices.blocked = Some(Blocked::Permission);
        assert_eq!((c.view().title.as_str(), c.view().action), ("Allow Say It Down to type", "Settings"));
        c.act();
        assert_eq!(log(&mut c), ["typing settings"]);
    }

    #[test]
    fn checks_for_updates_at_the_start_daily_and_when_asked() {
        let fake = Fake { installed: vec!["en-ru-uk.tzf".into()], ..Fake::default() };
        let mut c = Controller::new(fake, english(), Shortcut { keys: "", works: None }, true);
        c.tick(at(150), None);
        c.tick(at(300), None);
        c.updates_checked(false, Ok(Updated::default()));
        assert_eq!(c.view().title, "English", "silent when nothing changed");
        c.updates_checked(false, Err(Problem::Network("offline".into())));
        assert_eq!(c.view().title, "English", "silent when offline");
        c.tick(at(24 * 3600 * 1000 + 200), None);
        assert_eq!(log(&mut c), ["prepare en", "updates false", "updates false"]);

        c.check_updates();
        assert_eq!(c.view().title, "Checking for updates…");
        c.updates_checked(true, Ok(Updated { files: vec!["en-ru-uk.tzf".into()], needs_newer_app: false }));
        assert_eq!(c.view().title, "Speech models updated");
        assert_eq!(log(&mut c), ["updates true", "refresh en-ru-uk.tzf", "prepare en"]);
    }

    #[test]
    fn says_when_the_shortcut_does_not_work() {
        let mut c = ready(true);
        c.shortcut_works(false);
        assert_eq!(c.view().title, "Can't use Ctrl+Alt+Space");
        c.tick(at(20_000), None);
        assert_eq!(c.view().detail, "Hold to talk");
    }
}
