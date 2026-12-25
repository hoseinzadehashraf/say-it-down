//! The text files of meetings: finds and reads them, changes names in them, exports them, and saves what a crash left
//! unwritten. The name of a meeting is that of its file, so nothing else has to be kept.

use crate::models::save;
use crate::platform::LocalTime;
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// A line in the text of a meeting.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    /// Such as "10:02:14". Empty in a heading, or in what the user wrote.
    pub time: String,
    /// Who said it; empty like the time.
    pub name: String,
    pub text: String,
}

impl Line {
    pub fn is_heading(&self) -> bool {
        self.time.is_empty() && date_of(&self.text).is_some()
    }
}

impl std::fmt::Display for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        if self.time.is_empty() { f.write_str(&self.text) } else { write!(f, "[{}] {}: {}", self.time, self.name, self.text) }
    }
}

/// Someone in the text of a meeting.
#[derive(Clone, Debug, PartialEq)]
pub struct Speaker {
    /// As in the text, such as "Speaker 1".
    pub name: String,
    /// Something they said, to recognise them by.
    pub said: String,
}

/// A meeting in the folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub path: PathBuf,
    pub name: String,
    /// When it began, such as "2026-03-09 10:02".
    pub began: String,
    /// When it was last continued, or when it began.
    pub latest: String,
    pub people: Vec<String>,
}

const BEGAN: &str = "Meeting on ";
const IMPORTED: &str = "Recording imported on ";
const CONTINUED: &str = "Continued on ";
/// Before the translation of the line above.
const TRANSLATION: &str = "    → ";

/// Above the lines of a meeting, or of what was added to it later.
pub fn heading(clock: &LocalTime, language: &str, is_new: bool) -> String {
    let LocalTime { year, month, day, hour, minute, .. } = clock;
    let what = if is_new { BEGAN } else { CONTINUED };
    format!("{what}{year}-{month:02}-{day:02} at {hour:02}:{minute:02}, in {language}")
}

/// Above the lines of a recording, whose times count from its beginning.
pub fn heading_of_import(clock: &LocalTime, language: &str, file: &str) -> String {
    heading(clock, language, true).replacen(BEGAN, IMPORTED, 1) + ", from " + file
}

/// Of a heading: "2026-03-09 10:02".
fn date_of(line: &str) -> Option<String> {
    let rest = [BEGAN, CONTINUED, IMPORTED].iter().find_map(|what| line.strip_prefix(what))?;
    let (date, time) = (rest.get(..10)?, rest.get(10..)?.strip_prefix(" at ")?.get(..5)?);
    let is_date = date.chars().all(|c| c.is_ascii_digit() || c == '-') && time.chars().all(|c| c.is_ascii_digit() || c == ':');
    is_date.then(|| format!("{date} {time}"))
}

/// "[10:02:14] Speaker 1: Hello" in its parts.
fn split(line: &str) -> Option<(&str, &str, &str)> {
    let (time, rest) = line.strip_prefix('[')?.split_once("] ")?;
    let (name, text) = rest.split_once(": ")?;
    (time.len() == 8 && time.chars().all(|c| c.is_ascii_digit() || c == ':')).then_some((time, name, text))
}

pub fn parse(text: &str) -> Vec<Line> {
    let line = |line: &str| match split(line) {
        Some((time, name, text)) => Line { time: time.into(), name: name.into(), text: text.into() },
        None => Line { text: line.into(), ..Line::default() },
    };
    let is_text = |line: &&str| !line.is_empty() && !line.starts_with(TRANSLATION);
    text.trim_start_matches('\u{feff}').lines().map(str::trim_end).filter(is_text).map(line).collect()
}

pub fn read(path: &Path) -> io::Result<Vec<Line>> {
    std::fs::read_to_string(path).map(|text| parse(&text))
}

/// The people in a text, in the order in which they first speak.
pub fn speakers(lines: &[Line]) -> Vec<Speaker> {
    let mut speakers: Vec<Speaker> = vec![];
    for line in lines.iter().filter(|l| !l.name.is_empty()) {
        match speakers.iter_mut().find(|s| s.name == line.name) {
            // Long enough to recognise them by
            Some(speaker) if speaker.said.chars().count() < 40 && line.text.chars().count() > speaker.said.chars().count() => speaker.said = line.text.clone(),
            Some(_) => {}
            None => speakers.push(Speaker { name: line.name.clone(), said: line.text.clone() }),
        }
    }
    speakers
}

