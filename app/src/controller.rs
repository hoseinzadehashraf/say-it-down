//! Connects the keyboard language, the models, the microphone and the typing, and decides what the button shows.
//! Everything here runs on one thread and is told the time, so that it can be tested without a computer around it.

use crate::meeting::{End, Progress, Side};
use crate::models::{Problem, Updated, VOICE_PRINTS, voice_prints};
use crate::speech::Heard;
use crate::transcripts::name_of;
use crate::updater::APP;
use crate::voices::{Language, Voice};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

const UPDATE_EVERY: Duration = Duration::from_secs(24 * 3600);
/// So that passing through a language on the way to another does not download it.
const BEFORE_DOWNLOAD: Duration = Duration::from_millis(900);
/// A shorter hold is taken for a click by someone who does not know they must hold.
const TAP: Duration = Duration::from_millis(400);
/// What a meeting is written from, and where to.
#[derive(Clone, Debug, PartialEq)]
pub enum What {
    New,
    /// Goes on in the text of an earlier one.
    Onto(PathBuf),
    /// A recording, into a new text.
    Import(PathBuf),
}

/// How long the pill stays open when a meeting starts, or has a problem. It can last for hours.
const MEETING_SHOWN: Duration = Duration::from_secs(8);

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
    /// Reports back with `updates_checked`. `app`: also looks for a newer version of the app itself.
    fn check_updates(&mut self, asked: bool, app: bool);
    /// Whether a new version of the app can be installed without a question to the user.
    fn updates_silently(&self) -> bool;
    /// Installs the version that the check found. Reports back with `download_progress` and `app_installed`.
    fn install_update(&mut self);
    /// Ends this app and starts the installed one.
    fn restart(&mut self);
    /// Where the user can download the app.
    fn open_downloads(&mut self);

    fn type_text(&mut self, text: String);
    /// Reports back with `translated`, once for each text and in the same order.
    fn translate(&mut self, text: String, to: &Voice);
    /// Why typed text is still waiting, if it is.
    fn blocked(&self) -> Option<Blocked>;

    /// The model that tells voices apart in a meeting.
    fn has_voice_prints(&self) -> bool;
    /// Reports back with `download_progress` and `voice_prints_downloaded`.
    fn download_voice_prints(&mut self);
    /// Reports back with `meeting_goes_on`.
    fn start_meeting(&mut self, voice: Voice, what: What);
    /// The rest is still written, and then `Progress::Ended` comes.
    fn stop_meeting(&mut self);

    fn open_microphone_settings(&mut self);
    fn open_typing_settings(&mut self);
    /// Where the service for the translation is set up.
    fn open_translation_settings(&mut self);
    /// In the window with all meetings.
    fn show_meeting(&mut self, path: &Path);
}

/// A meeting that is being written into a file.
struct Meeting {
    voice: Voice,
    since: Duration,
    /// Only of a recording: how much of it is written, and how long it is if that is known. In seconds.
    read: Option<(f32, Option<f32>)>,
    /// Until when the pill stays open by itself.
    shown_until: Duration,
    ending: bool,
    /// None until the writing begins.
    path: Option<PathBuf>,
    /// The last line that was written.
    latest: String,
    /// Of `Side::BOTH`.
    hears: [bool; 2],
    saves: bool,
}

impl Meeting {
    /// Of a recording whose length is known.
    fn progress(&self) -> Option<f32> {
        self.read.and_then(|(until, length)| Some((until / length?).min(1.0)))
    }
}

