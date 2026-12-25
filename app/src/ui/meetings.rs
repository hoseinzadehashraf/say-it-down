//! The window with all meetings, and the text of the one that is being written.

use super::*;
use crate::recording::KINDS;
use crate::transcripts::{Exported, Line, Saved, Translated, export, list, name_of, name_speakers, read, rename, speakers};

/// The first in the list of languages for a meeting.
const AS_KEYBOARD: &str = "Same as the keyboard";
/// In logical pixels, without a translation.
pub(super) const WIDE: f32 = 940.0;
/// What the translation adds.
pub(super) const SECOND: f32 = 420.0;

#[derive(Default)]
pub struct Meetings {
    window: RefCell<Option<MeetingsWindow>>,
    all: RefCell<Vec<Saved>>,
    /// The text that the window shows.
    pub(super) rows: RefCell<Rc<VecModel<TextRow>>>,
    /// The one whose text the window shows.
    pub(super) chosen: RefCell<Option<PathBuf>>,
    pub(super) live: RefCell<Option<Live>>,
    /// The meeting that has just ended: its text is shown from the end, where the new lines are.
    ended: RefCell<Option<PathBuf>>,
    /// The window has got its room for the translation. What the user makes of it then stays.
    pub(super) widened: Cell<bool>,
}

/// The text of the meeting that is being written.
pub(super) struct Live {
    pub(super) path: PathBuf,
    pub(super) rows: Rc<VecModel<TextRow>>,
    /// Whether the translations that are in the text go out at the end.
    pub(super) takes_out: bool,
    who: Who,
    /// How many rows at the end may still change.
    hearing: usize,
}

/// Who has spoken in a text until now.
#[derive(Clone, Default)]
struct Who {
    /// The last one, who is not named again.
    last: String,
    /// In the order in which they came.
    seen: Vec<String>,
}

impl Who {
    /// For `Theme.speaker`: each of them has another colour, until there are too many.
    fn tint(&mut self, name: &str) -> i32 {
        const COLOURS: usize = 5;
        match name {
            "" | "Others" => -1,
            "Me" => 0,
            _ => {
                let i = self.seen.iter().position(|seen| seen == name).unwrap_or_else(|| {
                    self.seen.push(name.into());
                    self.seen.len() - 1
                });
                (i % COLOURS) as i32 + 1
            }
        }
    }
}

impl Live {
    /// Returns the translation that it had while it was being said, or an empty text.
    fn add(&mut self, line: &Line) -> slint::SharedString {
        let row = row(line, &mut self.who);
        let first = self.rows.row_count() - self.hearing;
        let early = self.rows.iter().skip(first).find(|old| begins_alike(&old.text, &row.text)).map(|old| old.translation);
        self.rows.insert(first, row);
        early.unwrap_or_default()
    }

    fn hear(&mut self, lines: &[Line]) {
        let who = &mut self.who.clone();
        let first = self.rows.row_count() - self.hearing;
        let old: Vec<TextRow> = self.rows.iter().skip(first).collect();
        // The translation stays until there is one of the longer text
        let early = |i: usize, new: &TextRow| {
            let same = old.iter().find(|old| begins_alike(&old.text, &new.text)).or(old.get(i).filter(|old| old.time == new.time));
            same.map(|old| old.translation.clone()).unwrap_or_default()
        };
        let new = lines.iter().map(|line| TextRow { hearing: true, ..row(line, who) }).enumerate();
        let new: Vec<TextRow> = new.map(|(i, row)| TextRow { translation: early(i, &row), ..row }).collect();
        for (i, row) in new.iter().enumerate() {
            if i < self.hearing { self.rows.set_row_data(first + i, row.clone()) } else { self.rows.push(row.clone()) }
        }
        (new.len()..self.hearing).for_each(|_| drop(self.rows.remove(first + new.len())));
        self.hearing = new.len();
    }
}

/// Whether both are the same sentence at different times, by the first two words. Later ones may have been corrected.
pub(super) fn begins_alike(a: &str, b: &str) -> bool {
    let plain = |word: &str| word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let mut words = a.split_whitespace().zip(b.split_whitespace()).take(2).peekable();
    words.peek().is_some() && words.all(|(a, b)| plain(a) == plain(b))
}

