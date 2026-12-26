//! Draws every state of the button, the settings and the window with the meetings, light and dark, into one picture:
//! cargo run --example preview -- preview.png

use say_it_down::controller::{Icon, View};
use say_it_down::ui::{FloatingButton, MeetingItem, MeetingsWindow, PairRow, Palette, ServiceForm, SettingsWindow, SpeakerRow, TextRow, Theme, show};
use slint::language::ColorScheme;
use slint::{ComponentHandle, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

/// What all round buttons show, one state after the other.
fn views() -> Vec<Vec<View>> {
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
    let closed = |label: &str| View { open: false, ..view(Icon::Mic, label, "", "") };
    let stacks = vec![
        vec![closed("EN"), closed("FA→EN"), view(Icon::Mic, "EN→DE", "Speak English, type German", "Hold to talk")],
        vec![
            closed("EN"),
            View { listening: true, speech: "سلام، این یک آزمایش است".into(), right_to_left: true, ..view(Icon::Mic, "FA→EN", "", "") },
            View { progress: Some(0.62), ..view(Icon::Download, "DE→EN", "German isn't downloaded yet", "Downloading, 21 of 34 MB") },
        ],
        vec![closed("EN"), view(Icon::Mic, "FA→EN", "Translating…", "Into English")],
        vec![
            closed("EN"),
            View { problem: true, action: "Settings", ..view(Icon::Alert, "FA→EN", "Typed without translation", "api.openai.com doesn't accept the key") },
        ],
    ];
    let single = vec![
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
    ];
    single.into_iter().map(|view| vec![view]).chain(stacks).collect()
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
    settings.set_languages(ModelRc::new(VecModel::from_iter(["Persian".into(), "English".into(), "German".into()])));
    settings.set_pairs(ModelRc::new(VecModel::from_iter([PairRow { from: 0, to: 1 }, PairRow { from: 1, to: 2 }])));
    settings.set_to(-1);
    settings.set_service("api.openai.com".into());
    settings.global::<ServiceForm>().set_model("a-small-model".into());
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
    let row = |time: &str, name: &str, text: &str| TextRow {
        time: time.into(),
        name: name.into(),
        text: text.into(),
        tint: (name != "Me") as i32,
        ..TextRow::default()
    };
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
    let speaker = |name: &str, said: &str, tint| SpeakerRow { name: name.into(), said: said.into(), new_name: "".into(), tint };
    let speakers = [speaker("Me", "Shall we start? I have three things for today.", 0), speaker("Speaker 1", "Yes. Let me share my screen.", 1)];
    meeting.set_speakers(ModelRc::new(VecModel::from_iter(speakers)));
    meeting.set_languages(ModelRc::new(VecModel::from_iter(["Same as the keyboard".into()])));
    meeting.set_translate_languages(ModelRc::new(VecModel::from_iter(["German".into()])));
    meeting.set_translate_status("The text is sent to api.openai.com".into());
    meeting.global::<ServiceForm>().set_model("a-small-model".into());
    meeting.window().set_size(slint::LogicalSize::new(1240.0, 520.0));
    meeting.show().unwrap();

    // What the window with the meetings shows, one after the other
    let pages: [fn(&MeetingsWindow); 7] = [
        |w| {
            (w.set_has_text(true), w.set_is_live(true), w.set_in_meeting(true), w.set_translating(true));
            (w.set_chosen(0), w.set_status("Writing, 12:34".into()));
        },
        |w| (w.set_has_text(false), w.set_in_meeting(false), w.set_translating(false), w.set_chosen(-1)).0,
        |w| {
            (w.set_is_import(true), w.set_in_meeting(true), w.set_status("Importing, 12:34 of 58:34".into()), w.set_progress(0.21));
            (w.set_has_text(true), w.set_is_live(false), w.set_chosen(1), w.set_message("The names are in the text.".into()));
        },
        |w| {
            (w.set_in_meeting(false), w.set_progress(-1.0), w.set_message("".into()), w.set_deleting(true), w.set_translating(true));
            (w.set_untranslated(12), w.set_translate_trouble(true), w.set_translate_status("api.openai.com doesn't accept the key".into()));
        },
        |w| {
            (w.set_deleting(false), w.set_exporting(true), w.set_untranslated(0), w.set_translate_trouble(false));
            (w.set_translate_status("The text is sent to api.openai.com".into()), w.set_translated_lines(120), w.set_lines_to_translate(340));
        },
        |w| (w.set_exporting(false), w.set_lines_to_translate(0), w.set_translating(false), w.set_naming(true)).0,
        |w| {
            (w.set_naming(false), w.set_translating(true), w.set_setting_up(true));
        },
    ];
    let views = views();
    let before = views.len() + 4;
    let turns = before + pages.len();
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
                turn if turn < before => settings.window(),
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
        let turn = i % turns;
        settings.set_showing_pairs(turn == views.len() + 1);
        settings.set_setting_up(turn == views.len() + 2);
        settings.set_showing_people(turn == views.len() + 3);
        if let Some(view) = views.get(turn) {
            show(&button, view);
            button.set_level(0.6);
        } else if turn >= before {
            meeting.set_setting_up(false);
            meeting.set_is_import(false);
            pages[turn - before](&meeting);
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
