//! Voice prints: numbers that are alike for the same person, whatever they say. The model is WeSpeaker's ResNet34.

use rten::{Model, NodeId, RunOptions, ThreadPool};
use rten_tensor::NdTensor;
use rten_tensor::prelude::*;
use std::f32::consts::PI;
use std::path::Path;
use std::sync::Arc;

/// Of length 1, so that the product of two says how alike they are: 1 for the same.
pub type Print = Vec<f32>;

pub struct VoicePrinter {
    model: Model,
    input: NodeId,
    output: NodeId,
    threads: Arc<ThreadPool>,
    spectrum: Spectrum,
}

impl VoicePrinter {
    pub fn load(path: &Path) -> Result<VoicePrinter, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let model = Model::load(bytes).map_err(|e| e.to_string())?;
        let (Some(&input), Some(&output)) = (model.input_ids().first(), model.output_ids().first()) else {
            return Err("the voice model has no input or output".into());
        };
        // The recognition needs the other cores
        let printer = VoicePrinter { model, input, output, threads: Arc::new(ThreadPool::with_num_threads(2)), spectrum: Spectrum::new() };
        printer.print(&[0.0; SECOND]).ok_or("the voice model does not work")?;
        Ok(printer)
    }

    /// None if there is too little sound. 16 kHz mono; from about one second on it is reliable.
    pub fn print(&self, sound: &[f32]) -> Option<Print> {
        let (frames, mut features) = self.spectrum.features(sound);
        if frames < 20 {
            return None;
        }
        // Without what the microphone and the room add to all of it
        for bin in 0..BINS {
            let mean = (0..frames).map(|f| features[f * BINS + bin]).sum::<f32>() / frames as f32;
            (0..frames).for_each(|f| features[f * BINS + bin] -= mean);
        }
        let features = NdTensor::from_data([1, frames, BINS], features);
        let options = RunOptions::default().with_thread_pool(Some(self.threads.clone()));
        let [print] = self.model.run_n(vec![(self.input, features.into())], [self.output], Some(options)).ok()?;
        let print: NdTensor<f32, 2> = print.try_into().ok()?;
        let mut print = print.to_vec();
        normalise(&mut print).then_some(print)
    }
}

/// False if there is no direction in it.
pub fn normalise(print: &mut [f32]) -> bool {
    let length = print.iter().map(|x| x * x).sum::<f32>().sqrt();
    print.iter_mut().for_each(|x| *x /= length);
    length.is_finite() && length > 1e-6
}

pub fn likeness(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

const SECOND: usize = 16_000;
const BINS: usize = 80;
const FRAME: usize = 400;
const STEP: usize = 160;
const SIZE: usize = 512;

/// The log-mel features of Kaldi, as the model was trained on: 25 ms Hamming windows every 10 ms, 20 to 8000 Hz.
struct Spectrum {
    window: Vec<f32>,
    /// For each bin, the first line of the spectrum and the weights from there.
    bins: Vec<(usize, Vec<f32>)>,
    turns: Vec<(f32, f32)>,
}

impl Spectrum {
    fn new() -> Spectrum {
        let mel = |hertz: f32| 1127.0 * (1.0 + hertz / 700.0).ln();
        let (low, high) = (mel(20.0), mel(8000.0));
        let width = (high - low) / (BINS + 1) as f32;
        let bin = |b: usize| {
            let left = low + b as f32 * width;
            let weight = |line: usize| {
                let at = (mel(line as f32 * SECOND as f32 / SIZE as f32) - left) / width;
                at.min(2.0 - at)
            };
            let first = (0..SIZE / 2).find(|&line| weight(line) > 0.0).unwrap_or(0);
            (first, (first..SIZE / 2).map(weight).take_while(|w| *w > 0.0).collect())
        };
        Spectrum {
            window: (0..FRAME).map(|i| 0.54 - 0.46 * (2.0 * PI * i as f32 / (FRAME - 1) as f32).cos()).collect(),
            bins: (0..BINS).map(bin).collect(),
            turns: (0..SIZE / 2).map(|i| (-2.0 * PI * i as f32 / SIZE as f32).sin_cos()).map(|(sin, cos)| (cos, sin)).collect(),
        }
    }

    /// How many frames, and `BINS` numbers for each.
    fn features(&self, sound: &[f32]) -> (usize, Vec<f32>) {
        let frames = if sound.len() < FRAME { 0 } else { (sound.len() - FRAME) / STEP + 1 };
        let mut features = Vec::with_capacity(frames * BINS);
        for f in 0..frames {
            let frame = &sound[f * STEP..][..FRAME];
            let mean = frame.iter().sum::<f32>() / FRAME as f32;
            let mut re = [0.0f32; SIZE];
            let mut im = [0.0f32; SIZE];
            for i in 0..FRAME {
                // The model knows samples of 16 bits, and higher tones made louder
                let before = frame[i.max(1) - 1];
                re[i] = ((frame[i] - mean) - 0.97 * (before - mean)) * 32768.0 * self.window[i];
            }
            self.transform(&mut re, &mut im);
            for (first, weights) in &self.bins {
                let power: f32 = weights.iter().enumerate().map(|(i, w)| w * (re[first + i].powi(2) + im[first + i].powi(2))).sum();
                features.push(power.max(f32::EPSILON).ln());
            }
        }
        (frames, features)
    }

    /// The Fourier transform, in place.
    fn transform(&self, re: &mut [f32; SIZE], im: &mut [f32; SIZE]) {
        for i in 0..SIZE {
            let j = i.reverse_bits() >> (usize::BITS - SIZE.trailing_zeros());
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut length = 2;
        while length <= SIZE {
            for start in (0..SIZE).step_by(length) {
                for k in 0..length / 2 {
                    let (cos, sin) = self.turns[k * SIZE / length];
                    let (a, b) = (start + k, start + k + length / 2);
                    let (r, i) = (re[b] * cos - im[b] * sin, re[b] * sin + im[b] * cos);
                    (re[b], im[b]) = (re[a] - r, im[a] - i);
                    (re[a], im[a]) = (re[a] + r, im[a] + i);
                }
            }
            length *= 2;
        }
    }
}