/// `who`: of the lines before.
fn row(line: &Line, who: &mut Who) -> TextRow {
    let name = if who.last == line.name { "" } else { &line.name };
    let row = TextRow {
        time: line.time.as_str().into(),
        name: name.into(),
        text: line.text.as_str().into(),
        heading: line.is_heading(),
        hearing: false,
        right_to_left: is_right_to_left(&line.text),
        tint: who.tint(&line.name),
        ..TextRow::default()
    };
    who.last.clone_from(&line.name);
    row
}

/// By the first letter that has a direction: Hebrew and Arabic letters are together.
fn is_right_to_left(text: &str) -> bool {
    text.chars().find(|c| c.is_alphabetic()).is_some_and(|c| matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}'))
}

fn rows(lines: &[Line]) -> (Rc<VecModel<TextRow>>, Who) {
    let mut who = Who::default();
    (Rc::new(VecModel::from_iter(lines.iter().map(|line| row(line, &mut who)))), who)
}

impl App {
    pub(super) fn open_meetings(&self) {
        if self.meetings.window.borrow().is_none() {
            let window = match MeetingsWindow::new() {
                Ok(window) => window,
                Err(e) => return eprintln!("meetings: {e}"),
            };
            let languages = voices::all().into_iter().map(|(_, name)| name.into());
            window.set_languages(ModelRc::new(VecModel::from_iter([AS_KEYBOARD.into()].into_iter().chain(languages))));
            window.on_find_language(|query| {
                let keyboard = AS_KEYBOARD.to_lowercase().contains(&query.trim().to_lowercase()).then_some(0);
                let found = voices::find(&query).into_iter().map(|i| i as i32 + 1);
                ModelRc::new(VecModel::from_iter(keyboard.into_iter().chain(found)))
            });
            let chosen = self.settings.borrow().meeting_language.clone();
            window.set_language(voices::all().iter().position(|l| Some(l.0) == chosen.as_deref()).map_or(0, |i| i as i32 + 1));
            forward!(window, on_language_changed, |app, index| {
                let language = usize::try_from(index - 1).ok().and_then(|i| voices::all().get(i).map(|l| l.0.to_string()));
                app.change_settings(|s| s.meeting_language = language);
                app.use_meeting_language();
            });
            forward!(window, on_start_page_clicked, |app| app.close_text());
            forward!(window, on_new_clicked, |app| app.control(|c| c.start_meeting(None)));
            forward!(window, on_continue_clicked, |app| {
                let onto = app.meetings.chosen.borrow().clone();
                app.control(|c| c.start_meeting(onto));
            });
            forward!(window, on_import_clicked, |_app| {
                // It waits for the user
                let owner = platform::active_window();
                std::thread::spawn(move || platform::choose_recording(owner, &KINDS).map(|path| tell(News::Import(path))));
            });
            forward!(window, on_stop_clicked, |app| app.control(|c| c.stop_meeting()));
            forward!(window, on_cancel_clicked, |app| app.control(|c| c.cancel_meeting()));
            forward!(window, on_meeting_clicked, |app, index| {
                let path = app.meetings.all.borrow().get(index as usize).map(|m| m.path.clone());
                if let Some(path) = path {
                    app.choose_meeting(path);
                }
            });
            forward!(window, on_renamed, |app, name| app.rename_meeting(&name));
            forward!(window, on_names_clicked, |app| app.with_meetings(|w| w.set_naming(!w.get_naming())));
            forward!(window, on_save_names_clicked, |app| app.save_names());
            forward!(window, on_open_clicked, |app| {
                if let Some(path) = &*app.meetings.chosen.borrow() {
                    platform::open_file(path);
                }
            });
            forward!(window, on_export_clicked, |app, with_text, with_translation| {
                if let Some(path) = app.meetings.chosen.borrow().clone() {
                    let (translations, language) = (app.translation.translations.clone(), app.language_in_export().filter(|_| with_translation));
                    std::thread::spawn(move || {
                        let of = |text: &str| translations.get(&path, language.as_ref()?, text);
                        let translated = language.as_deref().map(|language| Translated { language, of: &of, with_text });
                        let result = export(&path, translated);
                        tell(News::Exported(path, result.map_err(|e| e.to_string())));
                    });
                }
            });
            self.prepare_translation(&window);
            window.set_bin(platform::BIN.into());
            forward!(window, on_delete_clicked, |app| {
                if let Some(path) = app.meetings.chosen.borrow().clone() {
                    // Windows may ask something, if there is no Recycle Bin
                    std::thread::spawn(move || {
                        let result = platform::discard(&path);
                        tell(News::Deleted(path, result.map_err(|e| e.to_string())));
                    });
                }
            });
            forward!(window, on_closed, |app| app.with_meetings(|w| drop(w.hide())));
            *self.meetings.window.borrow_mut() = Some(window);
        }
        self.list_meetings();
        self.render_meetings();
        self.with_meetings(|window| {
            window.global::<Theme>().set_animated(platform::is_animated());
            if let Err(e) = window.show() {
                eprintln!("meetings: {e}");
            }
            bring_to_front(window);
        });
    }

