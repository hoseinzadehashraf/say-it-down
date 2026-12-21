//! Types text into whatever has the keyboard, on its own thread, one character at a time and no faster than the system
//! and the app there take it. Text waits while a key such as Ctrl is held, which would turn it into shortcuts.

use crate::controller::Blocked;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub enum Sent {
    Done,
    /// Not now: try again in a moment.
    Later,
    Blocked(Blocked),
}

/// The system's way to type.
pub trait Keys {
    fn send(&mut self, character: &str) -> Sent;
    /// The text so far is complete.
    fn pause(&mut self) {}
}

pub struct Typist {
    texts: Mutex<Sender<String>>,
    state: Arc<State>,
}

#[derive(Default)]
struct State {
    waiting: AtomicUsize,
    /// 0 or 1 + the place in `REASONS`
    blocked: AtomicU8,
}

const REASONS: [Blocked; 2] = [Blocked::Administrator, Blocked::Permission];

impl Typist {
    pub fn new<K: Keys>(keys: impl FnOnce() -> K + Send + 'static) -> Typist {
        let (send, receive) = channel::<String>();
        let state = Arc::new(State::default());
        let shared = state.clone();
        let run = move || {
            let mut keys = keys();
            for text in receive {
                for character in characters(&text) {
                    loop {
                        let sent = keys.send(&character);
                        shared.blocked.store(if let Sent::Blocked(why) = sent { 1 + REASONS.iter().position(|r| *r == why).unwrap() as u8 } else { 0 }, SeqCst);
                        if let Sent::Done = sent {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
                keys.pause();
                shared.waiting.fetch_sub(1, SeqCst);
            }
        };
        std::thread::Builder::new().name("typist".into()).spawn(run).expect("a thread for typing");
        Typist { texts: Mutex::new(send), state }
    }

    pub fn type_text(&self, text: String) {
        self.state.waiting.fetch_add(1, SeqCst);
        let _ = self.texts.lock().unwrap().send(text);
    }

    pub fn is_typing(&self) -> bool {
        self.state.waiting.load(SeqCst) > 0
    }

    /// Why text is waiting, if it is and the user can do something about it.
    pub fn blocked(&self) -> Option<Blocked> {
        let blocked = self.state.blocked.load(SeqCst);
        (self.is_typing() && blocked > 0).then(|| REASONS[blocked as usize - 1])
    }
}

/// Line breaks and tabs would press Enter or move the focus: they become spaces.
fn characters(text: &str) -> impl Iterator<Item = String> {
    text.chars().map(|c| if c.is_control() { " ".to_string() } else { c.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_types_enter_or_tab_and_keeps_the_half_space_of_persian() {
        assert_eq!(characters("one\ntwo\tthree\r\nfour").collect::<String>(), "one two three  four");
        assert_eq!(characters("می\u{200C}شود").collect::<String>(), "می\u{200C}شود");
    }

    #[test]
    fn waits_until_text_can_be_typed() {
        struct Stubborn(Arc<Mutex<(u32, String)>>);
        impl Keys for Stubborn {
            fn send(&mut self, character: &str) -> Sent {
                let mut state = self.0.lock().unwrap();
                state.0 += 1;
                match state.0 {
                    1 => Sent::Later,
                    2 | 3 => Sent::Blocked(Blocked::Administrator),
                    _ => {
                        state.1 += character;
                        Sent::Done
                    }
                }
            }
        }
        let state = Arc::new(Mutex::new((0, String::new())));
        let keys = Stubborn(state.clone());
        let typist = Typist::new(move || keys);
        typist.type_text("سلام 😀".into());
        let mut was_blocked = false;
        while typist.is_typing() {
            was_blocked |= typist.blocked() == Some(Blocked::Administrator);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(was_blocked && typist.blocked().is_none());
        assert_eq!(state.lock().unwrap().1, "سلام 😀");
    }
}
