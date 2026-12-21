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
    if std::env::args().any(|a| a == "times") {
        // Where the time goes: opened anew each time, then one that is kept but stopped in between
        let open = || {
            let start = Instant::now();
            let device = cpal::default_host().default_input_device().expect("a microphone");
            let config = device.default_input_config().expect("its format");
            let found = start.elapsed();
            let (send, sound) = channel();
            let data = move |_: &cpal::Data, _: &cpal::InputCallbackInfo| drop(send.send(Instant::now()));
            let stream = device.build_input_stream_raw(config.clone().into(), config.sample_format(), data, |_| {}, None).expect("a stream");
            println!("  found after {found:?}, opened after {:?}", start.elapsed());
            (stream, sound)
        };
        let listen = |stream: &cpal::Stream, sound: &std::sync::mpsc::Receiver<Instant>| {
            let start = Instant::now();
            stream.play().expect("playing");
            let first = sound.recv_timeout(Duration::from_secs(5)).expect("sound");
            println!("  first sound {:?} after it was started", first - start);
            std::thread::sleep(Duration::from_millis(500));
            stream.pause().expect("a pause");
            std::thread::sleep(Duration::from_millis(1500));
            let late = sound.try_iter().filter(|t| t.elapsed() < Duration::from_millis(1200)).count();
            println!("  sounds while stopped: {late}");
        };
        for i in 1..=3 {
            println!("anew {i}");
            let (stream, sound) = open();
            listen(&stream, &sound);
        }
        println!("kept");
        let (stream, sound) = open();
        (0..4).for_each(|_| listen(&stream, &sound));
        return;
    }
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