    pub(super) fn with_meetings(&self, action: impl FnOnce(&MeetingsWindow)) {
        if let Some(window) = &*self.meetings.window.borrow() {
            action(window);
        }
    }

    /// Reads the folder, which can take a moment. `News::Meetings` brings the result.
    fn list_meetings(&self) {
        let folder = self.controller.borrow().devices.meeting_folder.clone();
        let (people, translations) = (self.people.clone(), self.translation.translations.clone());
        std::thread::spawn(move || {
            people.tidy(&folder);
            translations.tidy(&folder);
            tell(News::Meetings(list(&folder)));
        });
    }

    pub(super) fn meetings_listed(&self, mut all: Vec<Saved>) {
        // The file of a new one is empty until someone speaks
        if let Some(live) = &*self.meetings.live.borrow()
            && !all.iter().any(|m| m.path == live.path)
        {
            all.insert(0, Saved { path: live.path.clone(), name: name_of(&live.path), began: String::new(), latest: String::new(), people: vec![] });
        }
        *self.meetings.all.borrow_mut() = all;
        self.render_list();
    }

    pub(super) fn render_list(&self) {
        let (all, chosen, live) = (self.meetings.all.borrow(), self.meetings.chosen.borrow(), self.meetings.live.borrow());
        self.with_meetings(|window| {
            let item = |m: &Saved| {
                let people = if m.people.is_empty() { String::new() } else { format!(" · {}", m.people.join(", ")) };
                let live = live.as_ref().is_some_and(|l| l.path == m.path);
                let detail = match live {
                    true => "Being written now".into(),
                    false if self.is_being_translated(&m.path) => "Translating…".into(),
                    false => format!("{}{people}", m.latest),
                };
                MeetingItem { name: m.name.as_str().into(), detail: detail.into(), live }
            };
            window.set_meetings(ModelRc::new(VecModel::from_iter(all.iter().map(item))));
            window.set_chosen(all.iter().position(|m| Some(&m.path) == chosen.as_ref()).map_or(-1, |i| i as i32));
        });
    }

    pub(super) fn render_meetings(&self) {
        let controller = self.controller.borrow();
        self.with_meetings(|window| {
            window.set_in_meeting(controller.is_in_meeting());
            window.set_is_import(controller.is_importing());
            window.set_is_ending(controller.is_meeting_ending());
            window.set_is_waiting(controller.is_meeting_awaited());
            window.set_status(controller.meeting_status().into());
            window.set_progress(controller.meeting_progress().unwrap_or(-1.0));
        });
    }

    /// Shows the text of a meeting.
    pub(super) fn choose_meeting(&self, path: PathBuf) {
        self.with_meetings(|window| {
            window.set_naming(false);
            window.set_deleting(false);
            window.set_exporting(false);
            window.set_setting_up(false);
            window.set_message("".into());
        });
        *self.meetings.chosen.borrow_mut() = Some(path.clone());
        self.render_list();
        let live = self.meetings.live.borrow().as_ref().filter(|live| live.path == path).map(|live| live.rows.clone());
        if let Some(rows) = live {
            return self.show_text(rows, true, &[]);
        }
        std::thread::spawn(move || {
            let lines = read(&path).map_err(|e| eprintln!("{}: {e}", path.display()));
            tell(News::MeetingRead(path, lines.ok()));
        });
    }

    pub(super) fn meeting_read(&self, path: PathBuf, lines: Option<Vec<Line>>) {
        let is_live = self.meetings.live.borrow().as_ref().is_some_and(|live| live.path == path);
        if self.meetings.chosen.borrow().as_ref() != Some(&path) || is_live {
            return; // the user has chosen another
        }
        let Some(lines) = lines else {
            self.close_text();
            return self.list_meetings();
        };
        self.show_text(rows(&lines).0, false, &lines);
        let has_ended = self.meetings.ended.take().is_some_and(|ended| ended == path);
        if has_ended {
            // The end has corrected some lines
            self.translate_new_lines();
        }
        // Also what came while the file could not be changed
        self.put_into_text(&path);
        self.with_meetings(|window| if has_ended { window.invoke_to_end() } else { window.invoke_to_top() });
    }

