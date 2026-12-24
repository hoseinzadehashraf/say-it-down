//! Reads the sound of a file, such as a voice message or what a meeting app has saved, piece by piece: an hour of it would
//! not fit well in memory.

use crate::audio::Resampler;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::OnceLock;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Tier;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// The ends of the names of files that can be read. Videos are read for their sound.
pub const KINDS: [&str; 18] =
    ["mp3", "m4a", "m4b", "aac", "mp4", "mov", "wav", "ogg", "oga", "opus", "flac", "webm", "mkv", "mka", "aif", "aiff", "caf", "m4v"];

pub struct Recording {
    file: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    /// And the rate it is for, which can change on the way.
    resampler: (u32, Resampler),
    /// In seconds, if the file says it.
    pub length: Option<f32>,
    /// Of all channels, one after the other.
    samples: Vec<f32>,
}

impl Recording {
    pub fn open(path: &Path) -> Result<Recording, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut hint = Hint::new();
        if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(extension);
        }
        let stream = MediaSourceStream::new(Box::new(file), Default::default());
        let file = symphonia::default::get_probe().probe(&hint, stream, FormatOptions::default(), MetadataOptions::default()).map_err(|e| e.to_string())?;
        let (track, decoder) = decoder_for(&*file)?;
        let length = file.tracks().iter().find(|t| t.id == track).and_then(|t| Some(t.time_base?.calc_duration(t.duration?)?.as_secs_f64() as f32));
        Ok(Recording { file, decoder, track, resampler: (0, Resampler::new(1)), length: length.filter(|l| *l > 0.0), samples: vec![] })
    }

    /// The next 16 kHz mono sound, or None at the end. A damaged piece is left out; an error is the end of what can be read.
    pub fn read(&mut self) -> Result<Option<Vec<f32>>, String> {
        loop {
            let packet = match self.file.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => return Ok(None),
                // Another recording follows in the same file
                Err(Error::ResetRequired) => {
                    (self.track, self.decoder) = decoder_for(&*self.file)?;
                    continue;
                }
                // Browsers write files that don't say where they end
                Err(Error::IoError(e)) if e.kind() == ErrorKind::UnexpectedEof && self.length.is_none() => return Ok(None),
                Err(e) => return Err(e.to_string()),
            };
            if packet.track_id != self.track {
                continue;
            }
            let sound = match self.decoder.decode(&packet) {
                Ok(sound) => sound,
                Err(Error::DecodeError(_) | Error::IoError(_)) => continue,
                Err(e) => return Err(e.to_string()),
            };
            let (rate, channels) = (sound.spec().rate(), sound.spec().channels().count());
            if rate == 0 || channels == 0 || sound.frames() == 0 {
                continue;
            }
            sound.copy_to_vec_interleaved(&mut self.samples);
            let mono: Vec<f32> = self.samples.chunks_exact(channels).map(|all| all.iter().sum::<f32>() / channels as f32).collect();
            if self.resampler.0 != rate {
                self.resampler = (rate, Resampler::new(rate));
            }
            let mut out = Vec::with_capacity(mono.len());
            self.resampler.1.push(&mono, &mut out);
            return Ok(Some(out));
        }
    }
}

fn decoder_for(file: &dyn FormatReader) -> Result<(u32, Box<dyn AudioDecoder>), String> {
    static CODECS: OnceLock<CodecRegistry> = OnceLock::new();
    let codecs = CODECS.get_or_init(|| {
        let mut codecs = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut codecs);
        codecs.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
        codecs
    });
    let track = file.default_track(TrackType::Audio).ok_or("there is no sound in it")?;
    let codec = track.codec_params.as_ref().and_then(|codec| codec.audio()).ok_or("the kind of sound in it is not known")?;
    Ok((track.id, codecs.make_audio_decoder(codec, &AudioDecoderOptions::default()).map_err(|e| e.to_string())?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::speech::SAMPLE_RATE;

    /// A .wav of 16 bits, with a tone that is only in the first channel.
    fn wav(rate: u32, channels: u16, seconds: u32) -> Vec<u8> {
        let sound = (0..rate * seconds).flat_map(|i| {
            let tone = (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin();
            (0..channels).map(move |channel| if channel == 0 { (tone * 16384.0) as i16 } else { 0 })
        });
        let sound: Vec<u8> = sound.flat_map(i16::to_le_bytes).collect();
        let size = 2 * channels;
        let mut file = [b"RIFF", &(36 + sound.len() as u32).to_le_bytes()[..], b"WAVEfmt ", &16u32.to_le_bytes(), &1u16.to_le_bytes()].concat();
        file.extend(
            [&channels.to_le_bytes()[..], &rate.to_le_bytes(), &(rate * size as u32).to_le_bytes(), &size.to_le_bytes(), &16u16.to_le_bytes()].concat(),
        );
        file.extend([b"data", &(sound.len() as u32).to_le_bytes()[..], &sound].concat());
        file
    }

    #[test]
    fn reads_any_rate_and_all_channels() {
        let folder = tempfile::tempdir().unwrap();
        for (rate, channels) in [(16_000, 1), (44_100, 2), (48_000, 2), (8000, 1)] {
            let path = folder.path().join("a.wav");
            std::fs::write(&path, wav(rate, channels, 2)).unwrap();
            let mut recording = Recording::open(&path).unwrap();
            assert_eq!(recording.length, Some(2.0));
            let mut sound = vec![];
            while let Some(more) = recording.read().unwrap() {
                sound.extend(more);
            }
            assert!((sound.len() as i32 - 2 * SAMPLE_RATE as i32).abs() < 100, "{rate}: {}", sound.len());
            let middle = &sound[8000..24_000];
            let power = middle.iter().map(|s| s * s).sum::<f32>() / middle.len() as f32;
            let expected = 0.125 / (channels as f32).powi(2);
            assert!((power / expected - 1.0).abs() < 0.03, "{rate}: {power}, not {expected}");
        }
    }

    #[test]
    fn tells_a_recording_that_is_cut_off() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.wav");
        let whole = wav(16_000, 1, 4);
        std::fs::write(&path, &whole[..whole.len() / 2]).unwrap();
        let mut recording = Recording::open(&path).unwrap();
        let mut seconds = 0.0;
        let end = loop {
            match recording.read() {
                Ok(Some(sound)) => seconds += sound.len() as f32 / SAMPLE_RATE as f32,
                end => break end,
            }
        };
        assert!(end.is_err() && (1.5..=2.0).contains(&seconds), "{end:?} after {seconds}");
    }

    #[test]
    fn says_why_it_can_not_read_a_file() {
        let folder = tempfile::tempdir().unwrap();
        for (name, content) in [("a.mp3", vec![]), ("b.txt", b"Not a recording at all. ".repeat(500)), ("c.wav", wav(16_000, 1, 1)[..20].to_vec())] {
            let path = folder.path().join(name);
            std::fs::write(&path, content).unwrap();
            assert!(!Recording::open(&path).err().unwrap().is_empty(), "{name}");
        }
        assert!(Recording::open(&folder.path().join("none.mp3")).is_err());
    }
}
