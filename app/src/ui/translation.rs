//! Shows the translation next to the text of a meeting, and sets up the service for it.

use super::meetings::{SECOND, WIDE, begins_alike, resize};
use super::*;
use crate::transcripts::{has_draft, put_translations};
use crate::translate::{COMING, Key, Problem, Translations, Translator};
use std::collections::{HashMap, HashSet};
use std::time::Instant;

pub struct Translation {
    pub translations: Translations,
    pub translator: Translator,
    key: Key,
    /// Why it does not go on, if so.
    trouble: RefCell<Option<String>>,
    jobs: RefCell<Vec<Job>>,
}

/// What is on its way for a meeting. It ends when nothing is left.
struct Job {
    /// It may have got another name since.
    meeting: PathBuf,
    language: String,
    /// The lines without a translation yet.
    left: HashSet<String>,
    /// How many there were.
    total: usize,
    began: Instant,
}

impl Job {
    fn add(&mut self, texts: &[String]) {
        self.total += texts.iter().filter(|text| self.left.insert((*text).clone())).count();
    }

    fn done(&mut self, pairs: &[(String, String)]) {
        pairs.iter().for_each(|(text, _)| _ = self.left.remove(text));
    }
}

impl Translation {
    /// `folder`: the app's own.
    pub fn new(folder: &Path) -> Translation {
        let translations = Translations::new(folder.join("translations"));
        let translator = Translator::new(translations.clone(), |outcome| tell(News::Translation(outcome)));
        Translation { translations, translator, key: Key(folder.join("translation.key")), trouble: RefCell::new(None), jobs: RefCell::default() }
    }
}

/// Whether someone said it, and it is final.
fn is_said(row: &TextRow) -> bool {
    !row.heading && !row.hearing && !row.time.is_empty()
}

/// Whether its translation is not complete.
fn is_awaited(row: &TextRow) -> bool {
    row.translation.ends_with(COMING) || row.translation.is_empty() && is_said(row)
}

/// Puts translations next to their lines. `is_final`: then they also replace what is there, as a service may have begun
/// with something else, such as the line itself. The same words mean the same in any meeting.
fn put(rows: &VecModel<TextRow>, pairs: &HashMap<String, String>, is_final: bool) {
    change(rows, |row| if is_awaited(row) || is_final && is_said(row) { pairs.get(row.text.as_str()).cloned() } else { None });
}

fn change(rows: &VecModel<TextRow>, new: impl Fn(&TextRow) -> Option<String>) {
    for (i, row) in rows.iter().enumerate() {
        if let Some(translation) = new(&row).filter(|new| *new != row.translation.as_str()) {
            rows.set_row_data(i, TextRow { translation: translation.into(), ..row });
        }
    }
}

/// Marks what has no translation as coming, and returns it. `is_new`: only what was said since the last heading. Older
/// text is only sent when the user wants that.
fn untranslated(rows: &VecModel<TextRow>, is_new: bool) -> Vec<String> {
    let from = if is_new { rows.iter().enumerate().filter(|(_, row)| row.heading).last().map_or(0, |(i, _)| i) } else { 0 };
    let mut texts = vec![];
    for i in from..rows.row_count() {
        if let Some(row) = rows.row_data(i).filter(|row| is_said(row) && row.translation.is_empty()) {
            texts.push(row.text.to_string());
            rows.set_row_data(i, TextRow { translation: COMING.into(), ..row });
        }
    }
    texts
}

impl App {
    /// The code of the language to translate into, and its name.
    fn translation_language(&self) -> (String, String) {
        let chosen = self.settings.borrow().translate_to.clone().unwrap_or_else(|| platform::default_language().primary().to_string());
        let all = voices::all();
        let found = all.iter().find(|l| l.0 == chosen).or(all.iter().find(|l| l.0 == "en"));
        found.map_or(("en".into(), "English".into()), |l| (l.0.into(), l.1.clone()))
    }

    fn service(&self) -> Service {
        Service { key: self.translation.key.read(), ..self.service_without_key() }
    }

    fn service_without_key(&self) -> Service {
        let settings = self.settings.borrow();
        Service { address: settings.translate_address.clone(), key: String::new(), model: settings.translate_model.clone() }
    }