    fn show_text(&self, rows: Rc<VecModel<TextRow>>, is_live: bool, lines: &[Line]) {
        let name = self.meetings.chosen.borrow().as_deref().map(name_of).unwrap_or_default();
        *self.meetings.rows.borrow_mut() = rows.clone();
        self.show_translations();
        self.with_meetings(|window| {
            window.set_rows(rows.into());
            window.set_follows(true);
            window.set_is_live(is_live);
            window.set_name(name.as_str().into());
            window.set_new_name(name.as_str().into());
            let mut who = Who::default();
            lines.iter().for_each(|line| _ = who.tint(&line.name));
            let row = |s: crate::transcripts::Speaker| SpeakerRow { tint: who.tint(&s.name), name: s.name.into(), said: s.said.into(), new_name: "".into() };
            window.set_speakers(ModelRc::new(VecModel::from_iter(speakers(lines).into_iter().map(row))));
            window.set_has_text(true);
            if window.get_translating() && !self.meetings.widened.replace(true) {
                resize(window, |now| now.max(WIDE + SECOND));
            }
        });
    }

    fn close_text(&self) {
        *self.meetings.chosen.borrow_mut() = None;
        self.with_meetings(|window| {
            window.set_has_text(false);
            window.set_is_live(false);
            window.set_naming(false);
            window.set_deleting(false);
            window.set_exporting(false);
            window.set_message("".into());
        });
        self.render_list();
    }

    /// What the meeting reports. The controller hears it too.
    pub(super) fn meeting_goes_on(&self, progress: &Progress) {
        let mut borrowed = self.meetings.live.borrow_mut();
        match (progress, &mut *borrowed) {
            (Progress::Began(path, lines), _) => {
                self.translation.translations.meeting_began(path);
                let (rows, who) = rows(lines);
                *borrowed = Some(Live { path: path.clone(), rows, takes_out: false, who, hearing: 0 });
                drop(borrowed);
                self.open_meetings();
                self.choose_meeting(path.clone());
            }
            (Progress::Wrote(line), Some(live)) => {
                let (early, rows) = (live.add(line), live.rows.clone());
                drop(borrowed);
                self.translate_new_lines();
                self.keep_early(&rows, &line.text, &early);
            }
            (Progress::Hearing(lines), Some(live)) => {
                live.hear(lines);
                let rows = live.rows.clone();
                drop(borrowed);
                self.translate_open_lines(&rows, lines);
            }
            (Progress::Renamed(Ok(path)), Some(live)) => {
                let from = std::mem::replace(&mut live.path, path.clone());
                self.meeting_has_name(&from, path);
            }
            (Progress::Renamed(Err(problem)), _) => self.with_meetings(|w| w.set_message(problem.as_str().into())),
            (Progress::Ended(end), Some(_)) => {
                let Live { path, takes_out, .. } = borrowed.take().unwrap();
                self.translation.translator.hear("", vec![], vec![]);
                drop(borrowed);
                self.controller.borrow_mut().translation_goes_on(self.is_being_translated(&path));
                if takes_out {
                    self.take_out_of_text(&path);
                }
                self.put_into_text(&path);
                self.list_meetings();
                let is_chosen = self.meetings.chosen.borrow().as_ref() == Some(&path);
                // Of a new one without a word, there is nothing left
                if is_chosen && path.exists() {
                    *self.meetings.ended.borrow_mut() = Some(path.clone());
                    self.choose_meeting(path);
                } else if is_chosen {
                    self.close_text();
                }
                if is_chosen && let End::Silent = end {
                    let message = if self.controller.borrow().is_importing() {
                        "No words were found in the recording. Choose the language that is spoken in it, and import it again."
                    } else {
                        "Nobody spoke, so nothing was added."
                    };
                    self.with_meetings(|w| w.set_message(message.into()));
                }
            }
            _ => {}
        }
    }

