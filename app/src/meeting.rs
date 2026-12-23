//! Writes what is said in a meeting into a text file, as it is said: the microphone is "Me", and the people that the
//! speakers play are "Speaker 1", "Speaker 2" and so on, by their voices. Only the text is kept, never the sound.

use crate::audio::{Source, listen, loudness};
use crate::models::save;
use crate::platform::{LocalTime, local_time};
use crate::speakers::{Live, Piece, who_said_what};
use crate::speech::{SAMPLE_RATE, append, load_model, start_session};
use crate::voiceprint::VoicePrinter;
use crate::voices::Voice;
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tinyasr::{Event, Models, Session, Word};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Me,
    Others,
}

use Side::{Me, Others};

impl Side {
    pub const BOTH: [Side; 2] = [Me, Others];

    fn name(self) -> &'static str {
        match self {
            Me => "Me",
            Others => "Others",
        }
    }
}

/// How a meeting ended.
#[derive(Clone, Debug, PartialEq)]
pub enum End {
    Saved(PathBuf, Vec<Speaker>),
    /// Nobody spoke, so there is no file.
    Silent,
    /// The speech model could not be used.
    Damaged(String),
    Disk(String),
}

/// Someone in the text of a meeting.
#[derive(Clone, Debug, PartialEq)]
pub struct Speaker {
    /// As in the text, such as "Speaker 1".
    pub name: String,
    /// Something they said, to recognise them by.
    pub said: String,
}

/// What a meeting reports, from its own threads.
#[derive(Clone, Debug, PartialEq)]
pub enum Progress {
    Level(f32),
    /// A line went into the file, here without its time.
    Wrote(String),
    /// Whether this side can be heard. A device that fails is tried again until the end.
    Hears(Side, bool),
    /// Whether everything so far is in the file. If not, it is tried again.
    Saves(bool),
    /// Nothing comes after it.
    Ended(End),
}

pub struct Plan {
    /// Of `Side::BOTH`.
    pub sources: [Source; 2],
    pub voice: Voice,
    pub model: PathBuf,
    pub detector: PathBuf,
    /// The model for voices. Without it, all the others are "Others".
    pub voices: Option<PathBuf>,
    /// Where the text file goes.
    pub folder: PathBuf,
}

/// A meeting being written. It ends when it is stopped or dropped.
pub struct Meeting {
    /// The listening threads notice when these are gone.
    ears: Vec<Sender<()>>,
    writer: JoinHandle<()>,
}

enum Work {
    Opened(Side),
    /// The sound, and when it ended.
    Sound(Side, Instant, Vec<f32>),
    Failed(Side),
}

