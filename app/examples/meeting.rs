//! Writes a meeting from two recordings (16 kHz mono float .wav), and shows what is reported. In real time, or as fast as
//! it can with 0 seconds:
//! cargo run --release --example meeting -- <me.wav> <others.wav> <folder of the models> <folder for the text> <seconds> [language]

use say_it_down::audio::Source;
use say_it_down::meeting::{Meeting, Plan, Progress, write_recordings};
use say_it_down::models::{VOICE_DETECTOR, VOICE_PRINTS};
use say_it_down::people::People;
use say_it_down::voices::Language;
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [me, others, models, folder, seconds, language @ ..] = &arguments[..] else { panic!("see the top of this file") };
    let voice = Language::new(language.first().map_or("en", |l| l), "").voice().expect("a language with a model");
    let models = PathBuf::from(models);
    let plan = Plan {
        sources: [Source::Recording(me.into()), Source::Recording(others.into())],
        model: models.join(voice.file),
        voice,
        detector: models.join(VOICE_DETECTOR),
        voices: Some(models.join(VOICE_PRINTS)).filter(|path| path.exists()),
        folder: folder.into(),
        onto: None,
        draft: PathBuf::from(folder).join("draft.json"),
        people: People::open(PathBuf::from(folder).join("voices.json"), true),
    };
    let end = Duration::from_secs_f64(seconds.parse().expect("seconds"));
    let begin = Instant::now();
    if end.is_zero() {
        println!("{:?}", write_recordings(&plan, &|_| {}));
        return println!("{:.1} s", begin.elapsed().as_secs_f64());
    }
    let (send, receive) = channel();
    let mut meeting = Meeting::start(plan, move |progress| drop(send.send(progress)));
    loop {
        if begin.elapsed() > end {
            meeting.stop();
        }
        match receive.recv_timeout(Duration::from_millis(100)) {
            Ok(Progress::Level(_)) | Err(_) => {}
            Ok(progress) => {
                println!("{:6.2} {progress:?}", begin.elapsed().as_secs_f64());
                if let Progress::Ended(_) = progress {
                    return;
                }
            }
        }
    }
}