pub fn name_of(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

/// The meetings in a folder, the latest first. Other files are left out.
pub fn list(folder: &Path) -> Vec<Saved> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
    let meeting = |path: PathBuf| {
        let lines = read(&path).ok()?;
        let began = date_of(&lines.first()?.text)?;
        let latest = lines.iter().filter(|l| l.time.is_empty()).filter_map(|l| date_of(&l.text)).max().unwrap_or(began.clone());
        let people = speakers(&lines).into_iter().map(|s| s.name).collect();
        Some(Saved { name: name_of(&path), path, began, latest, people })
    };
    let mut all: Vec<Saved> = files.filter(|path| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt"))).filter_map(meeting).collect();
    all.sort_by(|a, b| (&b.latest, &b.name).cmp(&(&a.latest, &a.name)));
    all
}

/// Gives people their names in the text of a meeting: pairs of the old one and the new. Two can get the same.
pub fn name_speakers(path: &Path, names: &[(String, String)]) -> io::Result<()> {
    let text = std::fs::read_to_string(path)?;
    let new = |line: &str| {
        let (time, name, said) = split(line)?;
        let (_, name) = names.iter().find(|(old, _)| old == name)?;
        Some(format!("[{time}] {name}: {said}"))
    };
    let lines: Vec<String> = text.split('\n').map(|line| new(line).unwrap_or_else(|| line.to_string())).collect();
    save(path, lines.join("\n").as_bytes())
}

/// Puts translations into the text of a meeting, each below its line, or takes them all out with None. What has none now
/// keeps the one it had.
pub fn put_translations(path: &Path, translation: Option<&dyn Fn(&str) -> Option<String>>) -> io::Result<()> {
    let text = std::fs::read_to_string(path)?;
    let mut lines: Vec<String> = vec![];
    let mut has_new = false;
    for line in text.split('\n') {
        if line.starts_with(TRANSLATION) && (has_new || translation.is_none()) {
            continue;
        }
        lines.push(line.into());
        let (bare, end) = line.strip_suffix('\r').map_or((line, ""), |bare| (bare, "\r"));
        // As `parse` reads it
        let new = split(bare.trim_end()).and_then(|(_, _, said)| translation?(said));
        has_new = new.is_some();
        lines.extend(new.map(|new| format!("{TRANSLATION}{new}{end}")));
    }
    let new = lines.join("\n");
    if new == text { Ok(()) } else { save(path, new.as_bytes()) }
}

/// Gives a meeting another name. Returns its new path, or what to tell the user.
pub fn rename(path: &Path, name: &str) -> Result<PathBuf, String> {
    let name = file_name(name).ok_or("Write a name first")?;
    let new = path.with_file_name(format!("{name}.txt"));
    // The same file, if only capitals differ and the system doesn't care
    let is_same = || matches!((new.canonicalize(), path.canonicalize()), (Ok(a), Ok(b)) if a == b);
    if new.exists() && !is_same() {
        return Err("Another meeting has this name".into());
    }
    std::fs::rename(path, &new).map_err(|e| {
        eprintln!("{}: {e}", path.display());
        "Couldn't change the name. Is the file open in another app, or gone?".to_string()
    })?;
    Ok(new)
}

/// What every system accepts as the name of a file.
pub fn file_name(name: &str) -> Option<String> {
    let allowed = |c: char| match c {
        ':' => '.',
        '/' | '\\' | '|' => '-',
        '*' | '?' | '"' | '<' | '>' => ' ',
        c if c.is_control() => ' ',
        c => c,
    };
    let name: String = name.chars().map(allowed).collect();
    let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(100).collect();
    let name = name.trim_start_matches('.').trim_end_matches(['.', ' ']).trim();
    // Windows keeps these for devices, also with something after a dot
    let first = name.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let is_device = ["CON", "PRN", "AUX", "NUL"].contains(&first.as_str())
        || first.len() == 4 && (first.starts_with("COM") || first.starts_with("LPT")) && first.ends_with(|c: char| c.is_ascii_digit());
    if name.is_empty() { None } else { Some(if is_device { format!("Meeting {name}") } else { name.into() }) }
}

#[derive(Clone, Copy)]
pub struct Translated<'a> {
    pub language: &'a str,
    /// How a line is in it, if that is known.
    pub of: &'a dyn Fn(&str) -> Option<String>,
    /// Otherwise only the translation is wanted.
    pub with_text: bool,
}

