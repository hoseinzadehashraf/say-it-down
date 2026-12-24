//! The microphone, what the speakers play, or a recording in their place.

use crate::speech::SAMPLE_RATE;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

/// Where sound comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Microphone,
    /// What the computer plays. Only where `platform::HEARS_SPEAKERS`. Windows gives nothing at all while nothing plays.
    Speakers,
    /// For tests: a 16 kHz mono float .wav, played in real time.
    Recording(PathBuf),
}

/// What a microphone reports, from its own thread.
pub enum Sound {
    /// 16 kHz mono.
    Samples(Vec<f32>),
    /// It has stopped, because it was told to or because of a problem. No samples come after.
    Stopped(Option<String>),
}

type Report = std::sync::Arc<dyn Fn(Sound) + Send + Sync>;

/// Starting returns at once; a problem is reported with `Sound::Stopped`.
pub struct Microphone {
    source: Source,
    report: Report,
    stop: Option<Sender<()>>,
}

impl Microphone {
    pub fn new(source: Source, report: impl Fn(Sound) + Send + Sync + 'static) -> Microphone {
        Microphone { source, report: std::sync::Arc::new(report), stop: None }
    }

    pub fn start(&mut self) {
        let (stop, stopped) = channel::<()>();
        self.stop = Some(stop);
        let (source, report) = (self.source.clone(), self.report.clone());
        let run = move || {
            let result = listen(&source, &|| {}, &|samples| report(Sound::Samples(samples)), &stopped);
            report(Sound::Stopped(result.err()));
        };
        std::thread::Builder::new().name("microphone".into()).spawn(run).expect("a thread for the microphone");
    }

    pub fn stop(&mut self) {
        self.stop = None; // the thread notices that its channel closed
    }
}

/// Gives 16 kHz mono sound until the other end of `stopped` is dropped, or the device fails. `opened` is called once the
/// device works, which with speakers can be long before the first sound.
pub fn listen(source: &Source, opened: &dyn Fn(), sound: &dyn Fn(Vec<f32>), stopped: &Receiver<()>) -> Result<(), String> {
    match source {
        Source::Recording(path) => play(path, opened, sound, stopped),
        Source::Microphone | Source::Speakers => record(*source == Source::Speakers, opened, sound, stopped),
    }
}