    pub(super) fn prepare_translation(&self, window: &MeetingsWindow) {
        window.set_translate_languages(ModelRc::new(VecModel::from_iter(voices::all().into_iter().map(|(_, name)| name.into()))));
        window.on_find_translate_language(|query| ModelRc::new(VecModel::from_iter(voices::find(&query).into_iter().map(|i| i as i32))));
        let language = self.translation_language().0;
        window.set_translate_language(voices::all().iter().position(|l| l.0 == language).map_or(0, |i| i as i32));
        forward!(window, on_translate_toggled, |app, on| app.switch_translation(on));
        forward!(window, on_translate_language_changed, |app, index| {
            let language = voices::all().get(index as usize).map(|l| l.0.to_string());
            app.change_settings(|s| s.translate_to = language);
            app.start_translation();
        });
        forward!(window, on_translate_rest_clicked, |app| {
            let path = app.meetings.chosen.borrow().clone();
            let texts = untranslated(&app.meetings.rows.borrow(), false);
            if let Some(path) = path {
                // At once, also after a problem
                app.translation.translator.set_service(Some(app.service()));
                app.send_lines(&path, texts);
            }
        });
        window.set_translate_early(self.settings.borrow().translate_early);
        forward!(window, on_translate_early_changed, |app, on| {
            app.change_settings(|s| s.translate_early = on);
            if !on {
                app.translation.translator.hear("", vec![], vec![]);
                let live = app.meetings.live.borrow().as_ref().map(|live| live.rows.clone());
                live.inspect(|rows| change(rows, |row| row.hearing.then(String::new)));
            }
        });
        window.set_translation_in_text(self.settings.borrow().translation_in_text);
        forward!(window, on_translation_in_text_changed, |app, on| {
            app.change_settings(|s| s.translation_in_text = on);
            let Some(path) = app.meetings.chosen.borrow().clone() else { return };
            if let Some(live) = app.meetings.live.borrow_mut().as_mut().filter(|live| live.path == path) {
                live.takes_out = !on;
            }
            if on { app.put_into_text(&path) } else { app.take_out_of_text(&path) }
        });
        forward!(window, on_set_up_clicked, |app| app.set_up_service());
        forward!(window, on_try_service_clicked, |app| app.try_service());
        forward!(window, on_remove_key_clicked, |app| {
            if let Err(e) = app.translation.key.save("") {
                eprintln!("translation: {e}");
            }
            app.switch_translation(false);
            app.with_meetings(|w| {
                w.set_has_key(false);
                w.set_setup_worked(true);
                w.set_setup_message("The key is deleted, and the translation is off.".into());
            });
        });
        if self.settings.borrow().translate {
            self.translation.translator.set_service(Some(self.service()));
            window.set_translating(true);
        }
        self.render_translation(window);
    }

    fn switch_translation(&self, on: bool) {
        if on && self.settings.borrow().translate_model.is_empty() {
            return self.set_up_service();
        }
        if on == self.settings.borrow().translate {
            return;
        }
        self.change_settings(|s| s.translate = on);
        self.with_meetings(|window| {
            window.set_translating(on);
            self.meetings.widened.set(on && window.get_has_text());
            if window.get_has_text() {
                // It may have got less than that, on a small screen
                resize(window, move |now| if on { now + SECOND } else { (now - SECOND).max(now.min(WIDE)) });
            }
        });
        self.start_translation();
    }

    /// With the service and language of now.
    fn start_translation(&self) {
        let is_on = self.settings.borrow().translate;
        *self.translation.trouble.borrow_mut() = None;
        // What waits may be for another language
        self.translation.translator.set_service(None);
        self.translation.jobs.borrow_mut().clear();
        if is_on {
            self.translation.translator.set_service(Some(self.service()));
        }
        self.show_translations();
        let chosen = self.meetings.chosen.borrow().clone();
        if let Some(path) = chosen {
            self.put_into_text(&path);
        }
        self.with_meetings(|window| self.render_translation(window));
        self.render_list();
    }

    fn render_translation(&self, window: &MeetingsWindow) {
        window.set_translation_right_to_left(voices::Language::new(&self.translation_language().0, "").voice().is_some_and(|v| v.right_to_left));
        let trouble = self.translation.trouble.borrow();
        window.set_translate_trouble(trouble.is_some());
        window.set_translate_status(trouble.clone().unwrap_or_else(|| format!("The text is sent to {}", self.service_without_key().host())).into());
        drop(trouble);
        self.render_job();
    }

    /// How far the translation of the chosen meeting is.
    fn render_job(&self) {
        let chosen = self.meetings.chosen.borrow();
        let (done, total) = chosen.as_deref().and_then(|path| self.job(path, |job| (job.total - job.left.len(), job.total))).unwrap_or_default();
        self.with_meetings(|window| {
            window.set_translated_lines(done as i32);
            window.set_lines_to_translate(total as i32);
        });
    }