#[derive(Debug, PartialEq)]
pub enum Exported {
    /// The file, and how many lines have no translation in it, if one was wanted.
    To(PathBuf, usize),
    /// Only the translation was wanted, and there is none.
    Nothing,
}

/// Writes the meeting as Markdown, next to its text. A file that the user may have changed is not replaced.
pub fn export(path: &Path, translated: Option<Translated>) -> io::Result<Exported> {
    let lines = read(path)?;
    let mut name = name_of(path);
    let text = markdown(&name, &lines, translated);
    let said = lines.iter().filter(|line| !line.time.is_empty());
    let (said, missing) = translated.map_or((0, 0), |t| (said.clone().count(), said.filter(|line| (t.of)(&line.text).is_none()).count()));
    if let Some(translated) = translated.filter(|t| !t.with_text) {
        if missing == said {
            return Ok(Exported::Nothing);
        }
        name += &file_name(translated.language).map_or(String::new(), |language| format!(" ({language})"));
    }
    let mut number = 1;
    loop {
        let again = if number == 1 { String::new() } else { format!(" ({number})") };
        let to = path.with_file_name(format!("{name}{again}.md"));
        match std::fs::read(&to) {
            Ok(old) if old == text.as_bytes() => return Ok(Exported::To(to, missing)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return save(&to, text.as_bytes()).map(|()| Exported::To(to, missing)),
            Err(e) if number >= 100 => return Err(e),
            _ => number += 1,
        }
    }
}

fn markdown(name: &str, lines: &[Line], translated: Option<Translated>) -> String {
    let plain = |text: &str| {
        let mut out = String::new();
        for c in text.chars() {
            if "\\`*_[]<>#|~".contains(c) {
                out.push('\\');
            }
            out.push(c);
        }
        out
    };
    let mut out = format!("# {}\n", plain(name));
    for (i, line) in lines.iter().enumerate() {
        out += &match line {
            line if !line.time.is_empty() => {
                let translation = translated.and_then(|t| (t.of)(&line.text)).map(|t| plain(&t));
                let text = plain(&line.text);
                let said = match (translated, translation) {
                    (Some(Translated { with_text: false, .. }), Some(translation)) => translation,
                    (Some(Translated { with_text: false, .. }), None) => format!("{text} *(not translated)*"),
                    (_, Some(translation)) => format!("{text}\n\n> {translation}"),
                    (_, None) => text,
                };
                format!("\n**{}** ({}): {said}\n", plain(&line.name), line.time)
            }
            line if i == 0 && line.is_heading() => {
                let people: Vec<String> = speakers(lines).iter().map(|s| plain(&s.name)).collect();
                let has_any = |t: &Translated| lines.iter().any(|l| !l.time.is_empty() && (t.of)(&l.text).is_some());
                let into = translated.filter(has_any).map_or(String::new(), |t| format!("  \nTranslated by a machine into {}", t.language));
                format!("\n{}  \nPeople: {}{into}\n", line.text, people.join(", "))
            }
            line if line.is_heading() => format!("\n## {}\n", line.text),
            // The user's own
            line => format!("\n{}\n", line.text),
        };
    }
    out
}

/// What belongs into the text of the meeting that is being written, and is not there yet: the words that may still
/// change, above all. It is kept in a file of its own.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub path: PathBuf,
    /// How long the text was. If it is longer now, this was written after all.
    pub length: u64,
    pub text: String,
}

impl Draft {
    pub fn save(&self, file: &Path) -> io::Result<()> {
        save(file, &serde_json::to_vec(self)?)
    }
}

/// Whether this meeting still waits for its draft, after a crash or with a full disk. Its text must stay as long as it is
/// until then: that tells whether the draft is in it.
pub fn has_draft(file: &Path, path: &Path) -> bool {
    std::fs::read(file).ok().and_then(|text| serde_json::from_slice::<Draft>(&text).ok()).is_some_and(|draft| draft.path == path)
}