fn record(speakers: bool, opened: &dyn Fn(), sound: &dyn Fn(Vec<f32>), stopped: &Receiver<()>) -> Result<(), String> {
    let host = cpal::default_host();
    let (device, config) = if speakers {
        // Recording from an output device gives what it plays
        let device = host.default_output_device().ok_or("there are no speakers")?;
        let config = device.default_output_config();
        (device, config)
    } else {
        if crate::platform::is_microphone_refused() {
            return Err("the microphone is not allowed".into());
        }
        let device = host.default_input_device().ok_or("there is no microphone")?;
        let config = device.default_input_config();
        (device, config)
    };
    let config = config.map_err(|e| e.to_string())?;
    let (channels, rate) = (config.channels() as usize, config.sample_rate());
    let format = config.sample_format();
    let (send, receive) = channel::<Result<Vec<f32>, String>>();
    let failed = send.clone();
    let error = move |e: cpal::Error| {
        if !is_only_a_notice(e.kind()) {
            let _ = failed.send(Err(e.to_string()));
        }
    };

    macro_rules! open {
        ($sample:ty) => {
            device.build_input_stream(
                config.clone().into(),
                move |data: &[$sample], _: &cpal::InputCallbackInfo| {
                    let mono = data.chunks(channels).map(|frame| frame.iter().map(|s| cpal::Sample::to_float_sample(*s) as f32).sum::<f32>() / channels as f32);
                    let _ = send.send(Ok(mono.collect()));
                },
                error,
                None,
            )
        };
    }
    let stream = match format {
        cpal::SampleFormat::F32 => open!(f32),
        cpal::SampleFormat::I16 => open!(i16),
        cpal::SampleFormat::U16 => open!(u16),
        cpal::SampleFormat::I32 => open!(i32),
        cpal::SampleFormat::U8 => open!(u8),
        other => return Err(format!("unknown sample format {other}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    opened();

    let mut recording = Some(stream);
    let mut resampler = Resampler::new(rate);
    let mut chunk = Vec::new();
    const CHUNK: usize = SAMPLE_RATE as usize / 20;
    loop {
        match receive.recv_timeout(Duration::from_millis(20)) {
            Ok(Ok(samples)) => resampler.push(&samples, &mut chunk),
            Ok(Err(problem)) => return Err(problem),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err("the device went away".into()),
        }
        let ended = stopped.try_recv() == Err(std::sync::mpsc::TryRecvError::Disconnected);
        if ended {
            // What was said until now
            drop(recording.take());
            while let Ok(Ok(samples)) = receive.try_recv() {
                resampler.push(&samples, &mut chunk);
            }
        }
        if chunk.len() >= CHUNK || (ended && !chunk.is_empty()) {
            sound(std::mem::take(&mut chunk));
        }
        if ended {
            return Ok(());
        }
    }
}

/// The microphone goes on after these: a short gap in the sound, another microphone in its place, or no priority over
/// other programs.
fn is_only_a_notice(kind: cpal::ErrorKind) -> bool {
    use cpal::ErrorKind::*;
    matches!(kind, Xrun | DeviceChanged | RealtimeDenied)
}

fn play(path: &std::path::Path, opened: &dyn Fn(), sound: &dyn Fn(Vec<f32>), stopped: &Receiver<()>) -> Result<(), String> {
    let samples = read_wav(path)?;
    opened();
    let mut chunks = samples.chunks(SAMPLE_RATE as usize / 20);
    let start = std::time::Instant::now();
    for i in 1.. {
        // Silence after the end, as a microphone gives
        sound(chunks.next().map_or_else(|| vec![0.0; SAMPLE_RATE as usize / 20], <[f32]>::to_vec));
        let next = start + Duration::from_millis(50) * i;
        match stopped.recv_timeout(next.saturating_duration_since(std::time::Instant::now())) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => break,
        }
    }
    Ok(())
}

/// Reads a 16 kHz mono float .wav.
pub fn read_wav(path: &std::path::Path) -> Result<Vec<f32>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let data = bytes.windows(4).position(|w| w == b"data").ok_or("not a .wav file")?;
    Ok(bytes[data + 8..].chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect())
}

/// To 16 kHz, through a low-pass filter so that higher sounds do not fold back into the voice.
pub struct Resampler {
    /// Each output sample is `step / phases` samples after the one before: both without their common factor.
    step: usize,
    phases: usize,
    /// Place of the next output sample in `buffer`, counted in phases.
    at: usize,
    buffer: Vec<f32>,
    /// How many samples it needs on each side.
    reach: usize,
    /// For each phase, the weights of the samples around it. Worked out once, as that is most of the work.
    weights: Vec<f32>,
}

impl Resampler {
    /// Zero crossings of the filter on each side.
    const WIDTH: f64 = 12.0;

    pub fn new(rate: u32) -> Resampler {
        let common = greatest_common_divisor(rate, SAMPLE_RATE);
        let (step, phases) = ((rate / common) as usize, (SAMPLE_RATE / common) as usize);
        let cutoff = if rate > SAMPLE_RATE { 0.94 * SAMPLE_RATE as f64 / rate as f64 } else { 1.0 };
        let reach = (Self::WIDTH / cutoff).ceil() as usize;
        let weight = |phase: usize, i: usize| {
            let x = (i as f64 - reach as f64 - phase as f64 / phases as f64) * cutoff;
            if x.abs() >= Self::WIDTH {
                return 0.0;
            }
            let angle = std::f64::consts::PI * x;
            let sinc = if x == 0.0 { 1.0 } else { angle.sin() / angle };
            let window = 0.5 + 0.5 * (angle / Self::WIDTH).cos();
            (sinc * window * cutoff) as f32
        };
        let weights = if step == phases { vec![] } else { (0..phases).flat_map(|phase| (0..2 * reach + 2).map(move |i| weight(phase, i))).collect() };
        Resampler { step, phases, at: reach * phases, buffer: vec![0.0; reach], reach, weights }
    }

    pub fn push(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        if self.step == self.phases {
            out.extend_from_slice(samples);
            return;
        }
        self.buffer.extend_from_slice(samples);
        let size = 2 * self.reach + 2;
        while self.at / self.phases + self.reach + 1 < self.buffer.len() {
            let sound = &self.buffer[self.at / self.phases - self.reach..][..size];
            let weights = &self.weights[self.at % self.phases * size..][..size];
            out.push(sound.iter().zip(weights).map(|(s, w)| s * w).sum());
            self.at += self.step;
        }
        let used = (self.at / self.phases - self.reach).min(self.buffer.len());
        self.buffer.drain(..used);
        self.at -= used * self.phases;
    }
}

fn greatest_common_divisor(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { greatest_common_divisor(b, a % b) }
}

/// From 0 to 1. Speech is mostly between -50 and -15 dB.
pub fn loudness(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let power = samples.iter().map(|s| (*s as f64).powi(2)).sum::<f64>() / samples.len() as f64;
    ((10.0 * (power + 1e-10).log10() + 50.0) / 35.0).clamp(0.0, 1.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, hertz: f64) -> Vec<f32> {
        (0..rate).map(|i| (i as f64 * hertz * std::f64::consts::TAU / rate as f64).sin() as f32 * 0.5).collect()
    }

    fn resample(rate: u32, samples: &[f32]) -> Vec<f32> {
        let (mut resampler, mut out) = (Resampler::new(rate), vec![]);
        for chunk in samples.chunks(441) {
            resampler.push(chunk, &mut out);
        }
        out
    }

    fn power(samples: &[f32]) -> f32 {
        samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32
    }

    #[test]
    fn converts_microphone_rates_to_the_engine_s() {
        for rate in [8000, 16000, 44100, 48000, 96000] {
            let out = resample(rate, &tone(rate, 1000.0));
            assert!((15900..=16000).contains(&out.len()), "{rate}: {}", out.len());
            // The same tone, whatever its delay
            let expected = tone(16000, 1000.0);
            let middle = &out[1000..9000];
            let best =
                (0..32).map(|shift| middle.iter().zip(&expected[1000 + shift..]).map(|(a, b)| (a - b).powi(2)).sum::<f32>() / 8000.0).fold(f32::MAX, f32::min);
            assert!(best < 1e-3, "{rate}: {best}");
        }
    }

    #[test]
    fn removes_what_is_too_high_for_the_engine() {
        let out = resample(48000, &tone(48000, 11000.0));
        assert!(power(&out[1000..9000]) < 1e-5, "{}", power(&out[1000..9000]));
    }

    #[test]
    fn goes_on_after_a_notice_but_not_after_a_failure() {
        use cpal::ErrorKind::*;
        assert!([Xrun, DeviceChanged, RealtimeDenied].into_iter().all(is_only_a_notice));
        assert!(![DeviceNotAvailable, PermissionDenied, StreamInvalidated, BackendError].into_iter().any(is_only_a_notice));
    }

    #[test]
    fn measures_loudness() {
        assert_eq!(loudness(&[]), 0.0);
        assert_eq!(loudness(&[0.0; 100]), 0.0);
        assert_eq!(loudness(&[1.0; 100]), 1.0);
        assert!((0.3..0.7).contains(&loudness(&[0.03; 100])));
    }
}
