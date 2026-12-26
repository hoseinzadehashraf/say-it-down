//! Turns audio into text on its own thread.

use std::cell::Cell;
use std::collections::HashSet;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;
use tinyasr::{Event, Files, Models, Options, Session, Word};

use crate::models::VOICE_DETECTOR;
use crate::voices::Voice;

pub const SAMPLE_RATE: u32 = tinyasr::SAMPLE_RATE;

/// About 50 MB each: switching between two keyboard languages is instant.
const MODELS_KEPT: usize = 2;

/// What one chunk of audio changed: words that are now final, and the words still open.
#[derive(Debug, Default, PartialEq)]
pub struct Update {
    /// Text to type, or empty. It never changes afterwards.
    pub finished: String,
    /// The words that may still change; None when this chunk said nothing about them.
    pub open: Option<String>,
}

/// What dictation reports, from its own thread.
#[derive(Debug)]
pub enum Heard {
    /// A finished sentence, to be typed, and the language to type it in if that is another one.
    Said(Voice, Option<Voice>, String),
    /// The words still open, replacing the previous ones.
    Hearing(String),
    /// All text has been delivered after a stop.
    Stopped,
    /// The voice's model could not be used.
    Failed(Voice, String),
}

enum Work {
    Prepare(Voice),
    Start(Voice, Option<Voice>),
    SwitchTo(Voice),
    Push(Vec<f32>),
    Stop,
    Refresh(Vec<String>),
}

/// Calls queue up and return at once; audio that arrives while a model is still loading waits its turn, so the first
/// words are not lost.
#[derive(Clone)]
pub struct Dictation {
    work: Sender<Work>,
}

impl Dictation {
    /// `path_of` gives the place of a model file.
    pub fn new(path_of: impl Fn(&str) -> PathBuf + Send + 'static, report: impl Fn(Heard) + Send + 'static) -> Dictation {
        let (work, queue) = channel();
        let start = move || {
            let mut worker =
                Worker { queue, waiting: VecDeque::new(), path_of: Box::new(path_of), report: Box::new(report), models: vec![], outdated: HashSet::new() };
            worker.run();
        };
        std::thread::Builder::new().name("dictation".into()).spawn(start).expect("a thread for dictation");
        Dictation { work }
    }

    fn send(&self, work: Work) {
        let _ = self.work.send(work); // fails only while quitting
    }

    /// Loads a voice ahead of time, so that listening starts at once.
    pub fn prepare(&self, voice: Voice) {
        self.send(Work::Prepare(voice));
    }

    /// `to`: comes back with each sentence.
    pub fn start(&self, voice: Voice, to: Option<Voice>) {
        self.send(Work::Start(voice, to));
    }

    /// Finishes the sentence so far and goes on in another language.
    pub fn switch_to(&self, voice: Voice) {
        self.send(Work::SwitchTo(voice));
    }

    pub fn push(&self, samples: Vec<f32>) {
        self.send(Work::Push(samples));
    }

    pub fn stop(&self) {
        self.send(Work::Stop);
    }

    /// Model files were replaced: loads them anew, once they are no longer in use.
    pub fn refresh(&self, files: Vec<String>) {
        self.send(Work::Refresh(files));
    }
}

struct Worker {
    queue: Receiver<Work>,
    /// Work that came while listening and must wait until after.
    waiting: VecDeque<Work>,
    path_of: Box<dyn Fn(&str) -> PathBuf>,
    report: Box<dyn Fn(Heard)>,
    /// Most recently used last.
    models: Vec<(String, Rc<Models>)>,
    outdated: HashSet<String>,
}

impl Worker {
    fn run(&mut self) {
        loop {
            let Some(work) = self.waiting.pop_front().or_else(|| self.queue.recv().ok()) else { return };
            match work {
                Work::Prepare(voice) => drop(self.load(&voice)),
                Work::Start(..) | Work::SwitchTo(_) => {
                    let mut next = match work {
                        Work::Start(voice, to) => Some((voice, to)),
                        Work::SwitchTo(voice) => Some((voice, None)),
                        _ => None,
                    };
                    while let Some((voice, to)) = next {
                        next = self.listen(voice, to).map(|voice| (voice, None));
                    }
                    self.drop_outdated();
                    (self.report)(Heard::Stopped);
                }
                Work::Push(_) => {}
                Work::Stop => (self.report)(Heard::Stopped), // it had failed
                Work::Refresh(files) => {
                    let all = files.iter().any(|f| f == VOICE_DETECTOR);
                    self.outdated.extend(self.models.iter().map(|m| m.0.clone()).filter(|f| all || files.contains(f)));
                    self.drop_outdated();
                }
            }
        }
    }

    /// Listens until told to stop, or to go on in another language, which it returns.
    fn listen(&mut self, voice: Voice, to: Option<Voice>) -> Option<Voice> {
        let model = self.load(&voice)?;
        // The engine ignores codes it lacks and would then guess among all its languages: refuse instead.
        if !model.langs().iter().any(|l| l.eq_ignore_ascii_case(voice.code)) {
            (self.report)(Heard::Failed(voice.clone(), format!("the model has no language {}", voice.code)));
            return None;
        }
        let mut session = start_session(&model, voice.code, Rc::new(Cell::new(1.0)));
        let tell = |update: Update| {
            if !update.finished.is_empty() {
                (self.report)(Heard::Said(voice.clone(), to.clone(), update.finished));
            }
            if let Some(open) = update.open {
                (self.report)(Heard::Hearing(open));
            }
        };
        loop {
            match self.queue.recv() {
                Ok(Work::Push(samples)) => tell(read(session.push(&samples))),
                Ok(Work::SwitchTo(next)) => {
                    tell(read(session.finish()));
                    return Some(next);
                }
                Ok(Work::Stop) | Err(_) => {
                    tell(read(session.finish()));
                    return None;
                }
                Ok(other) => self.waiting.push_back(other),
            }
        }
    }

