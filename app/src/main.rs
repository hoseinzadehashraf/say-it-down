#![cfg_attr(windows, windows_subsystem = "windows")]

use say_it_down::{platform, ui};
use std::path::PathBuf;

fn main() {
    // For tests: speaks a 16 kHz mono float .wav, types only into the given process, and has settings of its own.
    // A second .wav is the others in a meeting.
    // --test-recording <file.wav> <process id> [<others.wav>]
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let test = match &arguments[..] {
        [flag, wav, process, others @ ..] if flag == "--test-recording" && others.len() < 2 => {
            process.parse().ok().map(|only_into| ui::Test { recording: PathBuf::from(wav), only_into, others: others.first().map(PathBuf::from) })
        }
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
