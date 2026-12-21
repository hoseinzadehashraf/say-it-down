#![cfg_attr(windows, windows_subsystem = "windows")]

use say_it_down::{platform, ui};
use std::path::PathBuf;

fn main() {
    // For tests: speaks a 16 kHz mono float .wav, types only into the given process, and has settings of its own.
    // --test-recording <file.wav> <process id>
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let test = match &arguments[..] {
        [flag, wav, process] if flag == "--test-recording" => process.parse().ok().map(|p| (PathBuf::from(wav), p)),
        _ => None,
    };
    if test.is_none() && !platform::is_only_one() {
        return;
    }
    if let Err(e) = ui::run(test) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