/// After a crash in a meeting: puts the draft into its text. Returns that, if there is any.
pub fn recover(file: &Path) -> Option<PathBuf> {
    let draft: Draft = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    match draft.put() {
        Ok(has_text) => {
            let _ = std::fs::remove_file(file);
            has_text.then_some(draft.path)
        }
        Err(e) => {
            // The next start tries again
            eprintln!("{}: {e}", draft.path.display());
            None
        }
    }
}

impl Draft {
    /// Whether there is any text.
    fn put(&self) -> io::Result<bool> {
        let length = match std::fs::metadata(&self.path) {
            Ok(data) => data.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e),
        };
        if length <= self.length && self.text.lines().any(|line| split(line).is_some()) {
            if let Some(folder) = self.path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            let mut file = OpenOptions::new().append(true).create(true).open(&self.path)?;
            let written = file.write_all(self.text.as_bytes()).and_then(|()| file.sync_all());
            if written.is_err() {
                let _ = file.set_len(length); // or the next try would write a part of it twice
            }
            return written.map(|()| true);
        }
        if length == 0 {
            let _ = std::fs::remove_file(&self.path); // the meeting had only begun
        }
        Ok(length > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "Meeting on 2026-03-09 at 23:59, in English\n\n[23:59:54] Me: Shall we start?\n[00:00:02] Speaker 1: Yes: now.\nmy note\n\nContinued on 2026-03-10 at 09:00, in Persian\n\n[09:00:01] Speaker 2: سلام\n";

    fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        files.iter().for_each(|(name, text)| std::fs::write(folder.path().join(name), text).unwrap());
        folder
    }

    #[test]
    fn reads_what_was_written() {
        let lines = parse(TEXT);
        let kinds: Vec<(bool, &str, &str)> = lines.iter().map(|l| (l.is_heading(), l.name.as_str(), l.text.as_str())).collect();
        assert_eq!(kinds[1..4], [(false, "Me", "Shall we start?"), (false, "Speaker 1", "Yes: now."), (false, "", "my note")]);
        assert!(kinds[0].0 && kinds[4].0);
        assert_eq!((lines[1].time.as_str(), lines[1].to_string()), ("23:59:54", "[23:59:54] Me: Shall we start?".into()));
        // As Notepad saves it
        assert_eq!(parse(&format!("\u{feff}{}", TEXT.replace('\n', "\r\n"))), lines);
        let clock = LocalTime { year: 2026, month: 3, day: 9, hour: 23, minute: 59, second: 50 };
        assert_eq!(heading(&clock, "English", true), lines[0].text);
    }

    #[test]
    fn lists_the_meetings_and_nothing_else() {
        let first = "Meeting on 2026-03-09 at 10:00, in English\n\n[10:00:01] Me: Hi\n";
        let later = "Meeting on 2026-03-09 at 11:00, in English\n\n[11:00:01] Sara: Hi\n[11:00:02] Me: Hi\n[11:00:03] Sara: Bye\n";
        let folder = folder(&[("a.txt", TEXT), ("b.txt", first), ("Weekly.TXT", later), ("shopping.txt", "Milk"), ("empty.txt", ""), ("a.md", first)]);
        let all = list(folder.path());
        let seen: Vec<(&str, &str, String)> = all.iter().map(|m| (m.name.as_str(), m.began.as_str(), m.people.join(","))).collect();
        // The one that was continued last comes first
        assert_eq!(
            seen,
            [
                ("a", "2026-03-09 23:59", "Me,Speaker 1,Speaker 2".into()),
                ("Weekly", "2026-03-09 11:00", "Sara,Me".into()),
                ("b", "2026-03-09 10:00", "Me".into())
            ]
        );
        assert_eq!(all[0].latest, "2026-03-10 09:00");
        assert!(list(&folder.path().join("nothing")).is_empty());
    }

