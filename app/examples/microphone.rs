//! Tries the microphone for two seconds and says what it gives. Nothing is kept.
//! `raw` shows what the audio library reports, without our own code in between.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use say_it_down::audio::{Microphone, Sound, loudness};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

fn main() {
    let device = cpal::default_host().default_input_device().expect("a microphone");
    let config = device.default_input_config().expect("its format");
    println!("{device} | {config:?}");
    let start = Instant::now();
    if std::env::args().any(|a| a == "raw") {
        let report = move |e: cpal::Error| println!("{:?} reports {:?}: {e}", start.elapsed(), e.kind());
        let mut first = true;
        let data = move |data: &cpal::Data, _: &cpal::InputCallbackInfo| {
            if std::mem::take(&mut first) {
                println!("{:?} first sound, {} samples", start.elapsed(), data.len());
            }
        };
        let stream = device.build_input_stream_raw(config.clone().into(), config.sample_format(), data, report, None).expect("a stream");
        stream.play().expect("playing");
        std::thread::sleep(Duration::from_secs(2));
        return;
    }
    let (send, receive) = channel();
    let mut microphone = Microphone::new(None, move |sound| drop(send.send(sound)));
    microphone.start();
    let (mut samples, mut loudest) = (0, 0f32);
    loop {
        if start.elapsed() > Duration::from_secs(2) {
            microphone.stop();
        }
        match receive.recv_timeout(Duration::from_secs(3)) {
            Ok(Sound::Samples(s)) => (samples, loudest) = (samples + s.len(), loudest.max(loudness(&s))),
            Ok(Sound::Stopped(problem)) => return println!("{:?} stopped, problem: {problem:?}; {samples} samples, loudest {loudest:.2}", start.elapsed()),
            Err(_) => return println!("nothing for 3 seconds"),
        }
    }
}