/// A model being downloaded, or one whose download failed.
#[derive(Default)]
struct Download {
    done: u64,
    total: u64,
    problem: Option<(String, &'static str)>,
    can_retry: bool,
}

/// A newer version of the app.
#[derive(Clone, Debug, PartialEq)]
enum Newer {
    Found(String),
    /// `shown`: the user asked for it, and sees how far it is.
    Installing {
        version: String,
        shown: bool,
    },
    /// It is used from the next start.
    Installed(String),
}

/// What the button in the pill does.
#[derive(Clone, Debug, PartialEq)]
enum Action {
    Retry,
    MicrophoneSettings,
    TypingSettings,
    TranslationSettings,
    ShowMeeting,
    CancelMeeting,
    UpdateApp,
    Restart,
    OpenDownloads,
}

const TRANSLATION_GOES_ON: &str = "The translation is still going on";

/// A sentence that is not typed yet, because it or one before it is still being translated.
struct Spoken {
    /// As it was said, with the space after it.
    said: String,
    /// The language to type it in.
    to: Voice,
    /// What to type, once that is known.
    typed: Option<String>,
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
    /// Whether to look for newer versions of the app without being asked.
    keeps_updated: bool,
    newer: Option<Newer>,
    newer_progress: (u64, u64),
    /// The user should hear of `newer` when nothing else goes on.
    tells_of_newer: bool,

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
    /// What dictation is typed in; None for the language that is spoken.
    translate_to: Option<Voice>,
    untyped: VecDeque<Spoken>,
    /// None for that of the keyboard.
    meeting_language: Option<Language>,
    /// A meeting that starts once its models are downloaded.
    awaited: Option<Voice>,
    awaited_what: What,
    /// How much all of them are, also those that are there by now.
    awaited_size: u64,
    meeting: Option<Meeting>,
    last_meeting: Option<PathBuf>,
    /// Whether some of the meeting that ends has no translation yet.
    translation_goes_on: bool,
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
            keeps_updated: true,
            newer: None,
            newer_progress: (0, 0),
            tells_of_newer: false,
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
            translate_to: None,
            untyped: VecDeque::new(),
            meeting_language: None,
            awaited: None,
            awaited_what: What::New,
            awaited_size: 0,
            meeting: None,
            last_meeting: None,
            translation_goes_on: false,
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
            self.devices.check_updates(false, self.keeps_updated);
        }
        if self.notice.as_ref().is_some_and(|n| now >= n.until) {
            self.notice = None;
        }
        if self.tells_of_newer && self.is_idle() {
            self.tell_of_newer();
        }
    }

    // Settings -----------------------------------------------------------------------------------------------------

    pub fn set_push_to_talk(&mut self, on: bool) {
        if on != self.push_to_talk {
            self.stop_listening();
            self.push_to_talk = on;
        }
    }

    /// What dictation is typed in; None for the language that is spoken. What was said before keeps its own.
    pub fn set_translate_to(&mut self, to: Option<Voice>) {
        self.translate_to = to;
    }

    /// The language that this one is translated into, if it is.
    fn target(&self, voice: &Voice) -> Option<&Voice> {
        self.translate_to.as_ref().filter(|to| !to.is_same_language(voice))
    }

    /// Does not check now: the user may be about to turn it off again.
    pub fn set_keeps_updated(&mut self, on: bool) {
        self.keeps_updated = on;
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
        let Some(voice) = &self.voice else { return self.language.label() };
        self.target(voice).map_or(voice.label.clone(), |to| format!("{}→{}", voice.label, to.label))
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
        if self.meeting.is_some() {
            let what = if self.is_importing() { "A recording is being imported" } else { "A meeting is being written" };
            return self.tell(View::new(Icon::Stop, "", what, "Stop it first to dictate"), 4, None);
        }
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
        if self.meeting.is_some() {
            return;
        }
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

    /// A click on the round button, or a press of the shortcut, without push to talk. In a meeting, a click in any case.
    pub fn toggle(&mut self) {
        if self.meeting.is_some() {
            self.stop_meeting()
        } else if self.listening {
            self.stop_listening()
        } else {
            self.try_listen()
        }
    }

    fn is_ready(&self) -> bool {
        self.voice.as_ref().is_some_and(|v| !self.downloads.contains_key(v.file) && self.devices.is_installed(v.file))
    }

    fn try_listen(&mut self) {
        if self.microphone_stopping {
            return;
        }
        if let Some(voice) = self.installed_voice() {
            self.start_listening(voice);
        }
    }

    /// The voice, if it can be used. If not, downloads it or says what is wrong.
    fn installed_voice(&mut self) -> Option<Voice> {
        let Some(voice) = self.voice.clone() else {
            self.show_unsupported();
            return None;
        };
        if let Some(download) = self.downloads.get(voice.file) {
            if download.can_retry {
                self.download(voice);
            }
        } else if self.devices.is_installed(voice.file) {
            return Some(voice);
        } else {
            self.download_now = true;
        }
        None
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
            Heard::Said(voice, text) => {
                let said = if voice.spaced { format!("{text} ") } else { text.clone() };
                if self.holding_keys {
                    self.unwritten += &said;
                }
                if let Some(to) = self.target(&voice).cloned() {
                    self.devices.translate(text, &to);
                    self.untyped.push_back(Spoken { said, to, typed: None });
                } else if self.untyped.is_empty() {
                    self.devices.type_text(said);
                } else {
                    // Not before what was said earlier
                    self.untyped.push_back(Spoken { typed: Some(said.clone()), said, to: voice });
                }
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
                self.model_is_damaged(voice);
            }
        }
    }

    /// The first text that waits for its translation has it now, or can't get one: then it is typed as it was said.
    pub fn translated(&mut self, result: Result<String, String>) {
        let Some(spoken) = self.untyped.iter_mut().find(|s| s.typed.is_none()) else { return };
        let space = if spoken.to.spaced { " " } else { "" };
        spoken.typed = Some(result.as_ref().map_or(spoken.said.clone(), |text| format!("{text}{space}")));
        while let Some(text) = self.untyped.front().and_then(|s| s.typed.clone()) {
            self.untyped.pop_front();
            self.devices.type_text(text);
        }
        if let Err(why) = result {
            eprintln!("translation: {why}");
            let mut view = View::new(Icon::Alert, &self.label(), "Typed without translation", why);
            (view.problem, view.action) = (true, "Settings");
            self.tell(view, 15, Some(Action::TranslationSettings));
        }
    }

    fn model_is_damaged(&mut self, voice: Voice) {
        if !self.downloads.contains_key(voice.file) {
            let problem = Some((format!("{} model is damaged", voice.name), "Download it again to use it"));
            self.downloads.insert(voice.file, Download { problem, can_retry: true, ..Download::default() });
            self.devices.forget_model(voice.file);
        }
    }

    // Meetings -----------------------------------------------------------------------------------------------------

    /// Until everything is written, which is a little after the stop.
    pub fn is_in_meeting(&self) -> bool {
        self.meeting.is_some()
    }

    /// It is written from a recording.
    pub fn is_importing(&self) -> bool {
        self.meeting.as_ref().is_some_and(|m| m.read.is_some())
    }

    /// It may have opened its file already, and has not said which one it is.
    pub fn is_meeting_starting(&self) -> bool {
        self.meeting.as_ref().is_some_and(|m| m.path.is_none())
    }

    /// It was stopped, and the rest is being written.
    pub fn is_meeting_ending(&self) -> bool {
        self.meeting.as_ref().is_some_and(|m| m.ending)
    }

    /// None for that of the keyboard. A meeting that is being written keeps its own.
    pub fn set_meeting_language(&mut self, language: Option<Language>) {
        self.meeting_language = language;
    }

    /// A new one, or one that goes on in the text of an earlier one. If models are missing, it starts once they are there.
    pub fn start_meeting(&mut self, onto: Option<PathBuf>) {
        self.start(onto.map_or(What::New, What::Onto));
    }

    /// Writes a recording, in the language of meetings.
    pub fn import(&mut self, recording: PathBuf) {
        self.start(What::Import(recording));
    }

    fn start(&mut self, what: What) {
        if self.meeting.is_some() || self.awaited.is_some() {
            return;
        }
        let voice = match &self.meeting_language {
            Some(language) => language.voice(),
            None => self.voice.clone(),
        };
        let Some(voice) = voice else { return self.show_unsupported() };
        if !self.devices.is_installed(voice.file) {
            match self.downloads.get(voice.file) {
                Some(Download { problem: Some(problem), can_retry: false, .. }) => {
                    let problem = problem.clone();
                    return self.tell_of_download(&voice, problem);
                }
                Some(Download { problem: None, .. }) => {} // it is on its way
                _ => self.download(voice.clone()),
            }
        }
        if !self.devices.has_voice_prints() && !self.downloads.contains_key(VOICE_PRINTS) {
            self.downloads.insert(VOICE_PRINTS, Download { total: voice_prints().size, ..Download::default() });
            self.devices.download_voice_prints();
        }
        self.awaited = Some(voice);
        self.awaited_what = what;
        self.awaited_size = 0;
        self.start_awaited();
    }

    fn awaited_downloads(&self, voice: &Voice) -> impl Iterator<Item = &Download> {
        [voice.file, VOICE_PRINTS].into_iter().filter_map(|file| self.downloads.get(file))
    }

    fn awaited_progress(&self, voice: &Voice) -> (String, f32) {
        let left: u64 = self.awaited_downloads(voice).map(|d| d.total.saturating_sub(d.done)).sum();
        describe_download(self.awaited_size.saturating_sub(left), self.awaited_size)
    }

    fn start_awaited(&mut self) {
        let is_ready =
            |voice: &Voice| self.devices.is_installed(voice.file) && !self.downloads.contains_key(voice.file) && !self.downloads.contains_key(VOICE_PRINTS);
        if !self.awaited.as_ref().is_some_and(is_ready) {
            return;
        }
        let Some(voice) = self.awaited.take() else { return };
        self.held_since = None;
        self.start_again = false;
        self.stop_listening();
        self.notice = None;
        let what = std::mem::replace(&mut self.awaited_what, What::New);
        let read = matches!(what, What::Import(_)).then_some((0.0, None));
        self.devices.start_meeting(voice.clone(), what);
        let shown_until = self.now + MEETING_SHOWN;
        let meeting = Meeting { voice, since: self.now, shown_until, read, ending: false, path: None, latest: String::new(), hears: [true; 2], saves: true };
        self.meeting = Some(meeting);
        if !self.devices.has_voice_prints() {
            let view = View::new(Icon::Alert, "", "Can't tell voices apart this time", "The download failed. All are “Others”.");
            self.tell(view, 8, None);
        }
    }

    /// Without them, the meeting is written all the same.
    pub fn voice_prints_downloaded(&mut self, result: Result<(), Problem>) {
        if let Err(problem) = result {
            eprintln!("{VOICE_PRINTS}: {problem}");
        }
        self.downloads.remove(VOICE_PRINTS);
        self.start_awaited();
    }

    fn tell_of_download(&mut self, voice: &Voice, (title, advice): (String, &'static str)) {
        let mut view = View::new(Icon::Alert, &voice.label, title, advice);
        view.problem = true;
        self.tell(view, 10, None);
    }

    /// Whether one waits for its models.
    pub fn is_meeting_awaited(&self) -> bool {
        self.awaited.is_some()
    }

    pub fn cancel_meeting(&mut self) {
        self.awaited = None;
    }

    /// The app was gone in the middle of a meeting. Its text is whole again.
    pub fn meeting_recovered(&mut self, path: PathBuf) {
        let name = name_of(&path);
        let mut view = View::new(Icon::Check, &self.label(), "Your last meeting was cut off", format!("Its text is saved: {name}"));
        view.action = "Open";
        self.last_meeting = Some(path);
        self.tell(view, 60, Some(Action::ShowMeeting));
    }

    /// The user gave a meeting another name.
    pub fn meeting_renamed(&mut self, from: &Path, to: &Path) {
        let awaited = if let What::Onto(path) = &mut self.awaited_what { Some(path) } else { None };
        let paths = [self.meeting.as_mut().and_then(|m| m.path.as_mut()), self.last_meeting.as_mut(), awaited];
        paths.into_iter().flatten().filter(|path| *path == from).for_each(|path| *path = to.into());
    }

    /// What the window with the meetings says about the one that is being written, or waits.
    pub fn meeting_status(&self) -> String {
        if let Some(meeting) = &self.meeting {
            let view = self.meeting_view(meeting);
            return self.trouble(meeting).map_or(view.title, String::from);
        }
        self.awaited.as_ref().map_or(String::new(), |voice| self.awaited_progress(voice).0)
    }

    /// Of an import, or of what a meeting waits for.
    pub fn meeting_progress(&self) -> Option<f32> {
        match &self.meeting {
            Some(meeting) => meeting.progress(),
            None => self.awaited.as_ref().map(|voice| self.awaited_progress(voice).1),
        }
    }

    pub fn stop_meeting(&mut self) {
        if let Some(meeting) = self.meeting.as_mut().filter(|m| !m.ending) {
            meeting.ending = true;
            self.notice = None;
            self.devices.stop_meeting();
        }
    }

    pub fn meeting_goes_on(&mut self, progress: Progress) {
        let Some(meeting) = &mut self.meeting else { return };
        match progress {
            Progress::Level(_) | Progress::Hearing(_) | Progress::Renamed(_) => {}
            Progress::Began(path, _) => meeting.path = Some(path),
            Progress::Read(until, length) => meeting.read = Some((until, length)),
            Progress::Wrote(line) => meeting.latest = format!("{}: {}", line.name, line.text),
            Progress::Hears(side, works) => {
                meeting.hears[side as usize] = works;
                meeting.shown_until = self.now + MEETING_SHOWN;
            }
            Progress::Saves(works) => {
                meeting.saves = works;
                meeting.shown_until = self.now + MEETING_SHOWN;
            }
            Progress::Ended(end) => self.meeting_ended(end),
        }
    }

    /// Whether the translation of the meeting that is about to end is not complete yet.
    pub fn translation_goes_on(&mut self, goes_on: bool) {
        self.translation_goes_on = goes_on;
    }

    /// Nothing is left to translate in this meeting, which has ended. `was_long`: the user may not look any more.
    pub fn translation_ended(&mut self, path: PathBuf, was_long: bool) {
        let is_awaited = was_long || self.notice.as_ref().is_some_and(|notice| notice.view.detail == TRANSLATION_GOES_ON);
        if !is_awaited || self.meeting.is_some() || self.listening {
            return;
        }
        let mut view = View::new(Icon::Check, &self.label(), "The translation is complete", name_of(&path));
        view.action = "Open";
        self.last_meeting = Some(path);
        self.tell(view, 30, Some(Action::ShowMeeting));
    }

    fn meeting_ended(&mut self, end: End) {
        let Some(meeting) = self.meeting.take() else { return };
        if !meeting.ending {
            self.devices.stop_meeting(); // it failed: nobody needs the sound any more
        }
        let label = meeting.voice.label.clone();
        let is_import = meeting.read.is_some();
        let (view, seconds, action) = match end {
            End::Saved(path) => {
                let title = match (is_import, meeting.ending) {
                    (false, _) => "The meeting is saved",
                    (true, false) => "The recording is imported",
                    (true, true) => "Imported until you stopped it",
                };
                let detail = if is_import && self.translation_goes_on { TRANSLATION_GOES_ON.into() } else { name_of(&path) };
                let mut view = View::new(Icon::Check, &label, title, detail);
                view.action = "Open";
                self.last_meeting = Some(path);
                (view, 30, Some(Action::ShowMeeting))
            }
            End::Broken(path) => {
                let (title, detail) = if is_import {
                    ("Couldn't read all of the recording", "The text until there is saved.")
                } else {
                    ("The meeting stopped unexpectedly", "Its text is saved. You can continue it.")
                };
                let mut view = View::new(Icon::Alert, &label, title, detail);
                (view.problem, view.action) = (true, "Open");
                self.last_meeting = Some(path);
                (view, 3600, Some(Action::ShowMeeting))
            }
            // Of speech in another language, the model often makes nothing at all
            End::Silent if is_import => {
                let detail = format!("Is it in {}? If not, choose its language first.", meeting.voice.name);
                let mut view = View::new(Icon::Alert, &label, "No words found in the recording", detail);
                view.problem = true;
                (view, 20, None)
            }
            End::Silent => (View::new(Icon::Check, &label, "Nobody spoke", "There is no text to save"), 6, None),
            End::Damaged(reason) => {
                eprintln!("{}: {reason}", meeting.voice.file);
                if self.voice.as_ref().is_none_or(|v| v.file != meeting.voice.file) {
                    // The button only shows downloads for the keyboard's language
                    let advice = if is_import { "Import the recording again to download it" } else { "Start the meeting again to download it" };
                    self.tell_of_download(&meeting.voice, (format!("{} model is damaged", meeting.voice.name), advice));
                }
                return self.model_is_damaged(meeting.voice);
            }
            End::Unreadable(reason) => {
                eprintln!("{reason}");
                let mut view = View::new(Icon::Alert, &label, "Couldn't read the recording", "It is damaged, or of a kind that isn't supported");
                view.problem = true;
                (view, 20, None)
            }
            End::Disk(reason) => {
                eprintln!("meeting: {reason}");
                let mut view = View::new(Icon::Alert, &label, "Couldn't save the meeting", "Check your disk and the Documents folder");
                view.problem = true;
                (view, 20, None)
            }
        };
        self.tell(view, seconds, action);
    }

    fn meeting_view(&self, meeting: &Meeting) -> View {
        let label = &meeting.voice.label;
        if meeting.ending {
            let (title, purpose) = match meeting.read {
                Some(_) => ("Stopping the import…", "Stopping the import"),
                None => ("Finishing the meeting…", "Finishing the meeting"),
            };
            let mut view = View::new(Icon::Stop, label, title, "");
            (view.open, view.purpose) = (true, purpose);
            return view;
        }
        let title = match meeting.read {
            None => format!("Writing, {}", clock((self.now - meeting.since).as_secs())),
            Some((until, Some(length))) => format!("Importing, {} of {}", clock(until.min(length) as u64), clock(length as u64)),
            Some((until, None)) => format!("Importing, {}", clock(until as u64)),
        };
        let latest = if meeting.latest.is_empty() { "Click to stop" } else { &meeting.latest };
        let mut view = View::new(Icon::Stop, label, title, self.trouble(meeting).unwrap_or(latest));
        view.open = self.now < meeting.shown_until;
        (view.listening, view.purpose) = if meeting.read.is_some() { (false, "Stop the import") } else { (true, "Stop the meeting") };
        view.progress = meeting.progress();
        view.action = if meeting.path.is_some() { "Open" } else { "" };
        view
    }

    fn trouble(&self, meeting: &Meeting) -> Option<&'static str> {
        let [me, others] = Side::BOTH.map(|side| meeting.hears[side as usize]);
        match (meeting.saves, me, others) {
            (false, _, _) => Some("Can't save it now. Is your disk full?"),
            (_, false, false) => Some("Can't hear the microphone or the speakers"),
            (_, false, true) => Some("Can't hear the microphone"),
            (_, true, false) => Some("Can't hear the speakers"),
            _ => None,
        }
    }

    // Models -------------------------------------------------------------------------------------------------------

    fn download(&mut self, voice: Voice) {
        self.download_now = false;
        self.downloads.insert(voice.file, Download::default());
        self.devices.download(voice);
    }

    pub fn download_progress(&mut self, file: &str, done: u64, total: u64) {
        if file == APP {
            self.newer_progress = (done, total);
        }
        if let Some(download) = self.downloads.get_mut(file) {
            (download.done, download.total) = (done, total);
        }
        if let Some(voice) = &self.awaited {
            self.awaited_size = self.awaited_downloads(voice).map(|d| d.total).sum::<u64>().max(self.awaited_size);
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
            return self.start_awaited();
        };
        eprintln!("{}: {problem}", voice.file);
        let (title, advice, can_retry) = match problem {
            Problem::Unreadable(_) => (format!("{} needs a newer Say It Down", voice.name), "Its speech model has a new format", false),
            Problem::Disk(_) => (format!("Couldn't download {}", voice.name), "Check the free space on your disk", true),
            Problem::Network(_) => (format!("Couldn't download {}", voice.name), "Check your internet connection", true),
        };
        self.downloads.insert(voice.file, Download { problem: Some((title.clone(), advice)), can_retry, ..Download::default() });
        if self.awaited.as_ref().is_some_and(|v| v.file == voice.file) {
            self.awaited = None;
            self.tell_of_download(&voice, (title, advice));
        }
    }

    // Updates ------------------------------------------------------------------------------------------------------

    /// The user asks for newer models, and a newer app.
    pub fn check_updates(&mut self) {
        self.last_update_check = Some(self.now);
        let view = View::new(Icon::Download, &self.label(), "Checking for updates…", "");
        self.tell(view, 60, None);
        self.devices.check_updates(true, true);
    }

    /// `app`: the version of a newer app, if there is one.
    pub fn updates_checked(&mut self, asked: bool, models: Result<Updated, Problem>, app: Result<Option<String>, Problem>) {
        let mut problems = vec![];
        let models = models.unwrap_or_else(|problem| {
            problems.push(problem);
            Updated::default()
        });
        let app = app.unwrap_or_else(|problem| {
            problems.push(problem);
            None
        });
        problems.iter().for_each(|problem| eprintln!("updates: {problem}"));

        let new_models = !models.files.is_empty();
        if new_models {
            self.devices.refresh_models(models.files);
            if let Some(voice) = self.voice.clone().filter(|v| !self.listening && self.devices.is_installed(v.file)) {
                self.devices.prepare(voice);
            }
        }
        if let Some(version) = app {
            return self.newer_found(version, asked);
        }
        if asked && matches!(self.newer, Some(Newer::Installed(_))) {
            return self.tell_of_newer();
        }
        let (icon, title, detail, seconds, problem) = if new_models {
            (Icon::Check, "Speech models updated", "", 4, false)
        } else if !asked {
            return;
        } else if !problems.is_empty() {
            (Icon::Alert, "Couldn't check for updates", "Check your internet connection", 6, true)
        } else if models.needs_newer_app {
            (Icon::Alert, "A newer model is available", "It needs a newer Say It Down", 6, false)
        } else {
            (Icon::Check, "Everything is up to date", "", 4, false)
        };
        let mut view = View::new(icon, &self.label(), title, detail);
        view.problem = problem;
        self.tell(view, seconds, None);
    }

    fn newer_found(&mut self, version: String, asked: bool) {
        if let Some(Newer::Installing { shown, .. }) = &mut self.newer {
            *shown |= asked;
            if asked {
                self.notice = None;
            }
            return;
        }
        self.newer = Some(Newer::Found(version));
        if self.keeps_updated && self.devices.updates_silently() {
            self.install_update(asked);
        } else if asked {
            self.tell_of_newer();
        } else {
            self.tells_of_newer = true;
        }
    }

    fn install_update(&mut self, shown: bool) {
        let Some(Newer::Found(version)) = self.newer.clone() else { return };
        self.newer = Some(Newer::Installing { version, shown });
        self.newer_progress = (0, 0);
        self.tells_of_newer = false;
        if shown {
            self.notice = None;
        }
        self.devices.install_update();
    }

    pub fn app_installed(&mut self, result: Result<(), Problem>) {
        let Some(Newer::Installing { version, shown }) = self.newer.take() else { return };
        let Err(problem) = result else {
            self.newer = Some(Newer::Installed(version));
            self.tells_of_newer = true;
            return;
        };
        eprintln!("update: {problem}");
        self.newer = Some(Newer::Found(version));
        let is_offline = matches!(problem, Problem::Network(_));
        // Without the internet, the next check tries again
        if !shown && (is_offline || !self.is_idle()) {
            return;
        }
        let (advice, button, action) = if is_offline {
            ("Check your internet connection", "Retry", Action::UpdateApp)
        } else {
            ("You can download the new version yourself", "Download", Action::OpenDownloads)
        };
        let mut view = View::new(Icon::Alert, &self.label(), "Couldn't update Say It Down", advice);
        (view.problem, view.action) = (true, button);
        self.tell(view, 30, Some(action));
    }

    /// Whether a message disturbs nothing, and nothing is about to take its place.
    fn is_idle(&self) -> bool {
        let is_downloading = self.downloads.values().any(|d| d.problem.is_none());
        let is_busy =
            self.listening || self.finishing || !self.untyped.is_empty() || self.held_since.is_some() || self.meeting.is_some() || self.awaited.is_some();
        !is_busy && !is_downloading && self.notice.is_none() && self.devices.blocked().is_none()
    }

    fn may_restart(&self) -> bool {
        self.meeting.is_none() && self.awaited.is_none()
    }

    fn tell_of_newer(&mut self) {
        self.tells_of_newer = false;
        let (icon, title, detail, button, action) = match &self.newer {
            Some(Newer::Found(version)) => (Icon::Download, format!("Say It Down {version} is available"), "", "Update", Some(Action::UpdateApp)),
            Some(Newer::Installed(version)) => {
                let restart = self.may_restart().then_some(Action::Restart);
                let button = if restart.is_some() { "Restart" } else { "" };
                (Icon::Check, format!("Say It Down {version} is ready"), "It is used from the next start", button, restart)
            }
            _ => return,
        };
        let mut view = View::new(icon, &self.label(), title, detail);
        view.action = button;
        self.tell(view, 30, action);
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
            Some(Action::TranslationSettings) => {
                self.notice = None;
                self.devices.open_translation_settings();
            }
            Some(Action::ShowMeeting) => {
                self.notice = None;
                let now = self.meeting.as_ref().and_then(|m| m.path.as_ref());
                if let Some(path) = now.or(self.last_meeting.as_ref()) {
                    self.devices.show_meeting(path);
                }
            }
            Some(Action::CancelMeeting) => self.cancel_meeting(),
            Some(Action::UpdateApp) => self.install_update(true),
            Some(Action::Restart) if self.may_restart() => self.devices.restart(),
            Some(Action::Restart) => {}
            Some(Action::OpenDownloads) => {
                self.notice = None;
                self.devices.open_downloads();
            }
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

        if let Some(meeting) = &self.meeting {
            let mut view = self.meeting_view(meeting);
            let Some(notice) = self.notice.as_ref().filter(|_| !meeting.ending) else {
                let action = (!view.action.is_empty()).then_some(Action::ShowMeeting);
                return (view, action);
            };
            // The round button goes on showing the meeting
            (view.title, view.detail, view.open) = (notice.view.title.clone(), notice.view.detail.clone(), true);
            view.action = notice.view.action;
            return (view, notice.action.clone());
        }

        if self.listening || (self.finishing && self.notice.is_none()) {
            let name = self.language_name();
            let to = self.voice.as_ref().and_then(|voice| self.target(voice));
            let (title, detail) = match (self.listening, held) {
                (true, _) if !self.sound_comes => ("One moment…", "The microphone is starting".into()),
                (true, _) if let Some(to) = to => ("Recording…", format!("Speak {name} to type {}", to.name)),
                (true, true) => ("Recording…", format!("Speak {name}, let go to stop")),
                (true, false) => ("Recording…", format!("Speak {name}")),
                (false, _) => ("Finishing…", String::new()),
            };
            let mut view = View::new(recording, &label, title, detail);
            // With the keys held, the first has all that was said
            let untyped = if self.unwritten.is_empty() { self.untyped.iter().map(|s| s.said.as_str()).collect() } else { self.unwritten.clone() };
            view.speech = untyped + &self.hearing;
            view.open = self.listening || !view.speech.is_empty();
            view.listening = self.is_recording();
            view.right_to_left = self.voice.as_ref().is_some_and(|v| v.right_to_left);
            view.purpose = "Stop dictation";
            return (view, None);
        }

        if let Some(voice) = &self.awaited {
            let (detail, progress) = self.awaited_progress(voice);
            let title = if let What::Import(_) = self.awaited_what { "Preparing the import" } else { "Preparing the meeting" };
            let mut view = View::new(Icon::Download, &voice.label, title, detail);
            (view.open, view.purpose, view.progress, view.action) = (true, "Downloading", Some(progress), "Cancel");
            return (view, Some(Action::CancelMeeting));
        }

        if let Some(notice) = &self.notice {
            return (notice.view.clone(), notice.action.clone());
        }

        if let Some(Newer::Installing { version, shown: true }) = &self.newer {
            let (done, total) = self.newer_progress;
            let (detail, progress) = describe_download(done, total);
            let mut view = View::new(Icon::Download, &label, format!("Updating to {version}"), detail);
            (view.open, view.progress) = (true, Some(progress));
            return (view, None);
        }

        if let Some(spoken) = self.untyped.iter().find(|s| s.typed.is_none()) {
            let mut view = View::new(Icon::Mic, &label, "Translating…", format!("Into {}", spoken.to.name));
            view.open = true;
            return (view, None);
        }

        let Some(voice) = &self.voice else { return (self.unsupported(), None) };

        if let Some(download) = self.downloads.get(voice.file) {
            if let Some((title, advice)) = &download.problem {
                let mut view = View::new(Icon::Alert, &label, title, *advice);
                (view.open, view.problem, view.purpose) = (true, true, "Retry download");
                view.action = if download.can_retry { "Retry" } else { "" };
                return (view, download.can_retry.then_some(Action::Retry));
            }
            let (detail, progress) = describe_download(download.done, download.total);
            let mut view = View::new(Icon::Download, &label, format!("{} isn't downloaded yet", voice.name), detail);
            (view.open, view.purpose) = (true, "Downloading");
            view.progress = Some(progress);
            return (view, None);
        }

        if !self.devices.is_installed(voice.file) {
            return (View::new(Icon::Download, &label, format!("{} isn't downloaded yet", voice.name), "Click to download"), None);
        }
        let title = self.target(voice).map_or(voice.name.into(), |to| format!("{}, typed in {}", voice.name, to.name));
        (View::new(Icon::Mic, &label, title, self.how_to_start()), None)
    }
}

