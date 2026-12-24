//! Writes a recording into a text, as the button in the window does, and shows how long it took:
//! cargo run --release --example import -- <recording> <folder of the models> <folder for the text> [language]

use say_it_down::audio::Source;
use say_it_down::meeting::{Meeting, Plan, Progress};
use say_it_down::models::{VOICE_DETECTOR, VOICE_PRINTS};
use say_it_down::people::People;
use say_it_down::voices::Language;
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::time::Instant;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [recording, models, folder, language @ ..] = &arguments[..] else { panic!("see the top of this file") };
    let voice = Language::new(language.first().map_or("en", |l| l), "").voice().expect("a language with a model");
    let models = PathBuf::from(models);
    let plan = Plan {
        sources: [Source::Microphone, Source::Speakers], // not used
        model: models.join(voice.file),
        voice,
        detector: models.join(VOICE_DETECTOR),
        voices: Some(models.join(VOICE_PRINTS)).filter(|path| path.exists()),
        folder: folder.into(),
        onto: None,
        draft: PathBuf::from(folder).join("draft.json"),
        people: People::open(PathBuf::from(folder).join("voices.json"), true),
    };
    let begin = Instant::now();
    let (send, receive) = channel();
    let _meeting = Meeting::import(plan, recording.into(), move |progress| drop(send.send(progress)));
    for progress in receive {
        match progress {
            Progress::Wrote(line) => println!("{line}"),
            progress => println!("{:6.2} {progress:?}", begin.elapsed().as_secs_f64()),
        }
    }
}
