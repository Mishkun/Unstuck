use rune::{text, Color, El, TextStyle};
use std::cell::Cell;

/// Dark / light variants of a semantic colour. The root view updates the
/// current render thread's appearance from Rune on every view build.
#[derive(Clone, Copy)]
pub struct Tone(&'static str, &'static str);
thread_local! { static DARK: Cell<bool> = const { Cell::new(true) }; }
pub fn use_system_appearance(dark: bool) {
    DARK.set(dark);
}
pub fn is_dark() -> bool {
    DARK.get()
}

pub const READER_INSET: f32 = 16.;
pub const READER_RADIUS: f32 = 12.;

pub const BASE: Tone = Tone("#090A0C", "#F5F6F8");
pub const PANEL: Tone = Tone("#111216", "#FFFFFF");
pub const CARD: Tone = Tone("#15171C", "#F8F9FB");
pub const WELL: Tone = Tone("#0C0D10", "#FFFFFF");
pub const SELECTED: Tone = Tone("#1A1C22", "#E6E9F0");
pub const SEGMENT: Tone = Tone("#262932", "#FFFFFF");
pub const DISABLED: Tone = Tone("#1C1E24", "#EAECF0");
pub const HAIR: Tone = Tone("#1E2026", "#DCDDE3");
pub const LINE: Tone = Tone("#24272F", "#CACED7");
pub const TITLE: Tone = Tone("#EDEEF0", "#1A1D24");
pub const BODY: Tone = Tone("#C9CCD3", "#353943");
pub const SECONDARY: Tone = Tone("#A0A4AD", "#505562");
pub const META: Tone = Tone("#7F848E", "#5E6370");
pub const OFF: Tone = Tone("#5C616B", "#757A85");
pub const ACCENT: Tone = Tone("#8E97FF", "#454EBC");
pub const PRIMARY: Tone = Tone("#535BD6", "#5058CC");
pub const ON_PRIMARY: Tone = Tone("#EDEEF0", "#FFFFFF");
pub const SIGNAL: Tone = Tone("#F2B34A", "#835401");
pub const OK: Tone = Tone("#4CC38A", "#137344");
pub const DANGER: Tone = Tone("#FF6B6B", "#A82B35");
pub const TRACK: Tone = Tone("#14161B", "#E7E9ED");
pub const TRACK_BORDER: Tone = Tone("#1F2228", "#D1D5DD");
pub const WAIT_SELECTED: Tone = Tone("#3C3425", "#F4E0B8");
pub const WAIT_BASE: Tone = Tone("#2B2517", "#FAEDD6");
pub const POPOVER_BORDER: Tone = Tone("#2A2D35", "#C8CDD6");
pub const TASK_DONE: Tone = Tone("#3A3E48", "#727886");
pub const NEUTRAL_BADGE: Tone = Tone("#FFFFFF0F", "#151A250B");
pub const DECORATIVE: Tone = Tone("#7187A0", "#667990");
pub const CLEAR: Tone = Tone("#00000000", "#00000000");
pub const EASE_OUT: rune::Easing = rune::Easing::cubic(0.23, 1., 0.32, 1.);

pub fn paint(value: Tone) -> Color {
    rune::color::hex(if is_dark() { value.0 } else { value.1 })
        .expect("static Graphite palette color")
}

// Match the Return symbol in the Send shortcut, with the system font and size.
pub fn key_label(value: &str, color: Tone) -> El {
    if value.contains('↩') {
        text(value)
            .font(TextStyle::new(12.5, 500.).lh(16.))
            .color(paint(color))
    } else {
        mono(value, 11., color)
    }
}

pub fn mono(value: impl Into<String>, size: f32, color: Tone) -> El {
    text(value)
        .font(TextStyle::new(size, 400.).mono())
        .color(paint(color))
}

pub fn delivered_receipt(timestamp: Option<i64>) -> El {
    let Some(at) = timestamp.and_then(chrono::DateTime::from_timestamp_millis) else {
        return mono("Delivered", 11.5, META);
    };
    let local = at.with_timezone(&chrono::Local);
    mono(format!("Delivered · {}", local.format("%H:%M")), 11.5, META)
        .help(local.format("%F %T").to_string())
}
