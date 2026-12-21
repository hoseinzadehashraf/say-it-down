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
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { push_to_talk: true, start_at_login: None }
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
        assert_eq!(folder.settings(), Settings { push_to_talk: true, start_at_login: None });
        assert_eq!(folder.place(), None);
        folder.save_settings(&Settings { push_to_talk: false, start_at_login: Some(true) });
        folder.save_place(Place { x: 1880, y: -5 });
        assert_eq!(folder.settings(), Settings { push_to_talk: false, start_at_login: Some(true) });
        assert_eq!(folder.place(), Some(Place { x: 1880, y: -5 }));
        std::fs::write(folder.0.join("settings.json"), "{").unwrap();
        assert_eq!(folder.settings(), Settings::default());
    }

    #[test]
    fn reads_a_place_written_earlier() {
        assert_eq!(serde_json::from_str::<Place>(r#"{"X":1880,"Y":814}"#).unwrap(), Place { x: 1880, y: 814 });
    }
}
