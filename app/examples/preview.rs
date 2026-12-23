//! Draws every state of the button, the settings and the names after a meeting, light and dark, into one picture:
//! cargo run --example preview -- preview.png

use say_it_down::controller::{Icon, View};
use say_it_down::ui::{FloatingButton, MeetingWindow, Palette, SettingsWindow, SpeakerRow, Theme, show};
use slint::language::ColorScheme;
use slint::{ComponentHandle, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

fn views() -> Vec<View> {
    let view = |icon, label: &str, title: &str, detail: &str| View {
        icon,
        label: label.into(),
        title: title.into(),
        detail: detail.into(),
        speech: String::new(),
        right_to_left: false,
        open: true,
        listening: false,
        problem: false,
        progress: None,
        action: "",
        purpose: "",
    };
    let recording = View { listening: true, ..view(Icon::Mic, "EN", "Recording…", "Speak English, let go to stop") };
    vec![
        View { open: false, ..view(Icon::Mic, "EN", "", "") },
        view(Icon::Mic, "EN", "English", "Hold Ctrl+Alt+Space to talk"),
        view(Icon::Mic, "EN", "One moment…", "The microphone is starting"),
        recording.clone(),
        View { speech: "The meeting starts at nine tomorrow morning. Please bring the report".into(), ..recording.clone() },
        View { speech: "سلام، این یک آزمایش است".into(), right_to_left: true, label: "FA".into(), ..recording },
        View { listening: true, ..view(Icon::Stop, "EN", "Recording…", "Speak English") },
        View { listening: true, ..view(Icon::Stop, "EN", "Writing the meeting, 12:34", "Speaker 1: Shall we start with the budget?") },
        View { progress: Some(0.4), action: "Cancel", ..view(Icon::Download, "FA", "Preparing the meeting", "Downloading, 24 of 61 MB") },
        View { action: "Open", ..view(Icon::Check, "EN", "The meeting is saved", "2026-03-09 10.02 meeting.txt") },
        View { progress: Some(0.62), ..view(Icon::Download, "FA", "Persian isn't downloaded yet", "Downloading, 21 of 34 MB") },
        View { problem: true, action: "Retry", ..view(Icon::Alert, "FA", "Couldn't download Persian", "Check your internet connection") },
        View { problem: true, action: "Settings", ..view(Icon::Alert, "EN", "Can't use the microphone", "Is it connected and allowed?") },
        view(Icon::MicOff, "CY", "Welsh isn't supported", "There is no speech model for it"),
    ]
}

fn main() {
    let path = std::env::args().nth(1).expect("the picture to write");
    slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).select().unwrap();
    let button = FloatingButton::new().unwrap();
    let settings = SettingsWindow::new().unwrap();
    button.set_placed(true);
    button.show().unwrap();
    settings.set_push_to_talk(true);
    settings.set_has_meetings(true);
    settings.set_version(env!("CARGO_PKG_VERSION").into());
    settings.show().unwrap();
    let meeting = MeetingWindow::new().unwrap();
    let speaker = |name: &str, said: &str, new: &str| SpeakerRow { name: name.into(), said: said.into(), new_name: new.into() };
    let speakers = [
        speaker("Me", "Shall we start? I have three things for today.", ""),
        speaker("Speaker 1", "Yes. Let me share my screen, so that you can all see the budget.", "Sara"),
        speaker("Speaker 2", "I looked at the numbers of last month.", ""),
    ];
    meeting.set_speakers(ModelRc::new(VecModel::from_iter(speakers)));
    meeting.set_file("2026-03-09 10.02 meeting.txt".into());
    meeting.show().unwrap();

    let views = views();
    let turns = views.len() + 2;
    let pictures = Rc::new(RefCell::new(Vec::<SharedPixelBuffer<Rgba8Pixel>>::new()));
    let step = std::cell::Cell::new(0);
    let timer = Timer::default();
    let taken = pictures.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        // Every state has half a second to settle
        let i = step.replace(step.get() + 1);
        if i > 0 {
            let window = match (i - 1) % turns {
                turn if turn < views.len() => button.window(),
                turn if turn == views.len() => settings.window(),
                _ => meeting.window(),
            };
            taken.borrow_mut().push(window.take_snapshot().unwrap());
        }
        if i == 2 * turns {
            let _ = slint::quit_event_loop();
            return;
        }
        let is_dark = i >= turns;
        let scheme = if is_dark { ColorScheme::Dark } else { ColorScheme::Light };
        button.global::<Theme>().set_dark(is_dark);
        settings.global::<Theme>().set_dark(is_dark);
        settings.global::<Palette>().set_color_scheme(scheme);
        meeting.global::<Theme>().set_dark(is_dark);
        meeting.global::<Palette>().set_color_scheme(scheme);
        if let Some(view) = views.get(i % turns) {
            show(&button, view);
            button.set_level(0.6);
        }
    });
    slint::run_event_loop_until_quit().unwrap();

    // Light on the left, dark on the right, over what could be a desktop
    let pictures = pictures.borrow();
    let half = pictures.len() / 2;
    let column = pictures.iter().map(|p| p.width()).max().unwrap() + 24;
    let height: u32 = pictures[..half].iter().map(|p| p.height()).sum();
    let mut out = vec![0u8; (2 * column * height * 3) as usize];
    for (side, back) in [(0, [205u8, 214, 224]), (1, [58, 66, 78])] {
        let mut top = 0;
        for picture in &pictures[side as usize * half..][..half] {
            for y in 0..picture.height() {
                for x in 0..column {
                    let pixel = picture.as_slice().get((y * picture.width() + x) as usize).filter(|_| x < picture.width());
                    let to = (((top + y) * 2 * column + side * column + x) * 3) as usize;
                    for c in 0..3 {
                        let (colour, alpha) = pixel.map_or((0, 0), |p| ([p.r, p.g, p.b][c] as u32, p.a as u32));
                        out[to + c] = ((colour * alpha + back[c] as u32 * (255 - alpha)) / 255) as u8;
                    }
                }
            }
            top += picture.height();
        }
    }
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut png = png::Encoder::new(file, 2 * column, height);
    png.set_color(png::ColorType::Rgb);
    png.write_header().unwrap().write_image_data(&out).unwrap();
}