/// Such as "1:02:05", or "2:05".
fn clock(seconds: u64) -> String {
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, minutes, seconds) => format!("{minutes}:{seconds:02}"),
        (hours, minutes, seconds) => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

/// In words, and from 0 to 1.
fn describe_download(done: u64, total: u64) -> (String, f32) {
    let (megabytes, of) = (done as f32 / 1e6, total as f32 / 1e6);
    if total == 0 {
        ("Starting download…".into(), 0.0)
    } else if done >= total {
        ("Almost ready…".into(), 1.0)
    } else {
        (format!("Downloading, {megabytes:.0} of {of:.0} MB"), megabytes / of)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcripts::Line;

    #[derive(Default)]
    struct Fake {
        log: Vec<String>,
        installed: Vec<String>,
        blocked: Option<Blocked>,
        no_microphone: bool,
        no_voice_prints: bool,
        updates_silently: bool,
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
        fn check_updates(&mut self, asked: bool, app: bool) {
            self.note(format!("updates {asked}{}", if app { "" } else { " without app" }));
        }
        fn updates_silently(&self) -> bool {
            self.updates_silently
        }
        fn install_update(&mut self) {
            self.note("install update");
        }
        fn restart(&mut self) {
            self.note("restart");
        }
        fn open_downloads(&mut self) {
            self.note("downloads");
        }
        fn type_text(&mut self, text: String) {
            self.note(format!("type '{text}'"));
        }
        fn translate(&mut self, text: String, to: &Voice) {
            self.note(format!("translate '{text}' to {}", to.code));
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
        fn open_translation_settings(&mut self) {
            self.note("translation settings");
        }
        fn start_meeting(&mut self, voice: Voice, what: What) {
            self.note(match what {
                What::New => format!("meeting on {}", voice.code),
                What::Onto(path) => format!("meeting on {} in {}", voice.code, path.display()),
                What::Import(path) => format!("import {} {}", voice.code, path.display()),
            });
        }
        fn stop_meeting(&mut self) {
            self.note("meeting off");
        }
        fn show_meeting(&mut self, path: &Path) {
            self.note(format!("show {}", path.display()));
        }
        fn has_voice_prints(&self) -> bool {
            !self.no_voice_prints
        }
        fn download_voice_prints(&mut self) {
            self.note("download voice prints");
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
    fn dictation_is_typed_in_another_language() {
        let mut c = ready(true);
        c.set_translate_to(persian().voice());
        let view = c.view();
        assert_eq!((view.title.as_str(), view.label.as_str()), ("English, typed in Persian", "EN→FA"));
        c.hold(false);
        c.sound_came();
        assert_eq!(c.view().detail, "Speak English to type Persian");
        said(&mut c, "One.");
        c.heard(Heard::Hearing("Two".into()));
        assert_eq!(c.view().speech, "One. Two", "what is not typed yet stays visible");
        c.translated(Ok("یک.".into()));
        assert_eq!(c.view().speech, "Two");
        c.tick(at(3000), None);
        c.let_go(false);
        c.microphone_stopped(None);
        said(&mut c, "Two.");
        c.heard(Heard::Stopped);
        assert_eq!((c.view().title.as_str(), c.view().detail.as_str(), c.view().open), ("Translating…", "Into Persian", true));
        c.translated(Ok("دو.".into()));
        assert_eq!(c.view().title, "English, typed in Persian");
        let all = log(&mut c);
        assert_eq!(all[2..], ["translate 'One.' to fa", "type 'یک. '", "mic off", "stop", "translate 'Two.' to fa", "type 'دو. '"]);
    }

    #[test]
    fn what_needs_no_translation_waits_for_what_was_said_before() {
        let mut c = ready(false);
        c.devices.installed.push("fa.tzf".into());
        c.set_translate_to(english().voice());
        c.toggle();
        said(&mut c, "Zero.");
        c.tick(at(2000), Some(persian()));
        said(&mut c, "یک");
        said(&mut c, "دو");
        c.tick(at(3000), Some(english()));
        said(&mut c, "Three.");
        log(&mut c);
        c.translated(Ok("One".into()));
        assert_eq!(log(&mut c), ["type 'One '"]);
        c.translated(Ok("Two".into()));
        assert_eq!(log(&mut c), ["type 'Two '", "type 'Three. '"]);
        said(&mut c, "Four.");
        assert_eq!(log(&mut c), ["type 'Four. '"]);
    }

    #[test]
    fn without_a_translation_the_words_are_typed_as_they_were_said() {
        let mut c = ready(false);
        // Chinese has no spaces between sentences, but the English words do
        c.set_translate_to(Language::new("zh", "").voice());
        c.toggle();
        said(&mut c, "One.");
        said(&mut c, "Two.");
        c.toggle();
        c.microphone_stopped(None);
        c.heard(Heard::Stopped);
        log(&mut c);
        c.translated(Err("example.org doesn't accept the key".into()));
        c.translated(Ok("二。".into()));
        c.translated(Ok("nobody waits for this".into()));
        assert_eq!(log(&mut c), ["type 'One. '", "type '二。'"]);
        let view = c.view();
        assert_eq!((view.title.as_str(), view.detail.as_str(), view.problem), ("Typed without translation", "example.org doesn't accept the key", true));
        c.act();
        assert_eq!(log(&mut c), ["translation settings"]);
        assert_eq!(c.view().title, "English, typed in Chinese");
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
    fn a_meeting_is_written_until_a_click() {
        for push_to_talk in [true, false] {
            let mut c = ready(push_to_talk);
            c.start_meeting(None);
            let view = c.view();
            assert_eq!((view.title.as_str(), view.detail.as_str(), view.icon), ("Writing, 0:00", "Click to stop", Icon::Stop));
            assert!(view.open && view.listening && c.is_in_meeting());
            assert_eq!(view.action, "");
            c.meeting_goes_on(Progress::Began("Documents/one.txt".into(), vec![]));
            assert_eq!(c.view().action, "Open");
            c.act();
            assert_eq!(log(&mut c), ["meeting on en", "show Documents/one.txt"]);
            c.meeting_goes_on(Progress::Wrote(Line { time: "10:02:14".into(), name: "Me".into(), text: "Shall we start?".into() }));
            c.tick(at(3_726_000), None);
            let view = c.view();
            assert_eq!((view.title.as_str(), view.detail.as_str(), view.open), ("Writing, 1:02:05", "Me: Shall we start?", false));
            c.toggle();
            c.toggle();
            assert_eq!(c.view().title, "Finishing the meeting…");
            c.meeting_goes_on(Progress::Ended(End::Saved("Documents/one.txt".into())));
            let view = c.view();
            assert_eq!((view.title.as_str(), view.detail.as_str(), view.action), ("The meeting is saved", "one", "Open"));
            c.act();
            assert_eq!(log(&mut c), ["meeting off", "show Documents/one.txt"]);
            assert!(!c.is_in_meeting());
            assert_eq!(c.view().title, "English", "the message has done its work");
        }
    }

    #[test]
    fn a_meeting_goes_on_in_an_earlier_one() {
        let mut c = ready(true);
        c.devices.no_voice_prints = true;
        c.start_meeting(Some("a.txt".into()));
        assert!(c.is_meeting_awaited());
        c.download_progress(VOICE_PRINTS, 13_000_000, 26_000_000);
        assert_eq!(c.meeting_status(), "Downloading, 13 of 26 MB");
        c.meeting_renamed(Path::new("a.txt"), Path::new("b.txt"));
        c.meeting_renamed(Path::new("other.txt"), Path::new("c.txt"));
        c.devices.no_voice_prints = false;
        c.voice_prints_downloaded(Ok(()));
        assert_eq!(log(&mut c), ["download voice prints", "meeting on en in b.txt"]);
        c.meeting_goes_on(Progress::Began("b.txt".into(), vec![]));
        c.notice = None;
        assert_eq!(c.meeting_status(), "Writing, 0:00");
        c.meeting_goes_on(Progress::Hears(Side::Me, false));
        assert_eq!(c.meeting_status(), "Can't hear the microphone");
        c.start_meeting(None);
        c.meeting_goes_on(Progress::Ended(End::Broken("b.txt".into())));
        assert_eq!((c.view().title.as_str(), c.view().problem, c.meeting_status().as_str()), ("The meeting stopped unexpectedly", true, ""));
        c.start_meeting(None);
        assert_eq!(log(&mut c), ["meeting off", "meeting on en"], "the next one is a new one");
    }

    #[test]
    fn a_recording_is_imported() {
        let mut c = ready(true);
        c.devices.no_voice_prints = true;
        c.import("a.mp3".into());
        assert_eq!(c.view().title, "Preparing the import");
        c.devices.no_voice_prints = false;
        c.voice_prints_downloaded(Ok(()));
        assert_eq!(log(&mut c), ["download voice prints", "import en a.mp3"]);
        assert_eq!((c.meeting_status().as_str(), c.view().listening), ("Importing, 0:00", false));
        c.meeting_goes_on(Progress::Began("a.txt".into(), vec![]));
        c.meeting_goes_on(Progress::Read(75.0, Some(3000.0)));
        assert_eq!((c.meeting_status().as_str(), c.view().progress), ("Importing, 1:15 of 50:00", Some(0.025)));
        c.hold(true);
        assert_eq!(c.view().title, "A recording is being imported");
        c.meeting_goes_on(Progress::Read(3000.04, Some(3000.0)));
        assert_eq!(c.meeting_status(), "Importing, 50:00 of 50:00");
        c.meeting_goes_on(Progress::Ended(End::Saved("a.txt".into())));
        assert_eq!((c.view().title.as_str(), c.view().detail.as_str()), ("The recording is imported", "a"));

        c.import("a.mp3".into());
        c.meeting_goes_on(Progress::Read(75.0, None));
        c.translation_goes_on(true);
        c.meeting_goes_on(Progress::Ended(End::Saved("a.txt".into())));
        assert_eq!((c.view().title.as_str(), c.view().detail.as_str()), ("The recording is imported", "The translation is still going on"));
        c.translation_ended("b.txt".into(), false);
        assert_eq!((c.view().title.as_str(), c.view().detail.as_str(), c.view().action), ("The translation is complete", "b", "Open"));
        c.act();
        assert_eq!(log(&mut c).last().unwrap(), "show b.txt");
        c.translation_ended("c.txt".into(), false);
        assert_ne!(c.view().detail, "c", "nobody has waited for it");
        c.translation_ended("c.txt".into(), true);
        assert_eq!(c.view().detail, "c");
        c.translation_goes_on(false);

        for (end, title) in [
            (End::Saved("a.txt".into()), "Imported until you stopped it"),
            (End::Broken("a.txt".into()), "Couldn't read all of the recording"),
            (End::Unreadable("no".into()), "Couldn't read the recording"),
            (End::Silent, "No words found in the recording"),
        ] {
            c.import("a.mp3".into());
            c.stop_meeting();
            assert_eq!(c.view().title, "Stopping the import…");
            c.meeting_goes_on(Progress::Ended(end));
            assert_eq!(c.view().title, title);
        }
        assert_eq!(c.view().detail, "Is it in English? If not, choose its language first.");
        log(&mut c);
        c.start_meeting(None);
        assert_eq!((log(&mut c), c.meeting_status().as_str()), (vec!["meeting on en".to_string()], "Writing, 0:00"), "the next one is a meeting");
    }

    #[test]
    fn says_that_a_meeting_was_cut_off() {
        let mut c = ready(true);
        c.meeting_recovered("Documents/one.txt".into());
        assert_eq!((c.view().title.as_str(), c.view().detail.as_str()), ("Your last meeting was cut off", "Its text is saved: one"));
        c.meeting_renamed(Path::new("Documents/one.txt"), Path::new("Documents/two.txt"));
        c.act();
        assert_eq!(log(&mut c), ["show Documents/two.txt"]);
    }

    #[test]
    fn a_meeting_can_have_another_language_than_the_keyboard() {
        let mut c = ready(true);
        c.devices.installed.push("fa.tzf".into());
        c.set_meeting_language(Some(Language::new("fa", "")));
        c.start_meeting(None);
        assert_eq!((log(&mut c), c.view().label.as_str()), (vec!["meeting on fa".to_string()], "FA"));
        c.toggle();
        c.meeting_goes_on(Progress::Ended(End::Silent));
        assert_eq!(c.language_name(), "English", "the keyboard's goes on for dictation");

        // Also with a keyboard whose language has no model
        c.tick(at(2000), Some(Language::new("cy-GB", "Welsh")));
        c.start_meeting(None);
        assert!(c.is_in_meeting());
    }

    #[test]
    fn a_meeting_waits_for_its_models() {
        let mut c = ready(true);
        c.devices.no_voice_prints = true;
        c.set_meeting_language(Some(persian()));
        c.start_meeting(None);
        c.start_meeting(None);
        assert_eq!(log(&mut c), ["download fa.tzf", "download voice prints"]);
        c.download_progress("fa.tzf", 10_000_000, 38_000_000);
        let view = c.view();
        assert_eq!((view.title.as_str(), view.detail.as_str(), view.action), ("Preparing the meeting", "Downloading, 10 of 65 MB", "Cancel"));
        c.devices.installed.push("fa.tzf".into());
        c.downloaded(persian().voice().unwrap(), Ok(()));
        assert!(!c.is_in_meeting());
        assert_eq!(c.view().detail, "Downloading, 38 of 65 MB", "what is there still counts");
        c.devices.no_voice_prints = false;
        c.voice_prints_downloaded(Ok(()));
        assert!(c.is_in_meeting());
        assert_eq!(log(&mut c), ["meeting on fa"]);
    }

    #[test]
    fn a_meeting_that_waits_can_be_cancelled() {
        let mut c = ready(true);
        c.devices.no_voice_prints = true;
        c.start_meeting(None);
        c.act();
        assert_eq!(c.view().title, "English");
        c.voice_prints_downloaded(Ok(()));
        assert!(!c.is_in_meeting());
    }

    #[test]
    fn a_damaged_model_of_another_language_is_told_and_downloaded_again() {
        let mut c = ready(true);
        c.devices.installed.push("fa.tzf".into());
        c.set_meeting_language(Some(persian()));
        c.start_meeting(None);
        c.meeting_goes_on(Progress::Ended(End::Damaged("bad".into())));
        assert_eq!((c.view().title.as_str(), c.view().detail.as_str()), ("Persian model is damaged", "Start the meeting again to download it"));
        c.devices.installed.retain(|file| file != "fa.tzf");
        log(&mut c);
        c.start_meeting(None);
        assert_eq!(log(&mut c), ["download fa.tzf"]);
    }

    #[test]
    fn a_meeting_is_written_without_voices_but_not_without_words() {
        let mut c = ready(true);
        c.devices.no_voice_prints = true;
        c.start_meeting(None);
        c.voice_prints_downloaded(Err(Problem::Network("offline".into())));
        assert!(c.is_in_meeting());
        assert_eq!(c.view().title, "Can't tell voices apart this time");

        let mut c = ready(true);
        c.set_meeting_language(Some(persian()));
        c.start_meeting(None);
        c.downloaded(persian().voice().unwrap(), Err(Problem::Network("offline".into())));
        assert_eq!((c.view().title.as_str(), c.is_in_meeting()), ("Couldn't download Persian", false));
        log(&mut c);
        c.start_meeting(None);
        assert_eq!(log(&mut c), ["download fa.tzf"], "it is tried again");
    }

    #[test]
    fn the_shortcut_does_not_dictate_in_a_meeting() {
        let mut c = ready(true);
        c.hold(true); // even if it was dictating
        c.start_meeting(None);
        c.let_go(false);
        c.microphone_stopped(None);
        c.heard(Heard::Stopped);
        assert_eq!(log(&mut c), ["start en", "mic on", "mic off", "meeting on en", "stop"]);
        c.hold(true);
        c.let_go(false);
        let view = c.view();
        assert_eq!((view.title.as_str(), view.icon, view.listening), ("A meeting is being written", Icon::Stop, true));
        assert!(log(&mut c).is_empty());
    }

    #[test]
    fn a_meeting_keeps_its_language() {
        let mut c = ready(true);
        c.devices.installed.push("fa.tzf".into());
        c.start_meeting(None);
        c.tick(at(2000), Some(persian()));
        assert_eq!(c.view().label, "EN");
        assert_eq!(log(&mut c), ["meeting on en", "prepare fa"]);
    }

    #[test]
    fn a_meeting_goes_on_without_a_device() {
        let mut c = ready(true);
        c.start_meeting(None);
        c.tick(at(20_000), None);
        assert!(!c.view().open);
        c.meeting_goes_on(Progress::Hears(Side::Others, false));
        assert_eq!((c.view().detail.as_str(), c.view().open), ("Can't hear the speakers", true));
        c.meeting_goes_on(Progress::Hears(Side::Me, false));
        assert_eq!(c.view().detail, "Can't hear the microphone or the speakers");
        c.meeting_goes_on(Progress::Hears(Side::Me, true));
        c.meeting_goes_on(Progress::Hears(Side::Others, true));
        c.meeting_goes_on(Progress::Saves(false));
        assert_eq!(c.view().detail, "Can't save it now. Is your disk full?");
        assert!(c.is_in_meeting());
    }

    #[test]
    fn a_meeting_needs_a_model_and_says_when_it_fails() {
        let mut c = ready(true);
        c.tick(at(2000), Some(persian()));
        c.start_meeting(None);
        assert!(!c.is_in_meeting());
        c.tick(at(4000), None);
        assert_eq!(log(&mut c), ["download fa.tzf"], "once");

        let mut c = ready(true);
        c.start_meeting(None);
        c.meeting_goes_on(Progress::Ended(End::Damaged("damaged".into())));
        assert_eq!(c.view().title, "English model is damaged");
        assert_eq!(log(&mut c), ["meeting on en", "meeting off"]);

        let mut c = ready(true);
        c.start_meeting(None);
        c.meeting_goes_on(Progress::Ended(End::Disk("full".into())));
        assert_eq!((c.view().title.as_str(), c.view().problem), ("Couldn't save the meeting", true));
    }

    #[test]
    fn checks_for_updates_at_the_start_daily_and_when_asked() {
        let fake = Fake { installed: vec!["en-ru-uk.tzf".into()], ..Fake::default() };
        let mut c = Controller::new(fake, english(), Shortcut { keys: "", works: None }, true);
        c.tick(at(150), None);
        c.tick(at(300), None);
        c.updates_checked(false, Ok(Updated::default()), Ok(None));
        assert_eq!(c.view().title, "English", "silent when nothing changed");
        c.updates_checked(false, Err(offline()), Err(offline()));
        assert_eq!(c.view().title, "English", "silent when offline");
        c.tick(at(24 * 3600 * 1000 + 200), None);
        assert_eq!(log(&mut c), ["prepare en", "updates false", "updates false"]);

        c.check_updates();
        assert_eq!(c.view().title, "Checking for updates…");
        c.updates_checked(true, Ok(Updated { files: vec!["en-ru-uk.tzf".into()], needs_newer_app: false }), Ok(None));
        assert_eq!(c.view().title, "Speech models updated");
        assert_eq!(log(&mut c), ["updates true", "refresh en-ru-uk.tzf", "prepare en"]);
    }

    fn offline() -> Problem {
        Problem::Network("offline".into())
    }

    fn newer(c: &mut Controller<Fake>, asked: bool) {
        c.updates_checked(asked, Ok(Updated::default()), Ok(Some("0.3.0".into())));
    }

    #[test]
    fn says_what_a_check_found() {
        let mut c = ready(true);
        c.updates_checked(true, Ok(Updated::default()), Ok(None));
        assert_eq!(c.view().title, "Everything is up to date");
        c.updates_checked(true, Ok(Updated::default()), Err(offline()));
        assert_eq!((c.view().title.as_str(), c.view().problem), ("Couldn't check for updates", true));
        c.updates_checked(true, Ok(Updated { files: vec![], needs_newer_app: true }), Ok(None));
        assert_eq!(c.view().title, "A newer model is available");
        c.updates_checked(true, Ok(Updated { files: vec![], needs_newer_app: true }), Ok(Some("0.3.0".into())));
        assert_eq!(c.view().title, "Say It Down 0.3.0 is available");
    }

    #[test]
    fn updates_itself_and_says_so_when_nothing_else_goes_on() {
        let mut c = ready(true);
        c.devices.updates_silently = true;
        newer(&mut c, false);
        assert_eq!(log(&mut c), ["install update"]);
        assert_eq!(c.view().title, "English", "silent while it installs");
        c.hold(true);
        c.app_installed(Ok(()));
        c.tick(at(2000), None);
        assert_eq!(c.view().title, "One moment…", "not while the user talks");
        c.let_go(false);
        c.microphone_stopped(None);
        c.heard(Heard::Stopped);
        c.tick(at(20_000), None);
        assert_eq!((c.view().title.as_str(), c.view().action), ("Say It Down 0.3.0 is ready", "Restart"));
        log(&mut c);
        c.act();
        assert_eq!(log(&mut c), ["restart"]);
        c.tick(at(60_000), None);
        assert_eq!(c.view().title, "English", "once is enough");
        c.updates_checked(true, Ok(Updated::default()), Ok(None));
        assert_eq!(c.view().action, "Restart", "but also when asked");
    }

    #[test]
    fn asks_before_an_update_where_the_system_would_ask() {
        let mut c = ready(true);
        newer(&mut c, false);
        c.tick(at(2000), None);
        assert_eq!((c.view().title.as_str(), c.view().action), ("Say It Down 0.3.0 is available", "Update"));
        assert_eq!(log(&mut c), Vec::<String>::new());
        c.act();
        assert_eq!(log(&mut c), ["install update"]);
        c.download_progress(APP, 5_000_000, 20_000_000);
        let view = c.view();
        assert_eq!((view.title.as_str(), view.detail.as_str(), view.progress), ("Updating to 0.3.0", "Downloading, 5 of 20 MB", Some(0.25)));
        newer(&mut c, false);
        assert_eq!(log(&mut c), Vec::<String>::new(), "not twice");
        c.app_installed(Ok(()));
        c.tick(at(3000), None);
        assert_eq!(c.view().action, "Restart");
    }

    #[test]
    fn tells_of_an_update_after_a_download() {
        let mut c = Controller::new(Fake::default(), english(), Shortcut { keys: "", works: None }, true);
        c.tick(at(1000), None);
        newer(&mut c, false);
        c.tick(at(2000), None);
        assert_eq!(c.view().title, "English isn't downloaded yet");
        c.devices.installed.push("en-ru-uk.tzf".into());
        c.downloaded(c.voice.clone().unwrap(), Ok(()));
        c.tick(at(3000), None);
        assert_eq!(c.view().title, "English is ready");
        c.tick(at(8000), None);
        assert_eq!(c.view().title, "Say It Down 0.3.0 is available");
    }

    #[test]
    fn leaves_the_app_as_it_is_if_the_user_wants_that() {
        let mut c = ready(true);
        c.devices.updates_silently = true;
        c.set_keeps_updated(false);
        c.tick(at(25 * 3600 * 1000), None);
        assert_eq!(log(&mut c), ["updates false without app"]);
        c.check_updates();
        newer(&mut c, true);
        assert_eq!(log(&mut c), ["updates true"], "asks before it installs");
        assert_eq!(c.view().action, "Update");
    }

    #[test]
    fn a_meeting_is_not_ended_by_an_update() {
        let mut c = ready(true);
        c.devices.updates_silently = true;
        newer(&mut c, false);
        c.start_meeting(None);
        c.app_installed(Ok(()));
        c.tick(at(20_000), None);
        assert!(c.view().title.starts_with("Writing"), "{}", c.view().title);
        c.updates_checked(true, Ok(Updated::default()), Ok(None));
        assert_eq!((c.view().title.as_str(), c.view().action), ("Say It Down 0.3.0 is ready", ""));
        log(&mut c);
        c.act();
        assert_eq!(log(&mut c), Vec::<String>::new());
    }

    #[test]
    fn a_failed_update_can_be_tried_again_or_downloaded() {
        let mut c = ready(true);
        c.devices.updates_silently = true;
        newer(&mut c, false);
        c.app_installed(Err(offline()));
        assert_eq!(c.view().title, "English", "silent: the next check tries again");
        newer(&mut c, true);
        c.app_installed(Err(offline()));
        assert_eq!((c.view().title.as_str(), c.view().action), ("Couldn't update Say It Down", "Retry"));
        log(&mut c);
        c.act();
        assert_eq!(log(&mut c), ["install update"]);
        c.app_installed(Err(Problem::Disk(std::io::Error::other("read-only"))));
        assert_eq!(c.view().action, "Download");
        c.act();
        assert_eq!(log(&mut c), ["downloads"]);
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