    fn rename_meeting(&self, name: &str) {
        let Some(path) = self.meetings.chosen.borrow().clone() else { return };
        if self.meetings.live.borrow().as_ref().is_some_and(|live| live.path == path) {
            // Only the one who writes the file can do it now
            if let Some(meeting) = &self.controller.borrow().devices.meeting {
                meeting.rename(name);
            }
            return;
        }
        match rename(&path, name) {
            Ok(new) => {
                self.people.meeting_renamed(&path, &new);
                self.meeting_has_name(&path, &new);
            }
            Err(problem) => self.with_meetings(|w| w.set_message(problem.into())),
        }
    }

    fn meeting_has_name(&self, from: &Path, path: &Path) {
        self.controller.borrow_mut().meeting_renamed(from, path);
        self.translation.translations.meeting_renamed(from, path);
        self.meetings.all.borrow_mut().iter_mut().filter(|m| m.path == from).for_each(|m| (m.path, m.name) = (path.into(), name_of(path)));
        if self.meetings.chosen.borrow().as_deref() == Some(from) {
            *self.meetings.chosen.borrow_mut() = Some(path.into());
            self.with_meetings(|window| {
                window.set_name(name_of(path).into());
                window.set_new_name(name_of(path).into());
                window.set_message("".into());
            });
        }
        self.list_meetings();
    }

    fn save_names(&self) {
        let Some(path) = self.meetings.chosen.borrow().clone() else { return };
        let mut names = vec![];
        self.with_meetings(|window| {
            for row in window.get_speakers().iter() {
                // A colon ends the name in the text
                let new = row.new_name.replace(':', " ").split_whitespace().collect::<Vec<_>>().join(" ");
                if !new.is_empty() && new != row.name.as_str() {
                    names.push((row.name.to_string(), new));
                }
            }
        });
        if names.is_empty() {
            return self.with_meetings(|w| w.set_message("Write a name first".into()));
        }
        match name_speakers(&path, &names) {
            Ok(()) => {
                let known = self.people.named(&path, &names);
                self.show_people();
                self.choose_meeting(path);
                self.list_meetings();
                let mut message = "The names are in the text.".to_string();
                if !known.is_empty() {
                    message += &format!(" The next meetings will recognise {}.", known.join(", "));
                }
                self.with_meetings(|w| w.set_message(message.into()));
            }
            Err(e) => {
                eprintln!("{}: {e}", path.display());
                self.with_meetings(|w| w.set_message("Couldn't change the file. Is it open in another app, or gone?".into()));
            }
        }
    }

    pub(super) fn deleted(&self, path: &Path, result: Result<(), String>) {
        let is_chosen = self.meetings.chosen.borrow().as_deref() == Some(path);
        if let Err(e) = result {
            eprintln!("{}: {e}", path.display());
            if is_chosen && path.exists() {
                self.with_meetings(|w| w.set_message("Couldn't delete it. Is the file open in another app?".into()));
            }
        } else {
            self.forget_translation(path);
            if is_chosen {
                self.close_text();
                self.with_meetings(|w| w.set_message(format!("“{}” is in the {}.", name_of(path), platform::BIN).into()));
            }
        }
        self.list_meetings();
    }

    pub(super) fn exported(&self, path: &Path, result: Result<Exported, String>) {
        let message = match result {
            Ok(Exported::Nothing) => "Nothing is translated into this language yet, so there is nothing to export.".into(),
            Ok(Exported::To(to, missing)) => {
                if let Some(folder) = to.parent() {
                    platform::open_file(folder);
                }
                let name = to.file_name().unwrap_or_default().to_string_lossy();
                let missing = match missing {
                    0 => String::new(),
                    1 => " 1 line has no translation in it.".into(),
                    n => format!(" {n} lines have no translation in it."),
                };
                format!("Exported as {name}, next to the text.{missing}")
            }
            Err(e) => {
                eprintln!("{}: {e}", path.display());
                "Couldn't export it. Check the free space on your disk, and that apps may write in your Documents folder.".into()
            }
        };
        if self.meetings.chosen.borrow().as_deref() == Some(path) {
            self.with_meetings(|w| w.set_message(message.into()));
        }
    }
}

