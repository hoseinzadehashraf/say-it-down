//! Draws every state of the button, the settings and a meeting, light and dark, into one picture:
//! cargo run --example preview -- preview.png

use say_it_down::controller::{Icon, View};
use say_it_down::ui::{FloatingButton, MeetingItem, MeetingsWindow, Palette, SettingsWindow, TextRow, Theme, show};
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
        View { listening: true, action: "Open", ..view(Icon::Stop, "EN", "Writing, 12:34", "Speaker 1: Shall we start with the budget?") },
        View { progress: Some(0.4), action: "Cancel", ..view(Icon::Download, "FA", "Preparing the meeting", "Downloading, 24 of 61 MB") },
        View { action: "Open", ..view(Icon::Check, "EN", "The meeting is saved", "2026-03-09 10.02 meeting") },
        View { progress: Some(0.62), ..view(Icon::Download, "FA", "Persian isn't downloaded yet", "Downloading, 21 of 34 MB") },
        View { problem: true, action: "Retry", ..view(Icon::Alert, "FA", "Couldn't download Persian", "Check your internet connection") },
        View { problem: true, action: "Settings", ..view(Icon::Alert, "EN", "Can't use the microphone", "Is it connected and allowed?") },
        View { action: "Restart", ..view(Icon::Check, "EN", "Say It Down 0.3.0 is ready", "It is used from the next start") },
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
    settings.set_can_update(true);
    settings.set_updates_silently(true);
    settings.set_keep_updated(true);
    settings.set_has_meetings(true);
    settings.set_remember_voices(true);
    settings.set_people(ModelRc::new(VecModel::from_iter(["Sara".into(), "Tom".into()])));
    settings.set_version(env!("CARGO_PKG_VERSION").into());
    settings.show().unwrap();
    let meeting = MeetingsWindow::new().unwrap();
    let item = |name: &str, detail: &str, live| MeetingItem { name: name.into(), detail: detail.into(), live };
    let meetings = [
        item("Budget", "2026-03-09 10:02 · Me, Speaker 1", true),
        item("Weekly", "2026-03-06 09:00 · Me, Sara, Tom", false),
        item("2026-03-02 14.30 meeting", "2026-03-02 14:30 · Sara, Me", false),
    ];
    meeting.set_meetings(ModelRc::new(VecModel::from_iter(meetings)));
    meeting.set_chosen(0);
    meeting.set_in_meeting(true);
    meeting.set_status("Writing, 12:34".into());
    let row = |time: &str, name: &str, text: &str| TextRow { time: time.into(), name: name.into(), text: text.into(), ..TextRow::default() };
    let said = |time: &str, name: &str, text: &str, translation: &str| TextRow { translation: translation.into(), ..row(time, name, text) };
    let rows = [
        TextRow { heading: true, ..row("", "", "Meeting on 2026-03-09 at 10:02, in English") },
        said("10:02:14", "Me", "Shall we start? I have three things for today.", "Fangen wir an? Ich habe heute drei Punkte."),
        said(
            "10:02:19",
            "Speaker 1",
            "Yes. Let me share my screen, so that you can all see the budget.",
            "Ja. Ich teile meinen Bildschirm, damit ihr alle das Budget seht.",
        ),
        said("10:02:27", "", "Here it is.", "Hier ist es."),
        TextRow { hearing: true, ..said("10:02:31", "Me", "Thank you. The first thing is", "Danke. Das Erste ist") },
    ];
    meeting.set_rows(ModelRc::new(VecModel::from_iter(rows)));
    (meeting.set_name("Budget".into()), meeting.set_new_name("Budget".into()));
    (meeting.set_has_text(true), meeting.set_is_live(true));
    meeting.set_translate_languages(ModelRc::new(VecModel::from_iter(["German".into()])));
    meeting.set_translate_status("The text is sent to api.openai.com".into());
    meeting.set_translating(true);
    meeting.set_translation_in_export(true);
    meeting.window().set_size(slint::LogicalSize::new(1240.0, 440.0));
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