    fn job<T>(&self, path: &Path, get: impl FnOnce(&Job) -> T) -> Option<T> {
        let jobs = self.translation.jobs.borrow();
        jobs.iter().find(|job| self.translation.translations.path_now(&job.meeting) == path).map(get)
    }

    pub(super) fn is_being_translated(&self, path: &Path) -> bool {
        self.job(path, |_| ()).is_some()
    }

    fn send_lines(&self, path: &Path, texts: Vec<String>) {
        if !texts.is_empty() {
            let language = self.translation_language().1;
            let is_new = !self.is_being_translated(path);
            {
                let mut jobs = self.translation.jobs.borrow_mut();
                if is_new {
                    jobs.push(Job { meeting: path.into(), language: language.clone(), left: HashSet::new(), total: 0, began: Instant::now() });
                }
                let job = jobs.iter_mut().find(|job| self.translation.translations.path_now(&job.meeting) == path);
                job.into_iter().for_each(|job| job.add(&texts));
            }
            self.translation.translator.translate(path, &language, texts);
            if is_new {
                self.render_list();
            }
        }
        self.count_untranslated();
        self.render_job();
    }

    fn lines_translated(&self, path: &Path, language: &str, pairs: &[(String, String)]) {
        /// The last sentences of a meeting take less than this.
        const LONG: Duration = Duration::from_secs(15);
        let mut jobs = self.translation.jobs.borrow_mut();
        let same = |job: &Job| self.translation.translations.path_now(&job.meeting) == path && job.language == language;
        let Some(i) = jobs.iter().position(same) else { return };
        jobs[i].done(pairs);
        if !jobs[i].left.is_empty() {
            return;
        }
        let job = jobs.remove(i);
        drop(jobs);
        self.render_list();
        if !self.is_live(path) {
            self.control(|c| c.translation_ended(path.into(), job.began.elapsed() > LONG));
        }
    }

    pub(super) fn forget_translation(&self, path: &Path) {
        self.translation.jobs.borrow_mut().retain(|job| self.translation.translations.path_now(&job.meeting) != path);
        self.translation.translator.forget(path);
    }

    /// What is translated already. The rest becomes empty.
    pub(super) fn show_translations(&self) {
        let is_on = self.settings.borrow().translate;
        let language = self.translation_language().1;
        let fill = |rows: &VecModel<TextRow>, path: &Path| {
            let coming = self.job(path, |job| job.left.clone()).unwrap_or_default();
            change(rows, |row| {
                let known = if is_on && is_said(row) { self.translation.translations.get(path, &language, &row.text) } else { None };
                Some(known.unwrap_or_else(|| if is_said(row) && coming.contains(row.text.as_str()) { COMING.into() } else { String::new() }))
            })
        };
        if let Some(live) = &*self.meetings.live.borrow() {
            fill(&live.rows, &live.path);
        }
        if let Some(path) = &*self.meetings.chosen.borrow()
            && !self.is_live(path)
        {
            fill(&self.meetings.rows.borrow(), path);
        }
        // The live one may have lost what was on its way
        if self.meetings.live.borrow().is_some() {
            self.translate_new_lines();
        }
        self.count_untranslated();
        self.render_job();
    }

    fn is_live(&self, path: &Path) -> bool {
        self.meetings.live.borrow().as_ref().is_some_and(|live| live.path == path)
    }

    /// Of the meeting that is being written, or has just ended.
    pub(super) fn translate_new_lines(&self) {
        if !self.settings.borrow().translate {
            return;
        }
        let live = self.meetings.live.borrow().as_ref().map(|live| (live.path.clone(), live.rows.clone()));
        let ended = || self.meetings.chosen.borrow().clone().map(|path| (path, self.meetings.rows.borrow().clone()));
        let Some((path, rows)) = live.or_else(ended) else { return };
        self.send_lines(&path, untranslated(&rows, true));
    }

    /// What is still being said, if the user wants that.
    pub(super) fn translate_open_lines(&self, rows: &VecModel<TextRow>, lines: &[Line]) {
        /// How many earlier lines help to understand them.
        const BEFORE: usize = 5;
        let is_wanted = {
            let s = self.settings.borrow();
            s.translate && s.translate_early
        };
        if is_wanted {
            let mut before: Vec<String> = rows.iter().filter(is_said).map(|row| row.text.to_string()).collect();
            before.drain(..before.len().saturating_sub(BEFORE));
            let lines = lines.iter().map(|line| line.text.clone()).collect();
            self.translation.translator.hear(&self.translation_language().1, before, lines);
        }
    }

