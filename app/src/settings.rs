//! What the user chose, and where the button is, kept between runs.

use crate::models::save;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// On: we record while the shortcut or the button is held. Off: a press or click starts, and the next one stops.
    pub push_to_talk: bool,
    /// None before the first start.
    pub start_at_login: Option<bool>,
    /// Whether to look for newer versions of the app, and install them where that needs no question.
    pub keep_updated: bool,
    /// The version that ran last.
    pub last_version: Option<String>,
    /// The language of meetings, such as "fa"; None for that of the keyboard.
    pub meeting_language: Option<String>,
    /// Whether voices are kept after a meeting, to recognise people in the next one.
    pub remember_voices: bool,
    /// Whether meetings are translated while they are written.
    pub translate: bool,
    /// Into this language, such as "fa"; None for that of the keyboard.
    pub translate_to: Option<String>,
    /// Whether sentences are translated already while they are said, which takes more requests.
    pub translate_early: bool,
    /// The service for it. Its key is in a file of its own.
    pub translate_address: String,
    pub translate_model: String,
    /// Whether the translation also goes into the text file of a meeting.
    pub translation_in_text: bool,
    /// The buttons that type in another language than it is spoken in. They use the same service.
    pub pairs: Vec<LanguagePair>,
    /// The user removed the key: nothing is translated until a service is set up again.
    pub without_service: bool,
    /// Version 0.2.7 had one button, which translated if this was on. It becomes a pair.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub translate_dictation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dictate_to: Option<String>,
}

/// The codes of two languages, such as "fa" and "en".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LanguagePair {
    pub from: String,
    pub to: String,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            push_to_talk: true,
            start_at_login: None,
            keep_updated: true,
            last_version: None,
            meeting_language: None,
            remember_voices: true,
            translate: false,
            translate_to: None,
            translate_early: true,
            translate_address: String::new(),
            translate_model: String::new(),
            translation_in_text: false,
            pairs: vec![],
            without_service: false,
            translate_dictation: false,
            dictate_to: None,
        }
    }
}

/// Where the centre of the button is on the desktop, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Place {
    pub x: i32,
    pub y: i32,
}

pub struct Folder(pub PathBuf);

impl Folder {
    fn read<T: for<'a> Deserialize<'a>>(&self, name: &str) -> Option<T> {
        serde_json::from_slice(&std::fs::read(self.0.join(name)).ok()?).ok()
    }

    /// If it fails, only a choice or the place is lost.
    fn write(&self, name: &str, value: &impl Serialize) {
        if let Ok(text) = serde_json::to_vec(value)
            && let Err(e) = save(Path::new(&self.0.join(name)), &text)
        {
            eprintln!("{name}: {e}");
        }
    }

    pub fn settings(&self) -> Settings {
        self.read("settings.json").unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &Settings) {
        self.write("settings.json", settings);
    }

    pub fn place(&self) -> Option<Place> {
        self.read("place.json")
    }

    pub fn save_place(&self, place: Place) {
        self.write("place.json", &place);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_settings_and_place() {
        let temporary = tempfile::tempdir().unwrap();
        let folder = Folder(temporary.path().join("Say It Down"));
        assert_eq!(folder.settings(), Settings::default());
        assert_eq!(folder.place(), None);
        let changed = Settings {
            push_to_talk: false,
            start_at_login: Some(true),
            meeting_language: Some("fa".into()),
            remember_voices: false,
            translate_to: Some("de".into()),
            pairs: vec![LanguagePair { from: "fa".into(), to: "en".into() }],
            ..Settings::default()
        };
        folder.save_settings(&changed);
        folder.save_place(Place { x: 1880, y: -5 });
        assert_eq!(folder.settings(), changed);
        assert_eq!(folder.place(), Some(Place { x: 1880, y: -5 }));
        std::fs::write(folder.0.join("settings.json"), "{").unwrap();
        assert_eq!(folder.settings(), Settings::default());
    }

    #[test]
    fn reads_settings_written_earlier() {
        let settings: Settings = serde_json::from_str(r#"{"push_to_talk":false,"start_at_login":true}"#).unwrap();
        assert_eq!(settings, Settings { push_to_talk: false, start_at_login: Some(true), ..Settings::default() });
    }

    #[test]
    fn reads_a_place_written_earlier() {
        assert_eq!(serde_json::from_str::<Place>(r#"{"X":1880,"Y":814}"#).unwrap(), Place { x: 1880, y: 814 });
    }
}