impl Meeting {
    /// Returns at once.
    pub fn start(plan: Plan, report: impl Fn(Progress) + Send + Sync + 'static) -> Meeting {
        let report: Arc<dyn Fn(Progress) + Send + Sync> = Arc::new(report);
        let begin = (Instant::now(), local_time());
        let (work, queue) = channel();
        let ear = |side: Side| {
            let (stop, stopped) = channel();
            let (source, work, report) = (plan.sources[side as usize].clone(), work.clone(), report.clone());
            let run = move || keep_listening(side, &source, &work, &*report, &stopped);
            std::thread::Builder::new().name(format!("meeting, {}", side.name())).spawn(run).expect("a thread to listen");
            stop
        };
        let ears = Side::BOTH.map(ear).into();
        let write = move || {
            let written = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| write(&plan, begin, &queue, &*report)));
            report(Progress::Ended(written.unwrap_or_else(|_| End::Damaged("the recognition failed".into()))));
        };
        let writer = std::thread::Builder::new().name("meeting".into()).spawn(write).expect("a thread to write");
        Meeting { ears, writer }
    }

    /// What was said until now is still written, and then `Progress::Ended` comes.
    pub fn stop(&mut self) {
        self.ears.clear();
    }

    /// Stops, and waits for the rest to be written, but no longer than this.
    pub fn finish(mut self, limit: Duration) {
        self.stop();
        let begin = Instant::now();
        while !self.writer.is_finished() && begin.elapsed() < limit {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Until stopped. If a device fails, such as a headset that is unplugged, another may take its place.
fn keep_listening(side: Side, source: &Source, work: &Sender<Work>, report: &dyn Fn(Progress), stopped: &Receiver<()>) {
    loop {
        let sound = |samples: Vec<f32>| {
            report(Progress::Level(loudness(&samples)));
            let _ = work.send(Work::Sound(side, Instant::now(), samples));
        };
        let opened = || drop(work.send(Work::Opened(side)));
        let Err(problem) = listen(source, &opened, &sound, stopped) else { return };
        eprintln!("meeting, {}: {problem}", side.name());
        let _ = work.send(Work::Failed(side));
        if stopped.recv_timeout(Duration::from_secs(1)) != Err(RecvTimeoutError::Timeout) {
            return;
        }
    }
}

fn write(plan: &Plan, (begin, clock): (Instant, LocalTime), queue: &Receiver<Work>, report: &dyn Fn(Progress)) -> End {
    let page = match Page::new(&plan.folder, clock, plan.voice.name) {
        Ok(page) => page,
        Err(e) => return End::Disk(format!("{}: {e}", plan.folder.display())),
    };
    let model = match model_of(plan) {
        Ok(model) => model,
        Err(reason) => return page.discard(End::Damaged(reason)),
    };
    let mut minutes = Minutes::new(plan, &model, page);
    let mut hears = [true; 2];
    // As of the sound being worked on: a slow computer can be behind
    let mut now = 0.0f64;
    loop {
        let work = queue.recv_timeout(Duration::from_millis(100));
        match work {
            Ok(Work::Sound(side, at, samples)) => {
                now = now.max((at - begin).as_secs_f64());
                minutes.hear(side, now, &samples);
            }
            Ok(Work::Opened(side)) | Ok(Work::Failed(side)) => {
                let works = matches!(work, Ok(Work::Opened(_)));
                if std::mem::replace(&mut hears[side as usize], works) != works {
                    report(Progress::Hears(side, works));
                }
            }
            Err(RecvTimeoutError::Timeout) => now = begin.elapsed().as_secs_f64(),
            Err(RecvTimeoutError::Disconnected) => return minutes.finish(report),
        }
        minutes.pass_time(now, report);
    }
}

/// Writes a meeting from recordings, as fast as it can. For tests and measurements.
pub fn write_recordings(plan: &Plan, report: &dyn Fn(Progress)) -> Result<End, String> {
    const STEP: usize = SAMPLE_RATE as usize / 20;
    let recording = |side: Side| match &plan.sources[side as usize] {
        Source::Recording(path) => crate::audio::read_wav(path),
        _ => Err("not a recording".to_string()),
    };
    let sounds = [recording(Me)?, recording(Others)?];
    let model = model_of(plan)?;
    let page = Page::new(&plan.folder, local_time(), plan.voice.name).map_err(|e| e.to_string())?;
    let mut minutes = Minutes::new(plan, &model, page);
    for step in 0..sounds[0].len().max(sounds[1].len()).div_ceil(STEP) {
        let now = ((step + 1) * STEP) as f64 / SAMPLE_RATE as f64;
        for side in Side::BOTH {
            let mut samples: Vec<f32> = sounds[side as usize].iter().skip(step * STEP).take(STEP).copied().collect();
            samples.resize(STEP, 0.0);
            minutes.hear(side, now, &samples);
        }
        minutes.pass_time(now, report);
    }
    Ok(minutes.finish(report))
}

fn model_of(plan: &Plan) -> Result<Models, String> {
    let model = load_model(&plan.model, &plan.detector)?;
    if model.langs().iter().any(|l| l.eq_ignore_ascii_case(plan.voice.code)) {
        Ok(model)
    } else {
        Err(format!("the model has no language {}", plan.voice.code))
    }
}

/// Makes the text of a meeting out of its sound.
struct Minutes<'m> {
    tracks: [Track<'m>; 2],
    transcript: Transcript,
    page: Page,
}

impl<'m> Minutes<'m> {
    fn new(plan: &Plan, model: &'m Models, mut page: Page) -> Minutes<'m> {
        let printer = plan.voices.as_ref().and_then(|path| VoicePrinter::load(path).inspect_err(|e| eprintln!("voices: {e}")).ok());
        page.knows_voices = printer.is_some();
        let track =
            |printer| Track { session: start_session(model, plan.voice.code), timeline: Timeline::default(), open: None, sound: Sound::default(), printer };
        Minutes { tracks: [track(None), track(printer)], transcript: Transcript::default(), page }
    }

    /// Sound that ended at `now`.
    fn hear(&mut self, side: Side, now: f64, samples: &[f32]) {
        let said = self.tracks[side as usize].hear(now, samples);
        self.transcript.add(side, said);
    }

    fn pass_time(&mut self, now: f64, report: &dyn Fn(Progress)) {
        for side in Side::BOTH {
            let said = self.tracks[side as usize].pass_time(now);
            self.transcript.add(side, said);
        }
        let settled = [0, 1].map(|i| self.tracks[i].settled(now));
        self.page.write(self.transcript.take(settled), report);
    }

    fn finish(mut self, report: &dyn Fn(Progress)) -> End {
        for (side, track) in Side::BOTH.into_iter().zip(self.tracks) {
            self.transcript.add(side, track.finish());
        }
        self.page.write(self.transcript.take([f32::INFINITY; 2]), report);
        self.page.finish()
    }
}

/// Words that one person said without a pause.
#[derive(Clone, Debug)]
struct Phrase {
    /// Never empty.
    words: Vec<Word>,
    /// Its voice, if it can be told.
    voice: Piece,
    /// Whether it goes on the sentence of the phrase before.
    goes_on: bool,
}

/// Recognition of one side.
struct Track<'m> {
    session: Session<'m>,
    timeline: Timeline,
    /// When the words began that may still change.
    open: Option<f32>,
    /// Only for the voices.
    sound: Sound,
    printer: Option<VoicePrinter>,
}

impl Track<'_> {
    /// Sound that ended at `now`. Returns what is final.
    fn hear(&mut self, now: f64, samples: &[f32]) -> Vec<Phrase> {
        self.timeline.sound(now, samples.len());
        self.push(samples)
    }

    /// Sentences end in silence, so it is made up when no sound comes at all.
    fn pass_time(&mut self, now: f64) -> Vec<Phrase> {
        let silence = self.timeline.silence(now);
        if silence == 0 { vec![] } else { self.push(&vec![0.0; silence]) }
    }

    fn push(&mut self, samples: &[f32]) -> Vec<Phrase> {
        if self.printer.is_some() {
            self.sound.push(samples);
        }
        let events = self.session.push(samples);
        self.read(events)
    }

    fn finish(mut self) -> Vec<Phrase> {
        let events = self.session.finish();
        self.read(events)
    }

    fn read(&mut self, events: Vec<Event>) -> Vec<Phrase> {
        let mut said = vec![];
        for event in events {
            match event {
                Event::Commit(words) => {
                    said.extend(self.phrases(words));
                    self.open = None;
                }
                Event::Partial { open, tail } => self.open = open.first().or(tail.first()).map(|w| self.timeline.when(w.start)),
                _ => {}
            }
        }
        said
    }

    /// Two people can be in one sentence of the engine, so it is cut wherever another may have begun.
    fn phrases(&self, words: Vec<Word>) -> Vec<Phrase> {
        let mut phrases: Vec<Phrase> = vec![];
        for words in if self.printer.is_some() { cut(words) } else { vec![words] } {
            let (Some(first), Some(last)) = (words.first(), words.last()) else { continue };
            let (from, to) = (first.start, last.end.max(first.start));
            let print = self.printer.as_ref().and_then(|p| p.print(self.sound.between(from, to)));
            let voice = Piece { print, seconds: to - from, start: self.timeline.when(from) };
            let when = |mut word: Word| {
                (word.start, word.end) = (self.timeline.when(word.start), self.timeline.when(word.end));
                word
            };
            phrases.push(Phrase { words: words.into_iter().map(when).collect(), voice, goes_on: !phrases.is_empty() });
        }
        phrases
    }

    /// Everything said before this is final.
    fn settled(&self, now: f64) -> f32 {
        /// Until words show after they are said.
        const DELAY: f32 = 1.5;
        /// The engine ends a sentence before this. What stays open longer is noise, and must not hold up the other side.
        const LONGEST: f32 = 30.0;
        let now = now as f32;
        self.open.map_or(now - DELAY, |open| open.clamp(now - LONGEST, now))
    }
}

/// After every pause, and after every . ? or !
fn cut(words: Vec<Word>) -> Vec<Vec<Word>> {
    const PAUSE: f32 = 0.3;
    const ENDS: [char; 11] = ['.', '?', '!', '…', '。', '？', '！', '؟', '۔', '।', '။'];
    let mut pieces: Vec<Vec<Word>> = vec![];
    for word in words {
        match pieces.last_mut() {
            Some(piece) if piece.last().is_some_and(|w| !w.text.trim_end_matches(['"', '”', '»', ')']).ends_with(ENDS) && word.start - w.end < PAUSE) => {
                piece.push(word)
            }
            _ => pieces.push(vec![word]),
        }
    }
    pieces
}

/// The last minute of what the engine heard, for the voices in it. It is only in memory.
#[derive(Default)]
struct Sound {
    samples: Vec<f32>,
    /// How many came before them.
    gone: usize,
}

impl Sound {
    fn push(&mut self, samples: &[f32]) {
        const MINUTE: usize = 60 * SAMPLE_RATE as usize;
        self.samples.extend_from_slice(samples);
        if self.samples.len() > 2 * MINUTE {
            let old = self.samples.len() - MINUTE;
            self.samples.drain(..old);
            self.gone += old;
        }
    }

    /// In seconds of the engine's time.
    fn between(&self, from: f32, to: f32) -> &[f32] {
        let place = |seconds: f32| ((seconds as f64 * SAMPLE_RATE as f64) as usize).saturating_sub(self.gone).min(self.samples.len());
        &self.samples[place(from)..place(to).max(place(from))]
    }
}

/// Relates the engine's time, which counts only the sound it was given, to that of the meeting. Times are in seconds.
#[derive(Default)]
struct Timeline {
    samples: usize,
    /// When the last sound ended.
    last: f64,
    /// How much silence was made up since.
    made_up: f64,
    /// From an engine time on, how much later it is in the meeting.
    offsets: Vec<(f64, f64)>,
}

impl Timeline {
    fn engine(&self) -> f64 {
        self.samples as f64 / SAMPLE_RATE as f64
    }

    fn sound(&mut self, now: f64, samples: usize) {
        let offset = now - samples as f64 / SAMPLE_RATE as f64 - self.engine();
        if self.offsets.last().is_none_or(|last| (last.1 - offset).abs() > 0.1) {
            self.offsets.push((self.engine(), offset));
        }
        self.samples += samples;
        self.last = now;
        self.made_up = 0.0;
    }

    /// How many samples of silence to give the engine now.
    fn silence(&mut self, now: f64) -> usize {
        /// Sound comes at least this often, unless there is none.
        const USUAL: f64 = 0.25;
        /// Ends any sentence. More would be work for nothing: hours of it, if the computer slept.
        const ENOUGH: f64 = 4.0;
        let due = (now - self.last - USUAL).min(ENOUGH) - self.made_up;
        if due < 0.1 {
            return 0;
        }
        let samples = (due * SAMPLE_RATE as f64) as usize;
        self.made_up += due;
        self.samples += samples;
        samples
    }

    fn when(&self, engine: f32) -> f32 {
        let from = self.offsets.iter().rev().find(|o| o.0 <= engine as f64).or(self.offsets.first());
        engine + from.map_or(0.0, |o| o.1 as f32)
    }
}

/// Puts the phrases of both sides in order, and leaves out what the microphone heard from the speakers.
#[derive(Default)]
struct Transcript {
    /// Of `Side::BOTH`.
    waiting: [VecDeque<Phrase>; 2],
    /// How many of my phrases were already checked for the speakers' words.
    checked: usize,
    /// What the speakers played lately.
    played: VecDeque<Word>,
}

/// How much later than the speakers' words the same words come from the microphone. Below 0, as the engine's times are
/// not exact.
const ECHO: std::ops::Range<f32> = -0.6..1.2;

impl Transcript {
    fn add(&mut self, side: Side, phrases: Vec<Phrase>) {
        for phrase in phrases {
            if side == Others {
                self.played.extend(phrase.words.iter().cloned());
            }
            self.waiting[side as usize].push_back(phrase);
        }
    }

    /// The phrases that are ready. `settled`: until when all of each side is known.
    fn take(&mut self, settled: [f32; 2]) -> Vec<(Side, Phrase)> {
        while let Some(mine) = self.waiting[Me as usize].get_mut(self.checked)
            && mine.words.last().unwrap().start - ECHO.start <= settled[Others as usize]
        {
            mine.words = without_echo(std::mem::take(&mut mine.words), self.played.make_contiguous());
            if mine.words.is_empty() {
                self.waiting[Me as usize].remove(self.checked);
            } else {
                self.checked += 1;
            }
        }
        let start = |phrase: Option<&Phrase>| phrase.map(|p| p.words[0].start);
        // Nothing of mine that is still to come can be an echo of what was played before this
        let mine = start(self.waiting[Me as usize].get(self.checked)).unwrap_or(f32::INFINITY).min(settled[Me as usize]);
        while self.played.front().is_some_and(|w| w.start + ECHO.end + 1.0 < mine) {
            self.played.pop_front();
        }

        let mut ready = vec![];
        loop {
            let first = Side::BOTH.map(|side| start(self.waiting[side as usize].front()).unwrap_or(f32::INFINITY));
            let side = if first[Me as usize] <= first[Others as usize] { Me } else { Others };
            let other = if side == Me { Others } else { Me } as usize;
            let begin = first[side as usize];
            let is_checked = side == Others || self.checked > 0;
            let is_next = first[other].is_finite() || settled[other] >= begin;
            if begin.is_infinite() || !is_checked || !is_next {
                return ready;
            }
            let phrase = self.waiting[side as usize].pop_front().unwrap();
            if side == Me {
                self.checked -= 1;
            }
            ready.push((side, phrase));
        }
    }
}

/// Without headphones the microphone hears the speakers too. The engine does not write exactly the same for both, so this
/// looks for runs of similar words at the same time, and keeps what I said before, after or in between.
fn without_echo(mine: Vec<Word>, played: &[Word]) -> Vec<Word> {
    let is_echo = |mine: &(String, f32), played: &(String, f32)| ECHO.contains(&(mine.1 - played.1)) && are_similar(&mine.0, &played.0);
    let plain = |words: &[Word]| words.iter().map(|w| (plain(&w.text), w.start)).collect::<Vec<_>>();
    let (a, b) = (plain(&mine), plain(played));
    // The longest common sequence: best[i][j] is that of a[i..] and b[j..]
    let mut best = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            best[i][j] = if is_echo(&a[i], &b[j]) { best[i + 1][j + 1] + 1 } else { best[i + 1][j].max(best[i][j + 1]) };
        }
    }
    let (mut echoes, mut i, mut j) = (vec![], 0, 0);
    while i < a.len() && j < b.len() {
        if is_echo(&a[i], &b[j]) {
            echoes.push(i);
            (i, j) = (i + 1, j + 1);
        } else if best[i + 1][j] >= best[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    if echoes.is_empty() {
        return mine;
    }

    // Mostly an echo: a few other words in it are misheard ones. Mostly mine: a few words in common are chance.
    let mostly = echoes.len() * 2 >= mine.len();
    let (misheard, chance) = if mostly { (2, 0) } else { (1, 3) };
    let mut keep = vec![true; mine.len()];
    let mut run = 0;
    for i in 0..echoes.len() {
        let is_last = echoes.get(i + 1).is_none_or(|next| next - echoes[i] > misheard + 1);
        if is_last {
            if i + 1 - run > chance {
                keep[echoes[run]..=echoes[i]].fill(false);
            }
            run = i + 1;
        }
    }
    if mostly {
        let (first, last) = (echoes[0], echoes[echoes.len() - 1]);
        for edge in [0..first, last + 1..mine.len()] {
            if edge.len() <= misheard {
                keep[edge].fill(false);
            }
        }
    }
    mine.into_iter().zip(keep).filter_map(|(word, keep)| keep.then_some(word)).collect()
}

/// Without marks and capitals.
fn plain(word: &str) -> String {
    word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The same, or up to a third of the letters differ.
fn are_similar(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let longest = a.len().max(b.len());
    if a.is_empty() || b.is_empty() || a.len().abs_diff(b.len()) * 3 > longest {
        return false;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 0..a.len() {
        let mut diagonal = std::mem::replace(&mut row[0], i + 1);
        for j in 0..b.len() {
            let changed = diagonal + usize::from(a[i] != b[j]);
            diagonal = row[j + 1];
            row[j + 1] = changed.min(diagonal + 1).min(row[j] + 1);
        }
    }
    row[b.len()] * 3 <= longest
}

/// Who said something, as far as it is known.
type Who = Option<usize>;

/// One phrase in the text file.
struct Entry {
    side: Side,
    who: Who,
    voice: Piece,
    text: String,
    goes_on: bool,
    /// Written without a space before it.
    joins: bool,
}

/// The text file. Every line is in it as soon as it is known, so that a crash loses little.
struct Page {
    path: PathBuf,
    /// None once all is written.
    file: Option<File>,
    clock: LocalTime,
    title: String,
    /// All of the meeting, to put right at the end who said what.
    entries: Vec<Entry>,
    knows_voices: bool,
    live: Live,
    /// What the file should have until now, and how much of it is there.
    text: Vec<u8>,
    written: usize,
    is_saved: bool,
    tried: Instant,
}

impl Page {
    fn new(folder: &Path, clock: LocalTime, language: &str) -> io::Result<Page> {
        std::fs::create_dir_all(folder)?;
        let LocalTime { year, month, day, hour, minute, .. } = clock;
        let date = format!("{year}-{month:02}-{day:02}");
        let mut number = 1;
        let (path, file) = loop {
            let again = if number == 1 { String::new() } else { format!(" ({number})") };
            let path = folder.join(format!("{date} {hour:02}.{minute:02} meeting{again}.txt"));
            match OpenOptions::new().append(true).create_new(true).open(&path) {
                Ok(file) => break (path, file),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && number < 100 => number += 1,
                Err(e) => return Err(e),
            }
        };
        let title = format!("Meeting on {date} at {hour:02}:{minute:02}, in {language}\n\n");
        let text = title.clone().into_bytes();
        let (entries, live) = (vec![], Live::default());
        Ok(Page { path, file: Some(file), clock, title, entries, knows_voices: false, live, text, written: 0, is_saved: true, tried: Instant::now() })
    }

    fn write(&mut self, phrases: Vec<(Side, Phrase)>, report: &dyn Fn(Progress)) {
        let retry = !self.is_saved && self.tried.elapsed() > Duration::from_secs(2);
        if phrases.is_empty() && !retry {
            return;
        }
        let new = self.entries.len();
        for (side, phrase) in phrases {
            let who = if side == Others { self.live.who(&phrase.voice) } else { None };
            let mut text = String::new();
            append(&mut text, &phrase.words);
            // My words may begin later than the phrase did, without an echo
            let voice = Piece { start: phrase.words[0].start, ..phrase.voice };
            self.entries.push(Entry { side, who, voice, text, goes_on: phrase.goes_on, joins: phrase.words[0].join });
        }
        for (start, name, text) in self.lines(new) {
            let line = format!("{name}: {text}");
            self.text.extend(format!("[{}] {line}\n", self.clock.after(start as u32)).into_bytes());
            report(Progress::Wrote(line));
        }
        self.tried = Instant::now();
        let result = self.flush();
        if let Err(e) = &result {
            eprintln!("{}: {e}", self.path.display());
        }
        if std::mem::replace(&mut self.is_saved, result.is_ok()) != result.is_ok() {
            report(Progress::Saves(result.is_ok()));
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        let Some(file) = &mut self.file else { return Ok(()) };
        while self.written < self.text.len() {
            match file.write(&self.text[self.written..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(written) => self.written += written,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn name(&self, entry: &Entry) -> String {
        match (entry.side, entry.who) {
            (Others, Some(number)) if self.knows_voices => format!("Speaker {}", number + 1),
            (side, _) => side.name().to_string(),
        }
    }

    /// When each line began, who said it, and the text, from an entry on. Phrases of one sentence make one line.
    fn lines(&self, from: usize) -> Vec<(f32, String, String)> {
        let mut lines: Vec<(f32, String, String)> = vec![];
        for entry in &self.entries[from..] {
            let name = self.name(entry);
            match lines.last_mut() {
                Some((_, last, text)) if entry.goes_on && *last == name => {
                    if !entry.joins {
                        text.push(' ');
                    }
                    text.push_str(&entry.text);
                }
                _ => lines.push((entry.voice.start, name, entry.text.clone())),
            }
        }
        lines
    }

    fn finish(mut self) -> End {
        if self.entries.is_empty() {
            return self.discard(End::Silent);
        }
        if let Err(e) = self.flush() {
            return End::Disk(format!("{}: {e}", self.path.display()));
        }
        // Windows may refuse to replace an open file
        self.file = None;
        if self.knows_voices {
            self.correct();
        }
        let mut speakers: Vec<Speaker> = vec![];
        for (_, name, said) in self.lines(0) {
            match speakers.iter_mut().find(|s| s.name == name) {
                // Long enough to recognise them by
                Some(speaker) if speaker.said.chars().count() < 40 && said.chars().count() > speaker.said.chars().count() => speaker.said = said,
                Some(_) => {}
                None => speakers.push(Speaker { name, said }),
            }
        }
        End::Saved(self.path, speakers)
    }

    /// Now that all is said, it is clearer who said what.
    fn correct(&mut self) {
        let theirs: Vec<usize> = (0..self.entries.len()).filter(|&i| self.entries[i].side == Others).collect();
        let pieces: Vec<Piece> = theirs.iter().map(|&i| self.entries[i].voice.clone()).collect();
        let before: Vec<Who> = theirs.iter().map(|&i| std::mem::take(&mut self.entries[i].who)).collect();
        let after = who_said_what(&pieces);
        theirs.iter().zip(&after).for_each(|(&i, who)| self.entries[i].who = *who);
        let mut text = self.title.clone();
        for (start, name, said) in self.lines(0) {
            text += &format!("[{}] {name}: {said}\n", self.clock.after(start as u32));
        }
        if text.as_bytes() == self.text {
            return;
        }
        // Not if the user has changed it meanwhile
        let is_ours = std::fs::read(&self.path).is_ok_and(|now| now == self.text);
        let saved = is_ours.then(|| save(&self.path, text.as_bytes()));
        if !matches!(saved, Some(Ok(()))) {
            eprintln!("{}: the speakers are not corrected: {saved:?}", self.path.display());
            theirs.iter().zip(before).for_each(|(&i, who)| self.entries[i].who = who);
        }
    }

    /// Removes the file, which has no lines yet.
    fn discard(self, end: End) -> End {
        drop(self.file);
        let _ = std::fs::remove_file(&self.path);
        end
    }
}

/// Gives people their names in the text of a meeting: pairs of the old one and the new. Two can get the same.
pub fn rename(path: &Path, names: &[(String, String)]) -> io::Result<()> {
    let text = std::fs::read_to_string(path)?;
    let new = |line: &str| {
        // "[10:02:14] Speaker 1: Hello"
        let (time, rest) = line.split_once("] ").filter(|(time, _)| time.len() == 9 && time.starts_with('['))?;
        let (_, name) = names.iter().find(|(old, _)| rest.strip_prefix(old.as_str()).is_some_and(|rest| rest.starts_with(": ")))?;
        let said = rest.split_once(": ")?.1;
        Some(format!("{time}] {name}: {said}"))
    };
    let lines: Vec<String> = text.split('\n').map(|line| new(line).unwrap_or_else(|| line.to_string())).collect();
    save(path, lines.join("\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Words that begin at `start`, three in a second.
    fn said(start: f32, text: &str) -> Vec<Word> {
        let word = |(i, w): (usize, &str)| Word { text: w.into(), start: start + i as f32 / 3.0, end: start + i as f32 / 3.0 + 0.3, join: false };
        text.split(' ').enumerate().map(word).collect()
    }

    fn after_echo(mine: Vec<Word>, played: Vec<Word>) -> String {
        let mut text = String::new();
        append(&mut text, &without_echo(mine, &played));
        text
    }

    fn phrase(start: f32, text: &str) -> Phrase {
        let words = said(start, text);
        let voice = Piece { print: None, seconds: words.len() as f32 / 3.0, start };
        Phrase { words, voice, goes_on: false }
    }

    fn texts(phrases: Vec<(Side, Phrase)>) -> Vec<String> {
        let text = |(side, phrase): (Side, Phrase)| {
            let mut text = String::new();
            append(&mut text, &phrase.words);
            format!("{}: {text}", side.name())
        };
        phrases.into_iter().map(text).collect()
    }

    #[test]
    fn leaves_out_what_the_microphone_hears_from_the_speakers() {
        let played = said(10.0, "Let me share my screen with all of you.");
        assert_eq!(after_echo(said(10.2, "Let me share my screen with all of you."), played.clone()), "");
        assert_eq!(after_echo(said(10.2, "Let me chair my scream with all you"), played.clone()), "", "misheard");
        assert_eq!(after_echo(said(10.2, "And let me share my screen with all"), played.clone()), "", "a part of it");
        assert_eq!(after_echo(said(14.0, "Let me share my screen with all of you."), played), "Let me share my screen with all of you.", "said later");
    }

    #[test]
    fn keeps_what_i_say_while_the_speakers_play() {
        let played = said(10.0, "Let me share my screen with all of you.");
        assert_eq!(after_echo(said(10.0, "I can not hear you with all of this noise"), played.clone()), "I can not hear you with all of this noise");
        assert_eq!(after_echo(said(10.1, "Let me share my screen with all of you. Can we start now please?"), played), "Can we start now please?");
        assert_eq!(after_echo(said(1.0, "Hello."), vec![]), "Hello.");
    }

    #[test]
    fn compares_words_as_they_sound() {
        for (a, b, similar) in [("screen", "scream", true), ("yes", "no", false), ("a", "a", true), ("a", "i", false), ("", "", false), ("سلام", "سلامت", true)]
        {
            assert_eq!(are_similar(a, b), similar, "{a} {b}");
        }
        assert_eq!(plain("“Don't”,"), "dont");
    }

    #[test]
    fn puts_both_sides_in_order() {
        let mut t = Transcript::default();
        t.add(Others, vec![phrase(3.0, "Yes, let us.")]);
        assert!(t.take([2.0, 5.0]).is_empty(), "I may have said something before");
        t.add(Me, vec![phrase(1.0, "Shall we start?")]);
        assert_eq!(texts(t.take([2.0, 5.0])), ["Me: Shall we start?"]);
        assert_eq!(texts(t.take([3.5, 5.0])), ["Others: Yes, let us."]);
        t.add(Me, vec![phrase(6.0, "Good.")]);
        assert!(t.take([8.0, 6.1]).is_empty(), "it may be an echo of words that are still open");
        assert_eq!(texts(t.take([8.0, 7.0])), ["Me: Good."]);
    }

    #[test]
    fn drops_an_echo_that_is_known_before_the_words_themselves() {
        let mut t = Transcript::default();
        t.add(Me, vec![phrase(1.2, "Shall we start now?"), phrase(5.0, "Yes, please.")]);
        assert!(t.take([7.0, 1.0]).is_empty());
        t.add(Others, vec![phrase(1.0, "Shall we start now?")]);
        assert_eq!(texts(t.take([7.0, 7.0])), ["Others: Shall we start now?", "Me: Yes, please."]);
        assert!(t.take([60.0, 60.0]).is_empty());
        assert!(t.played.is_empty(), "what is no longer needed is forgotten");
    }

    #[test]
    fn everything_comes_out_at_the_end() {
        let mut t = Transcript::default();
        t.add(Me, vec![phrase(4.0, "Bye.")]);
        t.add(Others, vec![phrase(5.0, "Goodbye everyone.")]);
        assert_eq!(texts(t.take([f32::INFINITY; 2])), ["Me: Bye.", "Others: Goodbye everyone."]);
    }

    #[test]
    fn keeps_the_time_when_no_sound_comes() {
        let second = SAMPLE_RATE as usize;
        let mut t = Timeline::default();
        t.sound(3.0, second); // the first sound, two seconds after the start
        assert_eq!(t.when(0.5), 2.5);
        let mut made_up = 0;
        for i in 1..=36_000 {
            made_up += t.silence(3.0 + i as f64 / 10.0);
        }
        assert!((3.8..=4.0).contains(&(made_up as f64 / second as f64)), "an hour of nothing costs little: {made_up}");
        let engine = t.engine();
        t.sound(3604.0, second);
        assert!((t.when(engine as f32 + 0.5) - 3603.5).abs() < 0.01);
        assert_eq!(t.when(0.5), 2.5);
        for i in 1..=100 {
            assert_eq!(t.silence(3604.0 + i as f64 / 20.0), 0);
            t.sound(3604.0 + i as f64 / 20.0, second / 20);
        }
        assert_eq!(t.offsets.len(), 2);
    }

    fn page(folder: &Path) -> Page {
        Page::new(folder, LocalTime { year: 2026, month: 3, day: 9, hour: 23, minute: 59, second: 50 }, "English").unwrap()
    }

    #[test]
    fn writes_each_line_with_its_time() {
        let temporary = tempfile::tempdir().unwrap();
        let folder = temporary.path().join("Documents").join("Say It Down");
        let mut first = page(&folder);
        first.write(vec![(Me, phrase(4.9, "Shall we start?"))], &|_| {});
        let path = folder.join("2026-03-09 23.59 meeting.txt");
        assert!(std::fs::read_to_string(&path).unwrap().ends_with("[23:59:54] Me: Shall we start?\n"), "before the end");
        first.write(vec![(Others, phrase(12.0, "سلام"))], &|_| {});
        let speakers = [("Me", "Shall we start?"), ("Others", "سلام")].map(|(name, said)| Speaker { name: name.into(), said: said.into() });
        assert_eq!(first.finish(), End::Saved(path.clone(), speakers.into()));
        let text = "Meeting on 2026-03-09 at 23:59, in English\n\n[23:59:54] Me: Shall we start?\n[00:00:02] Others: سلام\n";
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

        // Another in the same minute does not touch it, and leaves nothing behind if nobody speaks
        let second = page(&folder);
        assert_eq!(second.path, folder.join("2026-03-09 23.59 meeting (2).txt"));
        assert_eq!(second.finish(), End::Silent);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    }

    /// Said by one of several people, as a voice print.
    fn by(person: usize, seconds: f32, phrase: Phrase) -> (Side, Phrase) {
        let mut print = vec![0.0; 8];
        print[person] = 1.0;
        (Others, Phrase { voice: Piece { print: Some(print), seconds, ..phrase.voice }, ..phrase })
    }

    #[test]
    fn numbers_the_speakers_and_corrects_them_at_the_end() {
        for edited in [false, true] {
            let temporary = tempfile::tempdir().unwrap();
            let mut page = page(temporary.path());
            page.knows_voices = true;
            // Too short to know the voice before more is said
            page.write(vec![by(2, 0.8, phrase(1.0, "Hello."))], &|_| {});
            page.write(vec![by(2, 3.0, phrase(5.0, "I am the first.")), (Me, phrase(9.0, "Hi."))], &|_| {});
            page.write(vec![by(4, 3.0, phrase(10.0, "And I am another.")), by(2, 3.0, Phrase { goes_on: true, ..phrase(13.0, "Good.") })], &|_| {});
            page.write(vec![by(2, 3.0, phrase(17.0, "One.")), by(2, 3.0, Phrase { goes_on: true, ..phrase(18.0, "Two.") })], &|_| {});
            let path = page.path.clone();
            let live = std::fs::read_to_string(&path).unwrap();
            let rest = "[23:59:55] Speaker 1: I am the first.\n[23:59:59] Me: Hi.\n[00:00:00] Speaker 2: And I am another.\n[00:00:03] Speaker 1: Good.\n[00:00:07] Speaker 1: One. Two.\n";
            assert!(live.ends_with(&format!("[23:59:51] Others: Hello.\n{rest}")), "{live}");
            if edited {
                std::fs::write(&path, "My own text").unwrap();
            }
            let End::Saved(_, speakers) = page.finish() else { panic!() };
            let text = std::fs::read_to_string(&path).unwrap();
            let names: Vec<&str> = speakers.iter().map(|s| s.name.as_str()).collect();
            if edited {
                assert_eq!((text.as_str(), &names[..]), ("My own text", &["Others", "Speaker 1", "Me", "Speaker 2"][..]));
            } else {
                assert!(text.ends_with(&format!("[23:59:51] Speaker 1: Hello.\n{rest}")), "{text}");
                assert_eq!((names, speakers[0].said.as_str()), (vec!["Speaker 1", "Me", "Speaker 2"], "I am the first."));
            }
        }
    }

    #[test]
    fn cuts_where_another_person_may_begin() {
        let mut words = said(0.0, "Shall we start? Yes, let us go “now.” Fine");
        words.last_mut().unwrap().start += 0.1;
        let mut more = said(4.0, "after a pause");
        words.append(&mut more);
        let texts: Vec<String> = cut(words).iter().map(|w| w.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")).collect();
        assert_eq!(texts, ["Shall we start?", "Yes, let us go “now.”", "Fine", "after a pause"]);
    }

    #[test]
    fn keeps_only_the_last_sound() {
        let mut sound = Sound::default();
        (0..150).for_each(|second| sound.push(&vec![second as f32; SAMPLE_RATE as usize]));
        assert!(sound.samples.len() <= 120 * SAMPLE_RATE as usize);
        assert_eq!(sound.between(148.0, 149.0), vec![148.0; SAMPLE_RATE as usize]);
        assert!(sound.between(1.0, 2.0).is_empty() && sound.between(200.0, 201.0).is_empty());
    }

    #[test]
    fn people_get_their_names() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().join("a.txt");
        std::fs::write(&path, "Title\n\n[10:00:00] Speaker 1: I am Speaker 2: no\n[10:00:02] Speaker 10: Hi\n[10:00:03] Speaker 2: Yes\nmy note\n").unwrap();
        let names = [("Speaker 1", "Sara"), ("Speaker 2", "Speaker 1")].map(|(a, b)| (a.to_string(), b.to_string()));
        rename(&path, &names).unwrap();
        let expected = "Title\n\n[10:00:00] Sara: I am Speaker 2: no\n[10:00:02] Speaker 10: Hi\n[10:00:03] Speaker 1: Yes\nmy note\n";
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_full_disk_is_reported_and_tried_again() {
        let temporary = tempfile::tempdir().unwrap();
        let mut page = page(temporary.path());
        let good = page.file.replace(OpenOptions::new().append(true).open("/dev/full").unwrap());
        let (send, receive) = channel();
        let report = |p| drop(send.send(p));
        page.write(vec![(Me, phrase(1.0, "One."))], &report);
        page.write(vec![(Me, phrase(2.0, "Two."))], &report);
        page.file = good;
        page.write(vec![(Me, phrase(3.0, "Three."))], &report);
        let (path, saves): (_, Vec<_>) = (page.path.clone(), receive.try_iter().filter(|p| matches!(p, Progress::Saves(_))).collect());
        assert_eq!(saves, [Progress::Saves(false), Progress::Saves(true)]);
        page.finish();
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.ends_with("[23:59:51] Me: One.\n[23:59:52] Me: Two.\n[23:59:53] Me: Three.\n"), "{text}");
    }

    #[test]
    fn a_meeting_that_can_not_begin_says_why() {
        let temporary = tempfile::tempdir().unwrap();
        let nowhere = || temporary.path().join("nothing");
        let plan = |folder: PathBuf| Plan {
            sources: [Source::Recording(nowhere()), Source::Recording(nowhere())],
            voice: crate::voices::Language::new("en", "").voice().unwrap(),
            model: nowhere(),
            detector: nowhere(),
            voices: None,
            folder,
        };
        let run = |plan| {
            let (send, receive) = channel();
            let meeting = Meeting::start(plan, move |p| drop(send.send(p)));
            let end = receive.iter().find_map(|p| if let Progress::Ended(end) = p { Some(end) } else { None });
            meeting.finish(Duration::from_secs(5));
            end.unwrap()
        };
        let folder = temporary.path().join("meetings");
        assert!(matches!(run(plan(folder.clone())), End::Damaged(_)));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        let file = temporary.path().join("a file");
        std::fs::write(&file, "").unwrap();
        assert!(matches!(run(plan(file)), End::Disk(_)));
    }
}