    #[test]
    fn a_meeting_gets_a_name() {
        let folder = folder(&[("a.txt", TEXT), ("b.txt", "other")]);
        let path = |name: &str| folder.path().join(name);
        let new = rename(&path("a.txt"), " Sales: Q1/Q2? ").unwrap();
        assert_eq!(new, path("Sales. Q1-Q2.txt"));
        assert_eq!(std::fs::read_to_string(&new).unwrap(), TEXT);
        assert!(rename(&new, "b").is_err() && rename(&new, " ?. ").is_err());
        assert_eq!(std::fs::read_to_string(path("b.txt")).unwrap(), "other");
        let new = rename(&new, "sales. q1-q2").unwrap();
        assert_eq!(rename(&new, "sales. q1-q2").unwrap(), new, "the same again");
        assert!(rename(&path("gone.txt"), "c").is_err());
        for (name, file) in
            [("con", "Meeting con"), ("Com1.x", "Meeting Com1.x"), ("Conference", "Conference"), ("جلسه", "جلسه"), ("../up", "-up"), ("v1.2", "v1.2")]
        {
            assert_eq!(file_name(name).as_deref(), Some(file));
        }
        assert_eq!(file_name(&"é".repeat(300)).unwrap().chars().count(), 100);
    }

    #[test]
    fn people_get_their_names() {
        let text = "Title\n\n[10:00:00] Speaker 1: I am Speaker 2: no\n[10:00:02] Speaker 10: Hi\n[10:00:03] Speaker 2: Yes\nmy note\n";
        let folder = folder(&[("a.txt", text)]);
        let path = folder.path().join("a.txt");
        let names = [("Speaker 1", "Sara"), ("Speaker 2", "Speaker 1")].map(|(a, b)| (a.to_string(), b.to_string()));
        name_speakers(&path, &names).unwrap();
        let expected = "Title\n\n[10:00:00] Sara: I am Speaker 2: no\n[10:00:02] Speaker 10: Hi\n[10:00:03] Speaker 1: Yes\nmy note\n";
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
    }

