//! Remembers voices between meetings, so that people keep their names. Only numbers about a voice are kept, on this
//! computer: no sound can be made from them, but they can recognise the person. The user can forget one or all.

use crate::models::save;
use crate::voiceprint::{Print, normalise};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// The voice of someone in one meeting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Voice {
    /// The file of the meeting, without its folder.
    meeting: String,
    /// As in the text: "Speaker 1" until the user writes a name.
    name: String,
    /// The user wrote the name. Only then other meetings use it: a wrong guess would lead to more of them.
    is_sure: bool,
    /// A `Print`, in steps of 1/127 of its largest number.
    print: Vec<i8>,
}

#[derive(Default)]
struct State {
    /// None if nothing is to be remembered.
    file: Option<PathBuf>,
    voices: Vec<Voice>,
}

/// Can be shared: the window changes names while a meeting is written.
#[derive(Clone, Default)]
pub struct People(Arc<Mutex<State>>);

/// Someone who may speak in a meeting.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub name: String,
    /// From the meeting that goes on now.
    pub is_here: bool,
    pub print: Print,
}

/// Whether it is a name of ours, such as "Speaker 1".
pub fn number_of(name: &str) -> Option<usize> {
    name.strip_prefix("Speaker ")?.parse().ok()
}

fn key(meeting: &Path) -> String {
    meeting.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn pack(print: &[f32]) -> Vec<i8> {
    let most = print.iter().fold(f32::MIN_POSITIVE, |most, x| most.max(x.abs()));
    print.iter().map(|x| (x / most * 127.0).round() as i8).collect()
}

impl People {
    pub fn open(file: PathBuf, is_on: bool) -> People {
        let people = People::default();
        people.lock().voices = std::fs::read(&file).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
        people.remember(file, is_on);
        people
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    /// Off, all voices are forgotten, also those of a meeting that is being written.
    pub fn remember(&self, file: PathBuf, is_on: bool) {
        let mut state = self.lock();
        if is_on {
            state.file = Some(file);
            return;
        }
        *state = State::default();
        if let Err(e) = std::fs::remove_file(&file)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("{}: {e}", file.display());
            // At least there is nobody in it
            let _ = save(&file, b"[]");
        }
    }

    pub fn is_on(&self) -> bool {
        self.lock().file.is_some()
    }

    fn change(&self, change: impl FnOnce(&mut Vec<Voice>)) {
        let mut state = self.lock();
        let Some(file) = state.file.clone() else { return };
        let before = state.voices.clone();
        change(&mut state.voices);
        if state.voices != before {
            let saved = serde_json::to_vec(&state.voices).map_err(Into::into).and_then(|text| save(&file, &text));
            if let Err(e) = saved {
                eprintln!("{}: {e}", file.display());
            }
        }
    }

    /// The people whom the user named, and with `onto` also everyone in that meeting.
    pub fn known(&self, onto: Option<&Path>) -> Vec<Known> {
        let onto = onto.map(key);
        let mut known = vec![];
        for voice in &self.lock().voices {
            let mut print: Print = voice.print.iter().map(|x| *x as f32).collect();
            let is_here = Some(&voice.meeting) == onto.as_ref();
            if (voice.is_sure || is_here) && normalise(&mut print) {
                known.push(Known { name: voice.name.clone(), is_here, print });
            }
        }
        known
    }

    /// Keeps who spoke in a meeting. Can be called again, with better knowledge. `known`: who was known when it began.
    pub fn heard(&self, meeting: &Path, voices: &[(String, Print)], known: &[Known]) {
        let meeting = key(meeting);
        self.change(|all| {
            // Who was thought to be there, but was not
            let is_heard = |v: &Voice| voices.iter().any(|(name, _)| *name == v.name);
            let was_here = |v: &Voice| known.iter().any(|k| k.is_here && k.name == v.name);
            all.retain(|v| v.meeting != meeting || v.is_sure || is_heard(v) || was_here(v));
            for (name, print) in voices {
                // Who was forgotten in the meantime stays so
                if number_of(name).is_none() && known.iter().any(|k| k.name == *name) && !all.iter().any(|v| v.name == *name) {
                    continue;
                }
                match all.iter_mut().find(|v| v.meeting == meeting && v.name == *name) {
                    // What the user confirmed is better than what was only recognised
                    Some(voice) if voice.is_sure => {}
                    Some(voice) => voice.print = pack(print),
                    None => all.push(Voice { meeting: meeting.clone(), name: name.clone(), is_sure: false, print: pack(print) }),
                }
            }
        });
    }

    /// The user gave names to people in the text of a meeting: pairs of the old one and the new. Returns those
    /// whom the next meetings can recognise.
    pub fn named(&self, meeting: &Path, names: &[(String, String)]) -> Vec<String> {
        let meeting = key(meeting);
        let mut sure = vec![];
        self.change(|all| {
            for voice in all.iter_mut().filter(|v| v.meeting == meeting) {
                if let Some((_, new)) = names.iter().find(|(old, _)| *old == voice.name) {
                    voice.name = new.clone();
                    voice.is_sure = number_of(new).is_none() && new != "Others" && new != "Me";
                    if voice.is_sure && !sure.contains(new) {
                        sure.push(new.clone());
                    }
                }
            }
        });
        sure
    }

    pub fn meeting_renamed(&self, from: &Path, to: &Path) {
        let (from, to) = (key(from), key(to));
        self.change(|all| all.iter_mut().filter(|v| v.meeting == from).for_each(|v| v.meeting = to.clone()));
    }

    /// Everyone with a name, in the order of the alphabet.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.lock().voices.iter().filter(|v| number_of(&v.name).is_none()).map(|v| v.name.clone()).collect();
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup();
        names
    }

    pub fn forget(&self, name: &str) {
        self.change(|all| all.retain(|v| v.name != name));
    }

    /// Whoever has no name is forgotten with the text of the meeting.
    pub fn tidy(&self, folder: &Path) {
        // Not if the whole folder is away, such as on another disk
        if folder.is_dir() {
            self.change(|all| all.retain(|v| v.is_sure || folder.join(&v.meeting).exists()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn print(person: usize) -> Print {
        (0..8).map(|i| if i == person { 1.0 } else { 0.0 }).collect()
    }

    fn voices(people: &[(&str, usize)]) -> Vec<(String, Print)> {
        people.iter().map(|(name, person)| (name.to_string(), print(*person))).collect()
    }

    fn known(people: &People, onto: Option<&str>) -> Vec<(String, Print)> {
        people.known(onto.map(Path::new)).into_iter().map(|k| (k.name, k.print)).collect()
    }

    fn pair(old: &str, new: &str) -> (String, String) {
        (old.into(), new.into())
    }

    #[test]
    fn knows_whom_the_user_named_and_everyone_when_a_meeting_goes_on() {
        let temporary = tempfile::tempdir().unwrap();
        let file = temporary.path().join("data").join("voices.json");
        let people = People::open(file.clone(), true);
        people.heard(Path::new("in/A.txt"), &voices(&[("Speaker 1", 1), ("Speaker 2", 2)]), &[]);
        assert_eq!(known(&people, None), []);
        assert_eq!(people.named(Path::new("in/A.txt"), &[pair("Speaker 1", "Sara"), pair("Speaker 7", "Hazel")]), ["Sara"]);
        assert!(people.named(Path::new("in/B.txt"), &[pair("Speaker 2", "Tom")]).is_empty(), "another meeting");
        people.meeting_renamed(Path::new("in/A.txt"), Path::new("in/Budget.txt"));

        let people = People::open(file, true);
        assert_eq!(known(&people, None), voices(&[("Sara", 1)]));
        assert_eq!(known(&people, Some("in/Budget.txt")), voices(&[("Sara", 1), ("Speaker 2", 2)]));
        assert_eq!(people.names(), ["Sara"]);
    }

    #[test]
    fn learns_nothing_from_its_own_guesses() {
        let temporary = tempfile::tempdir().unwrap();
        let people = People::open(temporary.path().join("voices.json"), true);
        people.heard(Path::new("A.txt"), &voices(&[("Speaker 1", 1)]), &[]);
        people.named(Path::new("A.txt"), &[pair("Speaker 1", "Sara")]);
        // Someone else is taken for Sara
        let before = people.known(None);
        people.heard(Path::new("B.txt"), &voices(&[("Sara", 5), ("Speaker 1", 3)]), &before);
        assert_eq!(known(&people, None), voices(&[("Sara", 1)]));
        // Speaker 1 turns out to be nobody new
        people.heard(Path::new("B.txt"), &voices(&[("Sara", 5)]), &before);
        assert_eq!(known(&people, Some("B.txt")), voices(&[("Sara", 1), ("Sara", 5)]));
        // Sara was not there after all, but someone from before was
        people.heard(Path::new("C.txt"), &voices(&[("Sara", 6)]), &before);
        people.heard(Path::new("C.txt"), &voices(&[("Speaker 1", 6)]), &before);
        let before = people.known(Some(Path::new("C.txt")));
        people.heard(Path::new("C.txt"), &voices(&[("Speaker 2", 7)]), &before);
        assert_eq!(known(&people, Some("C.txt")), voices(&[("Sara", 1), ("Speaker 1", 6), ("Speaker 2", 7)]));
        // The user puts it right
        people.named(Path::new("B.txt"), &[pair("Sara", "Tom")]);
        assert_eq!(known(&people, None), voices(&[("Sara", 1), ("Tom", 5)]));
    }

    #[test]
    fn forgets() {
        let temporary = tempfile::tempdir().unwrap();
        let (folder, file) = (temporary.path().join("meetings"), temporary.path().join("voices.json"));
        let people = People::open(file.clone(), true);
        people.heard(Path::new("A.txt"), &voices(&[("Speaker 1", 1), ("Speaker 2", 2), ("Speaker 3", 3)]), &[]);
        people.named(Path::new("A.txt"), &[pair("Speaker 1", "Sara"), pair("Speaker 2", "Tom")]);
        people.tidy(&folder);
        assert_eq!(known(&people, Some("A.txt")).len(), 3, "the folder is away, which is not the same as empty");
        std::fs::create_dir(&folder).unwrap();
        people.tidy(&folder);
        assert_eq!(known(&people, Some("A.txt")), voices(&[("Sara", 1), ("Tom", 2)]), "without its text, nobody can name Speaker 3");

        // During a meeting in which both speak
        let before = people.known(None);
        people.forget("Tom");
        people.heard(Path::new("B.txt"), &voices(&[("Sara", 1), ("Tom", 2)]), &before);
        assert_eq!(people.names(), ["Sara"]);
        people.remember(file.clone(), false);
        people.heard(Path::new("B.txt"), &voices(&[("Sara", 1), ("Speaker 1", 2)]), &before);
        assert!(!file.exists() && !people.is_on() && known(&people, Some("B.txt")).is_empty());
        assert_eq!(known(&People::open(file, true), None), []);
    }
}