    /// Shows what a line had while it was being said, until its own translation comes.
    pub(super) fn keep_early(&self, rows: &VecModel<TextRow>, text: &str, early: &str) {
        if !early.is_empty() {
            change(rows, |row| (row.translation == COMING && row.text == text).then(|| format!("{early} {COMING}")));
        }
    }

    /// The one that can go into the Markdown.
    pub(super) fn language_in_export(&self) -> Option<String> {
        self.settings.borrow().translate.then(|| self.translation_language().1)
    }

    /// While a meeting is being written, nothing else may change its file.
    fn can_change(&self, path: &Path) -> bool {
        let controller = self.controller.borrow();
        let is_busy = controller.is_meeting_starting() || self.is_live(path);
        !is_busy && path.exists() && !has_draft(&controller.devices.meeting_draft, path)
    }

    pub(super) fn take_out_of_text(&self, path: &Path) {
        if self.can_change(path) {
            self.report_text(path, put_translations(path, None));
        }
    }

    /// Puts what is translated into the text file, if the user wants that. What can't be done now is done at the end of
    /// the meeting, or when it is opened.
    pub(super) fn put_into_text(&self, path: &Path) {
        let is_wanted = {
            let s = self.settings.borrow();
            s.translate && s.translation_in_text
        };
        if is_wanted && self.can_change(path) {
            let language = self.translation_language().1;
            let of = |text: &str| self.translation.translations.get(path, &language, text);
            self.report_text(path, put_translations(path, Some(&of)));
        }
    }

    fn report_text(&self, path: &Path, result: std::io::Result<()>) {
        if let Err(e) = result {
            eprintln!("{}: {e}", path.display());
            self.with_meetings(|w| w.set_message("Couldn't change the text file. Is it open in another app, or gone?".into()));
        }
    }

    fn count_untranslated(&self) {
        let count = self.meetings.rows.borrow().iter().filter(|row| is_said(row) && row.translation.is_empty()).count();
        self.with_meetings(|w| w.set_untranslated(count as i32));
    }

    pub(super) fn translated(&self, outcome: Outcome) {
        if !self.settings.borrow().translate {
            return; // it was on its way
        }
        *self.translation.trouble.borrow_mut() = match outcome {
            Outcome::Trouble(why) => Some(why),
            Outcome::Early(language, pairs) => {
                if self.settings.borrow().translate_early
                    && language == self.translation_language().1
                    && let Some(live) = &*self.meetings.live.borrow()
                {
                    let of = |row: &TextRow| pairs.iter().find(|(text, _)| begins_alike(text, &row.text)).map(|pair| pair.1.clone());
                    change(&live.rows, |row| if row.hearing { of(row) } else { None });
                }
                // It says nothing about the finished lines
                return;
            }
            Outcome::Coming(language, pairs) => {
                if language == self.translation_language().1 {
                    self.show_pairs(pairs, false);
                }
                None
            }
            Outcome::Translated(path, language, pairs) => {
                self.lines_translated(&self.translation.translations.path_now(&path), &language, &pairs);
                if language == self.translation_language().1 {
                    self.put_into_text(&self.translation.translations.path_now(&path));
                    self.show_pairs(pairs, true);
                }
                None
            }
        };
        self.with_meetings(|window| self.render_translation(window));
    }

    fn show_pairs(&self, pairs: Vec<(String, String)>, is_final: bool) {
        let pairs = pairs.into_iter().collect();
        if let Some(live) = &*self.meetings.live.borrow() {
            put(&live.rows, &pairs, is_final);
        }
        put(&self.meetings.rows.borrow(), &pairs, is_final);
    }

    fn set_up_service(&self) {
        let service = self.service();
        self.with_meetings(|window| {
            window.set_service_address(service.address.into());
            window.set_service_model(service.model.into());
            window.set_service_key("".into());
            window.set_has_key(!service.key.is_empty());
            window.set_setup_worked(false);
            window.set_setup_message("".into());
            window.set_setting_up(true);
        });
    }