    fn load(&mut self, voice: &Voice) -> Option<Rc<Models>> {
        let entry = if let Some(i) = self.models.iter().position(|m| m.0 == voice.file) {
            self.models.remove(i)
        } else {
            match load_model(&(self.path_of)(voice.file), &(self.path_of)(VOICE_DETECTOR)) {
                Ok(model) => (voice.file.to_string(), Rc::new(model)),
                Err(reason) => {
                    (self.report)(Heard::Failed(voice.clone(), reason));
                    return None;
                }
            }
        };
        let model = entry.1.clone();
        self.models.push(entry);
        if self.models.len() > MODELS_KEPT {
            self.models.remove(0);
        }
        Some(model)
    }

    fn drop_outdated(&mut self) {
        self.models.retain(|m| !self.outdated.contains(&m.0));
        self.outdated.clear();
    }
}

/// Fails if a file is damaged, or needs a newer engine.
pub fn load_model(model: &std::path::Path, detector: &std::path::Path) -> Result<Models, String> {
    let read = |path: &std::path::Path| std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()));
    let (asr, vad) = (read(model)?, read(detector)?);
    // The engine checks what it reads, but a damaged file must not end the app if it missed something.
    let loaded = std::panic::catch_unwind(|| Models::load(Files { asr: &asr, vad: &vad }));
    let mut models = loaded.map_err(|_| "the model is damaged".to_string())?.map_err(str::to_string)?;
    // Leave a core for the other apps: more threads than this gain little on short audio chunks.
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
    models.set_threads((cores * 3 / 4).clamp(1, 4));
    Ok(models)
}

/// `slowness`: how many times slower than it is the engine shall think the computer to be, such as when it has more to do.
pub fn start_session<'m>(model: &'m Models, code: &str, slowness: Rc<Cell<f64>>) -> Session<'m> {
    let begin = Instant::now();
    // The clock lets the engine measure its own speed, so that it re-reads open sentences less often on a slow computer.
    let clock = move || begin.elapsed().as_secs_f64() * slowness.get();
    let options = Options { start_lang: code.to_string(), clock: Some(Box::new(clock)), low_cpu: true, ..Options::default() };
    Session::new(model, &[code], options)
}

pub fn read(events: Vec<Event>) -> Update {
    let mut update = Update::default();
    for event in events {
        match event {
            Event::Commit(words) => {
                append(&mut update.finished, &words);
                update.open = Some(String::new());
            }
            Event::Partial { open, tail } => {
                let mut text = String::new();
                append(&mut text, &open);
                append(&mut text, &tail);
                update.open = Some(text);
            }
            _ => {}
        }
    }
    update
}

/// Joins words with spaces, except where the language writes them together.
pub fn append(text: &mut String, words: &[Word]) {
    for word in words {
        if !text.is_empty() && !word.join {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &[&str]) -> Vec<Word> {
        text.iter().map(|t| Word { text: t.to_string(), start: 0.0, end: 1.0, join: false }).collect()
    }

    #[test]
    fn reads_final_and_open_words() {
        let events =
            vec![Event::Commit(words(&["Hello,", "you."])), Event::Eou { at: 1.4, p: 0.93 }, Event::Partial { open: words(&["How"]), tail: words(&["are"]) }];
        assert_eq!(read(events), Update { finished: "Hello, you.".into(), open: Some("How are".into()) });
    }

    #[test]
    fn clears_the_open_words_when_they_become_final() {
        assert_eq!(read(vec![Event::Commit(words(&["Yes."]))]), Update { finished: "Yes.".into(), open: Some("".into()) });
        assert_eq!(read(vec![]), Update::default());
    }

    #[test]
    fn joins_words_that_are_written_together() {
        let mut chinese = words(&["你", "好"]);
        chinese[1].join = true;
        assert_eq!(read(vec![Event::Commit(chinese)]).finished, "你好");
    }

    #[test]
    fn a_damaged_model_is_refused_with_a_reason() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("x");
        std::fs::write(&file, "not a model").unwrap();
        assert!(!load_model(&file, &file).err().unwrap().is_empty());
    }

    #[test]
    fn a_missing_model_is_reported_and_dictation_goes_on() {
        let (send, receive) = channel();
        let dictation = Dictation::new(|f| PathBuf::from("/nowhere").join(f), move |heard| drop(send.send(heard)));
        let english = crate::voices::Language::new("en", "").voice().unwrap();
        for _ in 0..2 {
            dictation.start(english.clone(), None);
            dictation.push(vec![0.0; 1600]);
            dictation.stop();
            assert!(matches!(receive.recv().unwrap(), Heard::Failed(..)));
            assert!(matches!(receive.recv().unwrap(), Heard::Stopped));
            assert!(matches!(receive.recv().unwrap(), Heard::Stopped)); // for the stop
        }
    }
}
