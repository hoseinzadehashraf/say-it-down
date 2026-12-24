//! Writes what is said in a meeting into a text file, as it is said: the microphone is "Me", and the people that the
//! speakers play are "Speaker 1", "Speaker 2" and so on, by their voices. Only the text is kept, never the sound.
//! It can also write a recording, much faster than that plays.

use crate::audio::{Source, listen, loudness};
use crate::models::save;
use crate::people::{Known, People, number_of};
use crate::platform::{LocalTime, local_time};
use crate::recording::Recording;
use crate::speakers::{Live, MEMORABLE, Piece, Voice as Heard, recognise, voices, who_said_what};
use crate::speech::{SAMPLE_RATE, append, load_model, start_session};
use crate::transcripts::{Draft, Line, file_name, heading, heading_of_import, parse, recover, rename};
use crate::voiceprint::{Print, VoicePrinter};
use crate::voices::Voice;
use std::cell::Cell;
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tinyasr::{DEFAULT_BEAM, Event, Models, Session, Transcription, Word};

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
    Saved(PathBuf),
    /// Something went wrong in the app or with the recording, but the text until then is in the file.
    Broken(PathBuf),
    /// Nobody spoke, so there is no file, or no more in it than before.
    Silent,
    /// The speech model could not be used.
    Damaged(String),
    /// The recording could not be used.
    Unreadable(String),
    Disk(String),
}

/// What a meeting reports, from its own threads.
#[derive(Clone, Debug, PartialEq)]
pub enum Progress {
    Level(f32),
    /// Comes first: the file, and what it has already.
    Began(PathBuf, Vec<Line>),
    /// A line went into the file.
    Wrote(Line),
    /// What is being said, and may still change. It replaces the previous.
    Hearing(Vec<Line>),
    /// How much of a recording is written, and how long it is if that is known. In seconds.
    Read(f32, Option<f32>),
    /// The file has another name, as the user wanted, or why not.
    Renamed(Result<PathBuf, String>),
    /// Whether this side can be heard. A device that fails is tried again until the end.
    Hears(Side, bool),
    /// Whether everything so far is in the file. If not, it is tried again.
    Saves(bool),
    /// Nothing comes after it.
    Ended(End),
}

pub struct Plan {
    /// What a meeting hears, of `Side::BOTH`.
    pub sources: [Source; 2],
    pub voice: Voice,
    pub model: PathBuf,
    pub detector: PathBuf,
    /// The model for voices. Without it, all the others are "Others".
    pub voices: Option<PathBuf>,
    /// Where the text file goes.
    pub folder: PathBuf,
    /// The text of an earlier meeting, to go on in it.
    pub onto: Option<PathBuf>,
    /// Keeps what is not in the text yet: see `recover`.
    pub draft: PathBuf,
    /// Whose voices are known.
    pub people: People,
}

/// A meeting being written. It ends when it is stopped or dropped.
pub struct Meeting {
    /// The listening threads notice when these are gone.
    ears: Vec<Sender<()>>,
    /// New names for the file. Apart from the sound, as a slow computer can be behind with that.
    names: Sender<String>,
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
        let (names, new_names) = channel();
        let ear = |side: Side| {
            let (stop, stopped) = channel();
            let (source, work, report) = (plan.sources[side as usize].clone(), work.clone(), report.clone());
            let run = move || keep_listening(side, &source, &work, &*report, &stopped);
            std::thread::Builder::new().name(format!("meeting, {}", side.name())).spawn(run).expect("a thread to listen");
            stop
        };
        let ears = Side::BOTH.map(ear).into();
        let writer = spawn_writer(plan, report, End::Damaged, move |plan, report| write(plan, begin, &queue, &new_names, report));
        Meeting { ears, names, writer }
    }

    /// Writes a recording into a new text. Returns at once.
    pub fn import(plan: Plan, recording: PathBuf, report: impl Fn(Progress) + Send + Sync + 'static) -> Meeting {
        let clock = local_time();
        let (stop, stopped) = channel();
        let (names, new_names) = channel();
        let writer = spawn_writer(plan, Arc::new(report), End::Unreadable, move |plan, report| import(plan, clock, &recording, &stopped, &new_names, report));
        Meeting { ears: vec![stop], names, writer }
    }

    /// What was said until now is still written, and then `Progress::Ended` comes.
    pub fn stop(&mut self) {
        self.ears.clear();
    }

    /// Gives the file another name. `Progress::Renamed` answers, unless the meeting ends before.
    pub fn rename(&self, name: &str) {
        let _ = self.names.send(name.into());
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

/// Whatever happens, `Progress::Ended` comes. `failed`: how it ends if it fails before there is any text.
fn spawn_writer(
    plan: Plan,
    report: Arc<dyn Fn(Progress) + Send + Sync>,
    failed: fn(String) -> End,
    write: impl FnOnce(&Plan, &dyn Fn(Progress)) -> End + Send + 'static,
) -> JoinHandle<()> {
    let run = move || {
        let written = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| write(&plan, &*report)));
        let broken = || recover(&plan.draft).map_or_else(|| failed("the recognition failed".into()), End::Broken);
        report(Progress::Ended(written.unwrap_or_else(|_| broken())));
    };
    std::thread::Builder::new().name("meeting".into()).spawn(run).expect("a thread to write")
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