    /// The service is used once it has translated something.
    fn try_service(&self) {
        let now = self.service();
        let language = self.translation_language().1;
        self.with_meetings(|window| {
            let mut service = Service {
                address: window.get_service_address().trim().into(),
                key: window.get_service_key().trim().into(),
                model: window.get_service_model().trim().into(),
            };
            // A saved key only goes to whom it is for
            if service.key.is_empty() && service.host() == now.host() {
                service.key = now.key;
            }
            window.set_setup_worked(false);
            if let Err(why) = service.endpoint() {
                return window.set_setup_message(why.into());
            }
            window.set_is_trying(true);
            window.set_setup_message("".into());
            std::thread::spawn(move || {
                let result = match service.translate(&language, &[], &["Good morning, shall we start?".into()], &|_| {}) {
                    Ok(answer) if answer.iter().any(Option::is_some) => Ok(()),
                    Ok(_) => Err("The model answered nothing. Try another one.".into()),
                    Err(Problem::Wait(why, _) | Problem::Stop(why)) => Err(why),
                };
                tell(News::ServiceTried(service, result));
            });
        });
    }

    pub(super) fn service_tried(&self, service: Service, result: Result<(), String>) {
        let result = result.and_then(|()| {
            self.translation.key.save(&service.key).map_err(|e| {
                eprintln!("translation: {e}");
                "The key can't be saved. Check the free space on your disk.".into()
            })
        });
        self.with_meetings(|window| {
            window.set_is_trying(false);
            window.set_setup_message(result.clone().err().unwrap_or_default().into());
            if result.is_ok() {
                window.set_service_key("".into());
                window.set_setting_up(false);
            }
        });
        if result.is_ok() {
            self.change_settings(|s| (s.translate_address, s.translate_model) = (service.address, service.model));
            if self.settings.borrow().translate { self.start_translation() } else { self.switch_translation(true) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(text: &str, translation: &str) -> TextRow {
        TextRow { time: "10:00:00".into(), text: text.into(), translation: translation.into(), ..TextRow::default() }
    }

    #[test]
    fn a_translation_grows_until_it_is_complete() {
        assert!(["", COMING, "Guten …"].iter().all(|t| is_awaited(&row("Good day.", t))));
        assert!(!is_awaited(&row("Good day.", "Guten Tag.")));
    }

    #[test]
    fn a_job_counts_each_text_once() {
        let mut job = Job { meeting: PathBuf::new(), language: String::new(), left: HashSet::new(), total: 0, began: Instant::now() };
        let texts = |all: &[&str]| all.iter().map(|text| text.to_string()).collect::<Vec<_>>();
        job.add(&texts(&["Yes.", "No.", "Yes."]));
        job.add(&texts(&["No.", "Why?"]));
        assert_eq!((job.left.len(), job.total), (3, 3));
        job.done(&[("Yes.".into(), "Ja.".into()), ("Another".into(), "Andere".into())]);
        assert_eq!((job.left.len(), job.total), (2, 3));
    }

    #[test]
    fn the_final_translation_replaces_what_came_before() {
        let rows = VecModel::from_iter([row("One", COMING), row("Two", COMING), row("Three", "Drei")]);
        let shown = || rows.iter().map(|r| r.translation.to_string()).collect::<Vec<_>>();
        let pairs = |all: &[(&str, &str)]| all.iter().map(|(text, new)| (text.to_string(), new.to_string())).collect();
        // The service begins with the lines themselves
        put(&rows, &pairs(&[("One", "One"), ("Two", "Tw …"), ("Three", "Three")]), false);
        assert_eq!(shown(), ["One", "Tw …", "Drei"]);
        put(&rows, &pairs(&[("One", "Eins"), ("Two", "Zwei")]), true);
        assert_eq!(shown(), ["Eins", "Zwei", "Drei"]);
    }

    #[test]
    fn sends_old_text_only_when_asked() {
        let heading = || TextRow { heading: true, ..TextRow::default() };
        let hearing = TextRow { hearing: true, ..row("Not fin", "") };
        let note = TextRow { time: "".into(), ..row("My note", "") };
        let rows = VecModel::from_iter([heading(), row("Old", ""), heading(), row("One", "Eins"), row("Two", ""), note, hearing]);
        assert_eq!(untranslated(&rows, true), ["Two"]);
        assert_eq!(untranslated(&rows, true), [""; 0], "it is coming");
        assert_eq!(untranslated(&rows, false), ["Old"]);
        change(&rows, |row| if row.translation == COMING { Some("Zwei".into()) } else { None });
        assert_eq!(rows.iter().map(|r| r.translation.to_string()).collect::<Vec<_>>(), ["", "Zwei", "", "Eins", "Zwei", "", ""]);
    }
}
