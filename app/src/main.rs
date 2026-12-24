#![cfg_attr(windows, windows_subsystem = "windows")]

use say_it_down::{platform, ui, updater};
use std::path::PathBuf;
use std::time::Duration;

fn main() {
    // For tests: speaks a 16 kHz mono float .wav, types only into the given process, and has settings of its own.
    // A second .wav is the others in a meeting.
    // --test-recording <file.wav> <process id> [<others.wav>]
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    // An update tries the new app with this before it replaces the old one
    if arguments == ["--version"] {
        return println!("{}", updater::VERSION);
    }
    let test = match &arguments[..] {
        [flag, wav, process, others @ ..] if flag == "--test-recording" && others.len() < 2 => {
            process.parse().ok().map(|only_into| ui::Test { recording: PathBuf::from(wav), only_into, others: others.first().map(PathBuf::from) })
        }
        _ => None,
    };
    if test.is_none() && !platform::is_only_one() {
        // After an update, the old one may still be closing
        let closes = || (0..100).any(|_| (std::thread::sleep(Duration::from_millis(100)), platform::is_only_one()).1);
        if arguments != [platform::RESTARTED] || !closes() {
            return;
        }
    }
    match ui::run(test) {
        Ok(None) => {}
        Ok(Some(program)) => {
            if let Err(e) = platform::restart(&program) {
                eprintln!("restart: {e}");
            }
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