fn write(plan: &Plan, (begin, clock): (Instant, LocalTime), queue: &Receiver<Work>, names: &Receiver<String>, report: &dyn Fn(Progress)) -> End {
    let page = match Page::open(plan, clock) {
        Ok(page) => page,
        Err(e) => return End::Disk(format!("{}: {e}", plan.onto.as_ref().unwrap_or(&plan.folder).display())),
    };
    report(Progress::Began(page.path.clone(), parse(&page.title)));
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
        for name in names.try_iter() {
            report(Progress::Renamed(minutes.page.rename(&name)));
        }
        match work {
            Ok(Work::Sound(side, at, samples)) => {
                now = now.max((at - begin).as_secs_f64());
                minutes.catch_up(at.elapsed().as_secs_f64());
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

/// Everyone in a recording is one of the others: it does not say who the user is.
fn import(plan: &Plan, clock: LocalTime, path: &Path, stopped: &Receiver<()>, names: &Receiver<String>, report: &dyn Fn(Progress)) -> End {
    /// How much is read at a time, in samples.
    const STEP: usize = 10 * SAMPLE_RATE as usize;
    let mut recording = match Recording::open(path) {
        Ok(recording) => recording,
        Err(reason) => return End::Unreadable(format!("{}: {reason}", path.display())),
    };
    let mut page = match Page::import(plan, clock, path) {
        Ok(page) => page,
        Err(e) => return End::Disk(format!("{}: {e}", plan.folder.display())),
    };
    report(Progress::Began(page.path.clone(), parse(&page.title)));
    let model = match model_of(plan) {
        Ok(model) => model,
        Err(reason) => return page.discard(End::Damaged(reason)),
    };
    let printer = printer_of(plan);
    page.knows_voices = printer.is_some();
    // Nobody waits for the next word, so each sentence is read only once, when it is complete
    let mut text = Transcription::new(&model, &[plan.voice.code], DEFAULT_BEAM);
    let mut sound = Sound::default();
    // The voices are nearly as much work as the words, so they are told apart at the same time. What was said without a pause
    // stays together, as it makes one line
    let (to_print, waiting) = sync_channel::<Vec<(Phrase, Vec<f32>)>>(20);
    let (printed, ready) = channel();
    let print = move || {
        for said in waiting {
            let with_print = |(mut phrase, sound): (Phrase, Vec<f32>)| {
                phrase.voice.print = printer.as_ref().and_then(|p| p.print(&sound));
                (Others, phrase)
            };
            let _ = printed.send(said.into_iter().map(with_print).collect::<Vec<_>>());
        }
    };
    let printing = std::thread::Builder::new().name("voices".into()).spawn(print).expect("a thread for the voices");
    let (mut is_end, mut problem) = (false, None);
    while !is_end {
        let mut samples = vec![];
        while samples.len() < STEP && !is_end {
            match recording.read() {
                Ok(Some(more)) => samples.extend(more),
                Ok(None) => is_end = true,
                Err(reason) => (is_end, problem) = (true, Some(reason)),
            }
        }
        is_end |= stopped.try_recv() == Err(TryRecvError::Disconnected);
        sound.push(&samples);
        text.push(&samples);
        if is_end {
            text.finish();
        }
        for words in text.by_ref() {
            let with_sound = |phrase: Phrase| {
                let Piece { start, seconds, .. } = phrase.voice;
                (phrase, sound.between(start, start + seconds).to_vec())
            };
            let _ = to_print.send(phrases(words, page.knows_voices, |_, _| None, |time| time).into_iter().map(with_sound).collect());
        }
        page.write(ready.try_iter().flatten().collect(), report);
        report(Progress::Read(text.duration(), recording.length));
        for name in names.try_iter() {
            report(Progress::Renamed(page.rename(&name)));
        }
    }
    drop(to_print);
    page.write(ready.iter().flatten().collect(), report);
    if printing.join().is_err() {
        problem = Some("the voices failed".into()); // and the phrases after that are lost
    }
    let end = page.finish();
    let Some(reason) = problem else { return end };
    let reason = format!("{}: {reason}", path.display());
    eprintln!("{reason}");
    match end {
        End::Saved(path) => End::Broken(path),
        End::Silent => End::Unreadable(reason),
        end => end,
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
    let page = Page::open(plan, local_time()).map_err(|e| e.to_string())?;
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

fn printer_of(plan: &Plan) -> Option<VoicePrinter> {
    plan.voices.as_ref().and_then(|path| VoicePrinter::load(path).inspect_err(|e| eprintln!("voices: {e}")).ok())
}

/// Makes the text of a meeting out of its sound.
struct Minutes<'m> {
    tracks: [Track<'m>; 2],
    transcript: Transcript,
    page: Page,
    /// When it was last told what is being said.
    told: f64,
    /// For both sessions: see `start_session`.
    slowness: Rc<Cell<f64>>,
}

impl<'m> Minutes<'m> {
    fn new(plan: &Plan, model: &'m Models, mut page: Page) -> Minutes<'m> {
        let printer = printer_of(plan);
        page.knows_voices = printer.is_some();
        let slowness = Rc::new(Cell::new(1.0));
        let track = |printer| {
            let session = start_session(model, plan.voice.code, slowness.clone());
            Track { session, timeline: Timeline::default(), open: vec![], sound: Sound::default(), printer }
        };
        Minutes { tracks: [track(None), track(printer)], transcript: Transcript::default(), page, told: 0.0, slowness }
    }

    /// `behind`: how old the sound is, in seconds. Each session keeps its own work below real time, but knows nothing of the
    /// other one. When both together are too much, the open words are read less often, until all is up to date again.
    fn catch_up(&self, behind: f64) {
        self.slowness.set(slowness(behind));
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
        let wrote = self.page.write(self.transcript.take(settled), report);
        if wrote || (now - self.told).abs() >= 0.2 {
            self.told = now;
            let hearing = self.transcript.hearing([0, 1].map(|i| self.tracks[i].open.as_slice()));
            self.page.hear(hearing, report);
        }
        self.page.keep_draft(wrote);
    }

    fn finish(mut self, report: &dyn Fn(Progress)) -> End {
        for (side, track) in Side::BOTH.into_iter().zip(self.tracks) {
            self.transcript.add(side, track.finish());
        }
        self.page.write(self.transcript.take([f32::INFINITY; 2]), report);
        self.page.finish()
    }
}

/// From 1, when there is no hurry, to 4.
fn slowness(behind: f64) -> f64 {
    (behind + 0.5).clamp(1.0, 4.0)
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
    /// The words that may still change, in the time of the meeting.
    open: Vec<Word>,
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
                    let print = |from, to| self.printer.as_ref()?.print(self.sound.between(from, to));
                    said.extend(phrases(words, self.printer.is_some(), print, |time| self.timeline.when(time)));
                    self.open.clear();
                }
                Event::Partial { open, tail } => self.open = open.into_iter().chain(tail).map(|word| self.timed(word)).collect(),
                _ => {}
            }
        }
        said
    }

    fn timed(&self, word: Word) -> Word {
        timed(word, &|time| self.timeline.when(time))
    }

    /// Everything said before this is final.
    fn settled(&self, now: f64) -> f32 {
        /// Until words show after they are said.
        const DELAY: f32 = 1.5;
        /// The engine ends a sentence before this. What stays open longer is noise, and must not hold up the other side.
        const LONGEST: f32 = 30.0;
        let now = now as f32;
        self.open.first().map_or(now - DELAY, |open| open.start.clamp(now - LONGEST, now))
    }
}

/// Two people can be in one sentence of the engine, so with voices it is cut wherever another may have begun. `print` is
/// told from when to when. `when`: the time in the meeting, of one of the engine.
fn phrases(words: Vec<Word>, voices: bool, print: impl Fn(f32, f32) -> Option<Print>, when: impl Fn(f32) -> f32) -> Vec<Phrase> {
    let mut phrases: Vec<Phrase> = vec![];
    for words in if voices { cut(words) } else { vec![words] } {
        let (Some(first), Some(last)) = (words.first(), words.last()) else { continue };
        let (from, to) = (first.start, last.end.max(first.start));
        let voice = Piece { print: print(from, to), seconds: to - from, start: when(from) };
        phrases.push(Phrase { words: words.into_iter().map(|word| timed(word, &when)).collect(), voice, goes_on: !phrases.is_empty() });
    }
    phrases
}

fn timed(mut word: Word, when: &impl Fn(f32) -> f32) -> Word {
    (word.start, word.end) = (when(word.start), when(word.end));
    word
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

impl Transcript {
    /// What was said, but did not come out yet, and the words that are still `open`.
    fn hearing(&self, open: [&[Word]; 2]) -> Vec<(Side, Vec<Word>)> {
        let [mine, theirs] = Side::BOTH.map(|side| {
            let waiting = self.waiting[side as usize].iter().flat_map(|phrase| &phrase.words);
            waiting.chain(open[side as usize]).cloned().collect::<Vec<Word>>()
        });
        let played: Vec<Word> = self.played.iter().chain(open[Others as usize]).cloned().collect();
        let mut hearing = vec![(Me, without_echo(mine, &played)), (Others, theirs)];
        hearing.retain(|(_, words)| !words.is_empty());
        hearing.sort_by(|a, b| a.1[0].start.total_cmp(&b.1[0].start));
        hearing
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

/// The text file. Every line is in it as soon as it is known, and the draft has the rest, so that a crash loses nothing.
struct Page {
    path: PathBuf,
    /// None once all is written.
    file: Option<File>,
    clock: LocalTime,
    /// All that comes before the lines of this meeting: also those of earlier ones that it goes on.
    title: String,
    /// The file was there before.
    goes_on: bool,
    /// How many numbered speakers there were before.
    earlier: usize,
    people: People,
    /// Who may be recognised: as it was when the meeting began.
    known: Vec<Known>,
    /// Of the numbers in `Who`.
    names: Vec<String>,
    /// The highest number that anyone had so far. It is not given again when they are recognised.
    highest: usize,
    remembered: Instant,
    /// All of the meeting, to put right at the end who said what.
    entries: Vec<Entry>,
    knows_voices: bool,
    live: Live,
    /// What the file should have until now, and how much of it is there.
    text: Vec<u8>,
    written: usize,
    is_saved: bool,
    tried: Instant,
    /// What is being said.
    hearing: Vec<Line>,
    draft: PathBuf,
    /// The draft has everything.
    is_kept: bool,
    kept: Instant,
}

impl Page {
    fn open(plan: &Plan, clock: LocalTime) -> io::Result<Page> {
        recover(&plan.draft); // of an earlier meeting, if it could not be done until now
        match &plan.onto {
            Some(path) => Page::go_on(path, clock, plan.voice.name, &plan.draft),
            None => Page::new(&plan.folder, clock, plan.voice.name, &plan.draft),
        }
        .map(|page| page.with_people(plan))
    }

    fn with_people(self, plan: &Plan) -> Page {
        Page { people: plan.people.clone(), known: plan.people.known(plan.onto.as_deref()), ..self }
    }

    fn new(folder: &Path, clock: LocalTime, language: &str, draft: &Path) -> io::Result<Page> {
        let LocalTime { year, month, day, hour, minute, .. } = clock;
        let (path, file) = Page::create(folder, &format!("{year}-{month:02}-{day:02} {hour:02}.{minute:02} meeting"))?;
        Ok(Page::begin(path, file, clock, String::new(), heading(&clock, language, true), draft))
    }

    /// The text of a recording has its name, and the times in it count from the beginning.
    fn import(plan: &Plan, clock: LocalTime, recording: &Path) -> io::Result<Page> {
        recover(&plan.draft);
        let text = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
        let name = file_name(&text(recording.file_stem())).unwrap_or("Recording".into());
        let (path, file) = Page::create(&plan.folder, &name)?;
        let heading = heading_of_import(&clock, plan.voice.name, &text(recording.file_name()));
        let from_zero = LocalTime { hour: 0, minute: 0, second: 0, ..clock };
        Ok(Page::begin(path, file, from_zero, String::new(), heading, &plan.draft).with_people(plan))
    }

    /// A new file, with a number after the name if there is one already.
    fn create(folder: &Path, name: &str) -> io::Result<(PathBuf, File)> {
        std::fs::create_dir_all(folder)?;
        let mut number = 1;
        loop {
            let again = if number == 1 { String::new() } else { format!(" ({number})") };
            let path = folder.join(format!("{name}{again}.txt"));
            match OpenOptions::new().append(true).create_new(true).open(&path) {
                Ok(file) => return Ok((path, file)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && number < 100 => number += 1,
                Err(e) => return Err(e),
            }
        }
    }

    /// Goes on in the text of an earlier meeting.
    fn go_on(path: &Path, clock: LocalTime, language: &str, draft: &Path) -> io::Result<Page> {
        let before = std::fs::read_to_string(path)?;
        let file = OpenOptions::new().append(true).open(path)?;
        let gap = if before.ends_with('\n') { "\n" } else { "\n\n" };
        Ok(Page::begin(path.into(), file, clock, before, gap.to_string() + &heading(&clock, language, false), draft))
    }

    /// The heading only goes into the file with the first line.
    fn begin(path: PathBuf, file: File, clock: LocalTime, before: String, heading: String, draft: &Path) -> Page {
        // Who is not recognised gets a number that nobody has
        let earlier = parse(&before).into_iter().filter_map(|line| number_of(&line.name)).max().unwrap_or(0);
        let title = format!("{before}{heading}\n\n");
        let mut page = Page {
            path,
            file: Some(file),
            clock,
            goes_on: !before.is_empty(),
            earlier,
            people: People::default(),
            known: vec![],
            names: vec![],
            highest: earlier,
            remembered: Instant::now(),
            text: title.clone().into_bytes(),
            title,
            entries: vec![],
            knows_voices: false,
            live: Live::default(),
            written: before.len(),
            is_saved: true,
            tried: Instant::now(),
            hearing: vec![],
            draft: draft.into(),
            is_kept: false,
            kept: Instant::now(),
        };
        page.keep_draft(true);
        page
    }

    fn rename(&mut self, name: &str) -> Result<PathBuf, String> {
        let new = rename(&self.path, name)?;
        self.people.meeting_renamed(&self.path, &new);
        self.path = new;
        self.is_kept = false;
        self.keep_draft(true);
        Ok(self.path.clone())
    }

    /// What is being said, and is not final.
    fn hear(&mut self, hearing: Vec<(Side, Vec<Word>)>, report: &dyn Fn(Progress)) {
        let line = |(side, words): (Side, Vec<Word>)| {
            let mut text = String::new();
            append(&mut text, &words);
            Line { time: self.clock.after(words[0].start as u32), name: side.name().into(), text }
        };
        let hearing: Vec<Line> = hearing.into_iter().map(line).collect();
        if hearing != self.hearing {
            self.hearing = hearing.clone();
            self.is_kept = false;
            report(Progress::Hearing(hearing));
        }
    }

    /// Writes the draft if something changed, and not too often unless it must be `now`.
    fn keep_draft(&mut self, now: bool) {
        if self.is_kept || !now && self.kept.elapsed() < Duration::from_secs(1) {
            return;
        }
        let mut text = String::from_utf8_lossy(&self.text[self.written..]).into_owned();
        self.hearing.iter().for_each(|line| text += &format!("{line}\n"));
        let draft = Draft { path: self.path.clone(), length: self.written as u64, text };
        if let Err(e) = draft.save(&self.draft) {
            eprintln!("{}: {e}", self.draft.display());
        }
        (self.is_kept, self.kept) = (true, Instant::now());
    }

    /// Returns whether there was anything to write.
    fn write(&mut self, phrases: Vec<(Side, Phrase)>, report: &dyn Fn(Progress)) -> bool {
        let retry = !self.is_saved && self.tried.elapsed() > Duration::from_secs(2);
        if phrases.is_empty() && !retry {
            return false;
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
        (self.names, self.highest) = self.names_of(&self.live.voices(), &self.names, self.highest);
        for (start, name, text) in self.lines(new) {
            let line = Line { time: self.clock.after(start as u32), name, text };
            self.text.extend(format!("{line}\n").into_bytes());
            report(Progress::Wrote(line));
        }
        self.tried = Instant::now();
        self.is_kept = false;
        let result = self.flush();
        if let Err(e) = &result {
            eprintln!("{}: {e}", self.path.display());
        }
        if std::mem::replace(&mut self.is_saved, result.is_ok()) != result.is_ok() {
            report(Progress::Saves(result.is_ok()));
        }
        // In case the app does not live to see the end
        if self.knows_voices && self.remembered.elapsed() > Duration::from_secs(30) {
            self.remember(self.live.voices());
        }
        true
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
        let _ = file.sync_data(); // so that not even a power cut loses it
        Ok(())
    }

    fn name(&self, entry: &Entry) -> String {
        match (entry.side, entry.who) {
            (Others, Some(number)) if self.knows_voices => self.names[number].clone(),
            (side, _) => side.name().to_string(),
        }
    }

    /// The names of people by their voices. `before`: what they were called until now. Names stay, but who had only a
    /// number may be recognised.
    fn names_of(&self, voices: &[Option<Heard>], before: &[String], mut highest: usize) -> (Vec<String>, usize) {
        let found = recognise(voices, &self.known, before);
        let is_new = |name: &String| number_of(name).is_some_and(|number| number > self.earlier);
        let mut names = before.to_vec();
        for (i, found) in found.into_iter().enumerate() {
            match found {
                Some(name) if i < names.len() && is_new(&names[i]) => names[i] = name,
                _ if i < names.len() => {}
                Some(name) => names.push(name),
                None => {
                    highest += 1;
                    names.push(format!("Speaker {highest}"));
                }
            }
        }
        (names, highest)
    }

    /// Keeps the voices of this meeting, for the next ones.
    fn remember(&mut self, voices: Vec<Option<Heard>>) {
        let voices = self.names.iter().zip(voices).filter_map(|(name, voice)| Some((name.clone(), voice.filter(|v| v.weight >= MEMORABLE)?.print)));
        self.people.heard(&self.path, &voices.collect::<Vec<_>>(), &self.known);
        self.remembered = Instant::now();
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
            // The draft has the rest, and the next start tries again
            self.hearing.clear();
            self.is_kept = false;
            self.keep_draft(true);
            return End::Disk(format!("{}: {e}", self.path.display()));
        }
        // Windows may refuse to replace an open file
        self.file = None;
        if self.knows_voices {
            self.correct();
        }
        let _ = std::fs::remove_file(&self.draft);
        End::Saved(self.path)
    }

    /// Now that all is said, it is clearer who said what.
    fn correct(&mut self) {
        let theirs: Vec<usize> = (0..self.entries.len()).filter(|&i| self.entries[i].side == Others).collect();
        let pieces: Vec<Piece> = theirs.iter().map(|&i| self.entries[i].voice.clone()).collect();
        let before: Vec<Who> = theirs.iter().map(|&i| std::mem::take(&mut self.entries[i].who)).collect();
        let after = who_said_what(&pieces);
        theirs.iter().zip(&after).for_each(|(&i, who)| self.entries[i].who = *who);
        let heard = voices(&pieces, &after);
        let (names, _) = self.names_of(&heard, &[], self.earlier);
        let names_before = std::mem::replace(&mut self.names, names);
        let mut text = self.title.clone();
        for (start, name, said) in self.lines(0) {
            text += &format!("{}\n", Line { time: self.clock.after(start as u32), name, text: said });
        }
        if text.as_bytes() == self.text {
            return self.remember(heard);
        }
        // Not if the user has changed it meanwhile
        let is_ours = std::fs::read(&self.path).is_ok_and(|now| now == self.text);
        let saved = is_ours.then(|| save(&self.path, text.as_bytes()));
        if !matches!(saved, Some(Ok(()))) {
            eprintln!("{}: the speakers are not corrected: {saved:?}", self.path.display());
            theirs.iter().zip(before).for_each(|(&i, who)| self.entries[i].who = who);
            self.names = names_before;
            return self.remember(self.live.voices());
        }
        self.remember(heard);
    }

    /// Leaves everything as it was before the meeting, which has no lines yet.
    fn discard(self, end: End) -> End {
        drop(self.file);
        if !self.goes_on {
            let _ = std::fs::remove_file(&self.path);
        }
        let _ = std::fs::remove_file(&self.draft);
        end
    }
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
        Page::new(folder, LocalTime { year: 2026, month: 3, day: 9, hour: 23, minute: 59, second: 50 }, "English", &folder.join("data").join("draft.json"))
            .unwrap()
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
        assert_eq!(first.finish(), End::Saved(path.clone()));
        let text = "Meeting on 2026-03-09 at 23:59, in English\n\n[23:59:54] Me: Shall we start?\n[00:00:02] Others: سلام\n";
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

        // Another in the same minute does not touch it, and leaves nothing behind if nobody speaks
        let second = page(&folder);
        assert_eq!(second.path, folder.join("2026-03-09 23.59 meeting (2).txt"));
        assert_eq!(second.finish(), End::Silent);
        assert_eq!(files(&folder), ["2026-03-09 23.59 meeting.txt"]);
        assert_eq!(files(&folder.join("data")), [""; 0], "a meeting that ended needs no draft");
    }

    fn files(folder: &Path) -> Vec<String> {
        let files = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap());
        files.filter(|f| f.file_type().unwrap().is_file()).map(|f| f.file_name().into_string().unwrap()).collect()
    }

    #[test]
    fn goes_on_in_the_text_of_an_earlier_meeting() {
        let temporary = tempfile::tempdir().unwrap();
        let (path, draft) = (temporary.path().join("Weekly.txt"), temporary.path().join("draft.json"));
        let before = "Meeting on 2026-03-02 at 10:00, in Persian\n\n[10:00:01] Sara: Hi\n[10:00:02] Speaker 2: Hi";
        std::fs::write(&path, before).unwrap();
        let clock = LocalTime { year: 2026, month: 3, day: 9, hour: 10, minute: 0, second: 0 };
        let begin = || Page::go_on(&path, clock, "English", &draft).unwrap();
        assert_eq!(begin().finish(), End::Silent);
        assert_eq!((std::fs::read_to_string(&path).unwrap().as_str(), draft.exists()), (before, false), "nobody spoke");

        let mut page = begin();
        page.knows_voices = true;
        page.write(vec![by(0, 0.8, phrase(1.0, "Well."))], &|_| {});
        page.write(vec![by(0, 3.0, phrase(2.0, "Hello again.")), (Me, phrase(6.0, "Hello."))], &|_| {});
        let new = "[10:00:02] Speaker 3: Hello again.\n[10:00:06] Me: Hello.\n";
        let text = |first: &str| format!("{before}\n\nContinued on 2026-03-09 at 10:00, in English\n\n[10:00:01] {first}: Well.\n{new}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text("Others"));
        assert_eq!(page.finish(), End::Saved(path.clone()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text("Speaker 3"), "corrected, and the rest as it was");
        assert!(Page::go_on(&temporary.path().join("gone.txt"), clock, "English", &draft).is_err());
    }

    /// As if the app were gone at once.
    #[test]
    fn a_crash_in_a_meeting_loses_no_words() {
        let temporary = tempfile::tempdir().unwrap();
        let mut page = page(temporary.path());
        let draft = page.draft.clone();
        let told = std::cell::RefCell::new(vec![]);
        let report = |p| told.borrow_mut().push(p);
        page.write(vec![(Me, phrase(1.0, "Shall we start?"))], &report);
        page.hear(vec![(Others, said(2.0, "Yes, let us")), (Me, said(3.0, "Good"))], &report);
        page.keep_draft(true);
        let path = page.path.clone();
        // The user renames it meanwhile
        assert!(page.rename("").is_err());
        assert_eq!(page.rename("Weekly").unwrap(), temporary.path().join("Weekly.txt"));
        drop(page);
        assert_eq!(recover(&draft), Some(temporary.path().join("Weekly.txt")));
        let text = std::fs::read_to_string(temporary.path().join("Weekly.txt")).unwrap();
        assert!(text.ends_with("[23:59:51] Me: Shall we start?\n[23:59:52] Others: Yes, let us\n[23:59:53] Me: Good\n"), "{text}");
        assert!(!path.exists() && !draft.exists());
        assert!(matches!(&told.borrow()[..], [Progress::Wrote(_), Progress::Hearing(two)] if two.len() == 2));
    }

    #[test]
    fn tells_what_is_being_said() {
        let mut t = Transcript::default();
        t.add(Me, vec![phrase(1.0, "Shall we start?")]);
        let open = [said(6.0, "Let me share my"), said(5.9, "Let me share my screen with")];
        let hearing: Vec<(Side, usize)> = t.hearing([&open[0], &open[1]]).into_iter().map(|(side, words)| (side, words.len())).collect();
        assert_eq!(hearing, [(Me, 3), (Others, 6)], "without what the microphone hears from the speakers");
        assert_eq!(t.waiting[Me as usize].len(), 1, "it still comes out when it is final");
        assert!(Transcript::default().hearing([&[], &[]]).is_empty());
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
            assert_eq!(page.finish(), End::Saved(path.clone()));
            let text = std::fs::read_to_string(&path).unwrap();
            if edited {
                assert_eq!(text, "My own text");
            } else {
                assert!(text.ends_with(&format!("[23:59:51] Speaker 1: Hello.\n{rest}")), "{text}");
                let speakers = crate::transcripts::speakers(&parse(&text));
                let names: Vec<&str> = speakers.iter().map(|s| s.name.as_str()).collect();
                assert_eq!((names, speakers[0].said.as_str()), (vec!["Speaker 1", "Me", "Speaker 2"], "I am the first."));
            }
        }
    }

    #[test]
    fn people_keep_their_names_in_the_next_meetings() {
        let temporary = tempfile::tempdir().unwrap();
        let people = People::open(temporary.path().join("voices.json"), true);
        let draft = temporary.path().join("draft.json");
        let clock = LocalTime { year: 2026, month: 3, day: 9, hour: 10, minute: 0, second: 0 };
        let meet = |onto: Option<&Path>, said: Vec<Phrase>| {
            let page = match onto {
                Some(path) => Page::go_on(path, clock, "English", &draft),
                None => Page::new(temporary.path(), clock, "English", &draft),
            };
            let mut page = Page { people: people.clone(), known: people.known(onto), knows_voices: true, ..page.unwrap() };
            for phrase in said {
                page.write(vec![(Others, phrase)], &|_| {});
            }
            let names = |path: &Path| crate::transcripts::read(path).unwrap().into_iter().map(|l| l.name).filter(|n| !n.is_empty()).collect::<Vec<_>>();
            let live = names(&page.path);
            let End::Saved(path) = page.finish() else { panic!("not saved") };
            let end = names(&path);
            (path, live, end)
        };
        let says = |person: usize, start: f32, seconds: f32| by(person, seconds, phrase(start, "Hello.")).1;

        let (first, ..) =
            meet(None, vec![says(1, 1.0, 9.0), says(2, 11.0, 9.0), says(3, 21.0, 9.0), says(1, 31.0, 9.0), says(2, 41.0, 9.0), says(3, 51.0, 9.0)]);
        assert_eq!(people.named(&first, &[("Speaker 2".into(), "Sara".into())]), ["Sara"]);

        // Another meeting: a stranger, then Sara, who says little at first
        let (_, live, end) =
            meet(None, vec![says(5, 1.0, 9.0), says(2, 11.0, 1.5), says(2, 21.0, 9.0), says(6, 31.0, 9.0), says(2, 41.0, 9.0), says(1, 51.0, 9.0)]);
        assert_eq!(live, ["Speaker 1", "Speaker 2", "Sara", "Speaker 3", "Sara", "Speaker 4"]);
        assert_eq!(end, ["Speaker 1", "Sara", "Sara", "Speaker 2", "Sara", "Speaker 3"], "who was known all along has no number");

        // The first one goes on: here it also knows who has no name
        crate::transcripts::name_speakers(&first, &[("Speaker 2".into(), "Sara".into())]).unwrap();
        let (_, _, end) =
            meet(Some(&first), vec![says(3, 1.0, 9.0), says(7, 11.0, 9.0), says(2, 21.0, 9.0), says(3, 31.0, 9.0), says(7, 41.0, 9.0), says(2, 51.0, 9.0)]);
        assert_eq!(end[6..], ["Speaker 3", "Speaker 4", "Sara", "Speaker 3", "Speaker 4", "Sara"]);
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
    fn the_text_of_a_recording_has_its_name_and_times() {
        let temporary = tempfile::tempdir().unwrap();
        let plan = plan(temporary.path(), temporary.path().join("meetings"));
        let clock = LocalTime { year: 2026, month: 3, day: 9, hour: 10, minute: 2, second: 14 };
        for name in ["Call: Sara?", "Call: Sara? (2)"] {
            let mut page = Page::import(&plan, clock, Path::new("/music/Call: Sara?.m4a")).unwrap();
            page.write(vec![(Others, phrase(3725.4, "Hello."))], &|_| {});
            let End::Saved(path) = page.finish() else { panic!("not saved") };
            assert_eq!(path, plan.folder.join(format!("{}.txt", name.replace(": ", ". ").replace('?', ""))));
            let text = std::fs::read_to_string(&path).unwrap();
            assert_eq!(text, "Recording imported on 2026-03-09 at 10:02, in English, from Call: Sara?.m4a\n\n[01:02:05] Others: Hello.\n");
        }
        let all = crate::transcripts::list(&plan.folder);
        assert_eq!(all.iter().map(|m| m.latest.as_str()).collect::<Vec<_>>(), ["2026-03-09 10:02"; 2]);
    }

    /// Without any models.
    fn plan(temporary: &Path, folder: PathBuf) -> Plan {
        let nowhere = || temporary.join("nothing");
        Plan {
            sources: [Source::Recording(nowhere()), Source::Recording(nowhere())],
            voice: crate::voices::Language::new("en", "").voice().unwrap(),
            model: nowhere(),
            detector: nowhere(),
            voices: None,
            folder,
            onto: None,
            draft: temporary.join("draft.json"),
            people: People::default(),
        }
    }

    #[test]
    fn hurries_only_when_it_is_behind() {
        assert_eq!([0.0, 0.3, 1.5, 60.0].map(slowness), [1.0, 1.0, 2.0, 4.0]);
    }

    #[test]
    fn a_meeting_that_can_not_begin_says_why() {
        let temporary = tempfile::tempdir().unwrap();
        let nowhere = || temporary.path().join("nothing");
        let plan = |folder: PathBuf| plan(temporary.path(), folder);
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
        let import = |recording: PathBuf| {
            let (send, receive) = channel();
            let _meeting = Meeting::import(plan(folder.clone()), recording, move |p| drop(send.send(p)));
            receive.iter().collect::<Vec<_>>()
        };
        assert!(matches!(import(nowhere())[..], [Progress::Ended(End::Unreadable(_))]));
        let file = temporary.path().join("a file");
        std::fs::write(&file, "").unwrap();
        assert!(matches!(run(plan(file)), End::Disk(_)));
    }
}