/// Gives the window another width, from what it is, and keeps it on the screen. All in logical pixels.
pub(super) fn resize(window: &MeetingsWindow, width: impl FnOnce(f32) -> f32 + 'static) {
    let weak = window.as_weak();
    // The first time, the window is only made once we return
    Timer::single_shot(Duration::from_millis(if window.window().is_visible() { 0 } else { 40 }), move || {
        let Some(window) = weak.upgrade() else { return };
        let window = window.window();
        if window.is_maximized() || window.is_fullscreen() {
            return; // there is no more room
        }
        let (scale, size, at) = (window.scale_factor(), window.size(), window.position());
        let area = window.with_winit_window(|w| platform::work_area(w, at.x, at.y)).flatten();
        // On a Mac the desktop is measured in points, and there the system keeps windows on the screen
        let area = area.filter(|_| !platform::DESKTOP_IN_POINTS);
        let widest = area.as_ref().map_or(u32::MAX, |a| (a.right - a.left).max(0) as u32);
        let width = ((width(size.width as f32 / scale) * scale) as u32).min(widest);
        window.set_size(slint::PhysicalSize::new(width, size.height));
        if let Some(area) = area {
            let x = at.x.min(area.right - width as i32).max(area.left);
            if x != at.x {
                window.set_position(slint::PhysicalPosition::new(x, at.y));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(name: &str, text: &str) -> Line {
        Line { time: "10:00:00".into(), name: name.into(), text: text.into() }
    }

    #[test]
    fn what_is_heard_stays_below_what_is_written() {
        let heading = Line { text: "Meeting on 2026-03-09 at 10:00, in English".into(), ..Line::default() };
        let (rows, who) = rows(&[heading]);
        let mut live = Live { path: PathBuf::new(), rows, takes_out: false, who, hearing: 0 };
        let seen = |live: &Live| live.rows.iter().map(|r| format!("{}{}:{}", if r.hearing { "~" } else { "" }, r.name, r.text)).skip(1).collect::<Vec<_>>();
        live.hear(&[line("Me", "Shall"), line("Others", "Hm")]);
        assert_eq!(seen(&live), ["~Me:Shall", "~Others:Hm"]);
        live.hear(&[line("Me", "Shall we")]);
        live.add(&line("Me", "Shall we start?"));
        assert_eq!(seen(&live), ["Me:Shall we start?", "~Me:Shall we"]);
        live.hear(&[line("Me", "Good"), line("Others", "Yes")]);
        assert_eq!(seen(&live), ["Me:Shall we start?", "~:Good", "~Others:Yes"], "who goes on is not named again");
        live.hear(&[]);
        live.add(&line("Speaker 1", "Yes."));
        assert_eq!(seen(&live), ["Me:Shall we start?", "Speaker 1:Yes."]);
        assert!(live.rows.row_data(0).unwrap().heading);
    }

    #[test]
    fn an_early_translation_stays_with_its_sentence() {
        let mut live = Live { path: PathBuf::new(), rows: Rc::default(), takes_out: false, who: Who::default(), hearing: 0 };
        let shown = |live: &Live| live.rows.iter().map(|r| r.translation.to_string()).collect::<Vec<_>>();
        live.hear(&[line("Me", "Shall we")]);
        live.rows.set_row_data(0, TextRow { translation: "Sollen wir".into(), ..live.rows.row_data(0).unwrap() });
        live.hear(&[line("Me", "Shall we start? Good")]);
        assert_eq!(shown(&live), ["Sollen wir"]);
        assert_eq!(live.add(&line("Me", "Shall we start?")), "Sollen wir");
        live.hear(&[Line { time: "11:11:11".into(), ..line("Me", "Good, then") }]);
        assert_eq!(shown(&live), ["", ""], "another sentence");
        assert!(begins_alike("Good", "good, then") && !begins_alike("Good then", "Good. Now") && !begins_alike("", "Good"));
    }

    #[test]
    fn each_speaker_has_a_colour() {
        let said = ["Me", "Speaker 2", "Others", "Speaker 1", "Speaker 2", "Me"].map(|name| line(name, "Yes."));
        assert_eq!(rows(&said).0.iter().map(|r| r.tint).collect::<Vec<_>>(), [0, 1, -1, 2, 1, 0]);
        let mut who = Who::default();
        assert_eq!((1..=6).map(|i| who.tint(&format!("Speaker {i}"))).collect::<Vec<_>>(), [1, 2, 3, 4, 5, 1]);
    }

    #[test]
    fn knows_the_direction_of_a_text() {
        for (text, expected) in [("سلام", true), ("12: «سلام» OK", true), ("שלום", true), ("Hello سلام", false), ("123", false), ("你好", false)]
        {
            assert_eq!(is_right_to_left(text), expected, "{text}");
        }
    }
}
