//! Draws every state of the button and the settings, light and dark, into one picture:
//! cargo run --example preview -- preview.png

use say_it_down::controller::{Icon, View};
use say_it_down::ui::{FloatingButton, SettingsWindow, Theme, show};
use slint::{ComponentHandle, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode};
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
    settings.set_version(env!("CARGO_PKG_VERSION").into());
    settings.show().unwrap();

    let views = views();
    let pictures = Rc::new(RefCell::new(Vec::<SharedPixelBuffer<Rgba8Pixel>>::new()));
    let step = std::cell::Cell::new(0);
    let timer = Timer::default();
    let taken = pictures.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        // Every state has half a second to settle
        let i = step.replace(step.get() + 1);
        if i > 0 {
            let settings_turn = i % (views.len() + 1) == 0;
            taken.borrow_mut().push(if settings_turn { settings.window() } else { button.window() }.take_snapshot().unwrap());
        }
        if i == 2 * (views.len() + 1) {
            let _ = slint::quit_event_loop();
            return;
        }
        button.global::<Theme>().set_dark(i > views.len());
        settings.global::<Theme>().set_dark(i > views.len());
        if let Some(view) = views.get(i % (views.len() + 1)) {
            show(&button, view);
            button.set_level(0.6);
        }
    });
    slint::run_event_loop_until_quit().unwrap();

    // Light on the left, dark on the right, over what could be a desktop
    let pictures = pictures.borrow();
    let half = pictures.len() / 2;
    let column = pictures[0].width() / 2 + 60;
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