    #[test]
    fn exports_markdown_and_replaces_nothing() {
        let folder = folder(&[("Q1_plan.txt", &TEXT.replace("Yes: now.", "Use *this* <b> #1"))]);
        let path = folder.path().join("Q1_plan.txt");
        let first = folder.path().join("Q1_plan.md");
        assert_eq!(export(&path, None).unwrap(), Exported::To(first.clone(), 0));
        let expected = "# Q1\\_plan\n\nMeeting on 2026-03-09 at 23:59, in English  \nPeople: Me, Speaker 1, Speaker 2\n\n**Me** (23:59:54): Shall we start?\n\n**Speaker 1** (00:00:02): Use \\*this\\* \\<b\\> \\#1\n\nmy note\n\n## Continued on 2026-03-10 at 09:00, in Persian\n\n**Speaker 2** (09:00:01): سلام\n";
        assert_eq!(std::fs::read_to_string(&first).unwrap(), expected);
        assert_eq!(export(&path, None).unwrap(), Exported::To(first.clone(), 0), "it is there already");
        std::fs::write(&first, "changed by the user").unwrap();
        assert_eq!(export(&path, None).unwrap(), Exported::To(folder.path().join("Q1_plan (2).md"), 0));
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "changed by the user");
        assert!(export(&folder.path().join("gone.txt"), None).is_err());
    }

    #[test]
    fn exports_the_translation_too() {
        let of = |text: &str| (text == "Shall we start?").then(|| "Fangen *wir* an?".to_string());
        let text = markdown("a", &parse(TEXT), Some(Translated { language: "German", of: &of, with_text: true }));
        assert!(text.contains("People: Me, Speaker 1, Speaker 2  \nTranslated by a machine into German\n"), "{text}");
        assert!(text.contains("**Me** (23:59:54): Shall we start?\n\n> Fangen \\*wir\\* an?\n\n**Speaker 1**"), "{text}");
        assert_eq!(text.matches("\n> ").count(), 1);
        let nothing = |_: &str| None;
        let german = Translated { language: "German", of: &nothing, with_text: true };
        assert_eq!(markdown("a", &parse(TEXT), Some(german)), markdown("a", &parse(TEXT), None));
    }

    #[test]
    fn exports_only_the_translation() {
        let folder = folder(&[("a.txt", TEXT)]);
        let path = folder.path().join("a.txt");
        let of = |text: &str| (text == "Shall we start?").then(|| "Fangen *wir* an?".to_string());
        let german = Translated { language: "German", of: &of, with_text: false };
        let to = folder.path().join("a (German).md");
        assert_eq!(export(&path, Some(german)).unwrap(), Exported::To(to.clone(), 2));
        let text = std::fs::read_to_string(to).unwrap();
        assert!(text.contains("\nTranslated by a machine into German\n\n**Me** (23:59:54): Fangen \\*wir\\* an?\n\n**Speaker 1**"), "{text}");
        assert!(text.contains("سلام *(not translated)*\n") && !text.contains("Shall we start?") && !text.contains("\n> "), "{text}");
        let nothing = |_: &str| None;
        assert_eq!(export(&path, Some(Translated { of: &nothing, ..german })).unwrap(), Exported::Nothing);
        assert_eq!(export(&path, Some(Translated { with_text: true, ..german })).unwrap(), Exported::To(folder.path().join("a.md"), 2));
    }

    #[test]
    fn translations_go_into_the_text_and_out_again() {
        let edited = TEXT.replace("start?", "start?  ");
        assert_ne!(edited, TEXT);
        for text in [TEXT.to_string(), edited, format!("\u{feff}{}", TEXT.replace('\n', "\r\n")), TEXT.trim_end().to_string()] {
            let folder = folder(&[("a.txt", &text)]);
            let path = folder.path().join("a.txt");
            let now = || std::fs::read_to_string(&path).unwrap();
            let german = |text: &str| match text {
                "Shall we start?" => Some("Fangen wir an?".to_string()),
                "سلام" => Some("Hallo".to_string()),
                _ => None,
            };
            put_translations(&path, Some(&german)).unwrap();
            let with = now();
            assert!(
                with.replace('\r', "").replace("?  ", "?").contains("[23:59:54] Me: Shall we start?\n    → Fangen wir an?\n[00:00:02] Speaker 1: Yes: now.\n")
            );
            assert_eq!((with.matches("→").count(), read(&path).unwrap()), (2, parse(TEXT)), "the lines are the same");
            put_translations(&path, Some(&german)).unwrap();
            assert_eq!(now(), with, "only once");

            // Another language, of which only one line is there yet
            let french = |text: &str| (text == "Shall we start?").then(|| "On commence ?".to_string());
            put_translations(&path, Some(&french)).unwrap();
            assert_eq!(now(), with.replace("Fangen wir an?", "On commence ?"));

            name_speakers(&path, &[("Me".into(), "Sara".into())]).unwrap();
            put_translations(&path, None).unwrap();
            assert_eq!(now(), text.replace("Me:", "Sara:"), "as it was");
        }
    }

    #[test]
    fn a_crash_loses_no_words() {
        let folder = folder(&[("a.txt", TEXT)]);
        let (path, file) = (folder.path().join("a.txt"), folder.path().join("data").join("draft.json"));
        let draft = |path: &Path, length: usize, text: &str| Draft { path: path.into(), length: length as u64, text: text.into() }.save(&file).unwrap();
        let read = |path: &Path| std::fs::read_to_string(path).ok();
        assert_eq!(recover(&file), None, "there was no crash");

        draft(&path, TEXT.len(), "[09:00:05] Me: And then\n");
        assert!(has_draft(&file, &path) && !has_draft(&file, &folder.path().join("b.txt")));
        assert_eq!(recover(&file), Some(path.clone()));
        let whole = format!("{TEXT}[09:00:05] Me: And then\n");
        assert_eq!(read(&path).unwrap(), whole);
        assert_eq!((file.exists(), recover(&file)), (false, None), "only once");
        assert!(!has_draft(&file, &path));

        // The words went into the text after the draft was kept
        draft(&path, TEXT.len(), "[09:00:05] Me: And\n");
        assert_eq!((recover(&file), read(&path).unwrap()), (Some(path.clone()), whole));

        // Nobody had spoken yet
        let new = folder.path().join("new.txt");
        std::fs::write(&new, "").unwrap();
        draft(&new, 0, "Meeting on 2026-03-09 at 10:02, in English\n\n");
        assert_eq!((recover(&file), new.exists(), file.exists()), (None, false, false));

        // Its text is gone
        draft(&new, 0, "Meeting on 2026-03-09 at 10:02, in English\n\n[10:02:14] Me: Hi\n");
        assert_eq!(recover(&file), Some(new.clone()));
        assert!(read(&new).unwrap().ends_with("Me: Hi\n"));

        // It can't be written now
        let nowhere = path.join("inside a file.txt");
        draft(&nowhere, 0, "[10:02:14] Me: Hi\n");
        assert_eq!((recover(&file), file.exists()), (None, true), "kept for the next time");
    }
}
