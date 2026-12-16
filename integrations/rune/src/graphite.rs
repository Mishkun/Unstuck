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

pub const BASE: Tone = Tone("#0A0E0F", "#F8FBFA");
pub const PANEL: Tone = Tone("#111718", "#FFFFFF");
pub const CARD: Tone = Tone("#172021", "#F3F8F7");
pub const WELL: Tone = Tone("#0C1213", "#FFFFFF");
pub const SELECTED: Tone = Tone("#1B2B2B", "#E1EFED");
pub const SEGMENT: Tone = Tone("#20413C", "#D4EBE7");
pub const DISABLED: Tone = Tone("#233031", "#E5EEED");
pub const HAIR: Tone = Tone("#263031", "#CEDAD9");
pub const LINE: Tone = Tone("#38504F", "#B3C8C5");
pub const TITLE: Tone = Tone("#EDF5F5", "#142121");
pub const BODY: Tone = Tone("#D1E0DF", "#314241");
pub const SECONDARY: Tone = Tone("#AFC4C5", "#455C5C");
pub const META: Tone = Tone("#99ACAE", "#526465");
pub const OFF: Tone = Tone("#899E9E", "#596B6B");
pub const ACCENT: Tone = Tone("#74F6E3", "#006C61");
// Opaque, lower-chroma edges stay legible even at the low point of the glow.
pub const FOCUS: Tone = Tone("#66BAAD", "#237E74");
pub const FOCUS_WIDTH: f32 = 1.5;
pub const PRIMARY: Tone = Tone("#74F6E3", "#006C61");
pub const ON_PRIMARY: Tone = Tone("#052B26", "#FFFFFF");
pub const SIGNAL: Tone = Tone("#FFCA78", "#825100");
pub const OK: Tone = Tone("#7BE5AB", "#12683F");
pub const DANGER: Tone = Tone("#FF8F95", "#AE2437");
pub const TRACK: Tone = Tone("#101818", "#ECF3F2");
pub const WAIT_SELECTED: Tone = Tone("#3A3121", "#FAE9C7");
pub const WAIT_BASE: Tone = Tone("#251F15", "#FBF1DD");
pub const POPOVER_BORDER: Tone = Tone("#405453", "#AFC2C0");
pub const TASK_DONE: Tone = Tone("#688280", "#677F7C");
pub const NEUTRAL_BADGE: Tone = Tone("#E4FFFB14", "#10312B0F");
pub const DECORATIVE: Tone = Tone("#74F6E3", "#006C61");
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

pub fn matrix(size: f32, tracking: f32) -> TextStyle {
    TextStyle::new(size, 400.)
        .family(rune::Family::Named("Bitcount Grid Single"))
        .tracking(tracking)
        .lh(24.)
}

/// Fixed English group names only. User text stays in the system face.
pub fn section(
    title: &str,
    count: usize,
    tone: Tone,
    available: Option<f32>,
    count_key: Option<String>,
) -> El {
    // At 20 pt the fixed 600/1000 advance plus tracking is 13 pt.
    // Reserve room for three digits so 99 → 100 never changes the label.
    let digits = format!("{count:02}");
    let cells = (title.len() + digits.len().max(3)) as f32;
    let compact = available.is_some_and(|width| width < cells * 13. + 20.);
    let (size, spacing, gap) = if compact {
        (15., 0.5, 4.)
    } else {
        (20., 1., 8.)
    };
    let mut heading = rune::row()
        .center_y()
        .gap(gap)
        .instant_changes()
        .child(
            text(title.to_ascii_uppercase())
                .font(matrix(size, spacing))
                .color(paint(tone))
                .transition(rune::Transition::none()),
        )
        .child(
            rune::el()
                .grow(1.)
                .h(1.)
                .fill(paint(LINE))
                .a11y_hidden()
                .transition(rune::Transition::none()),
        );
    if count > 0 {
        // Keep the visual padding out of the accessible name.
        let mut number = rune::row()
            .role("img")
            .label(count.to_string())
            .w((size * 0.6 + spacing) * digits.len() as f32)
            .h(24.)
            .center()
            .instant_changes()
            .child(
                text(digits)
                    .font(matrix(size, spacing))
                    .color(paint(tone))
                    .a11y_hidden(),
            );
        if let Some(key) = count_key {
            number = number.key(key);
        }
        heading = heading.child(number.transition(rune::Transition::none()));
    }
    heading
}

pub fn caption(value: impl Into<String>, tone: Tone) -> El {
    text(value)
        .font(TextStyle::new(11., 600.).mono().tracking(0.7))
        .color(paint(tone))
}

pub fn delivered_receipt(timestamp: Option<i64>) -> El {
    let Some(at) = timestamp.and_then(chrono::DateTime::from_timestamp_millis) else {
        return mono("Delivered", 11.5, META);
    };
    let local = at.with_timezone(&chrono::Local);
    mono(format!("Delivered · {}", local.format("%H:%M")), 11.5, META)
        .help(local.format("%F %T").to_string())
}

/// Translate only system fields. Never rewrite routing IDs or authored text.
pub fn system_copy(value: &str) -> String {
    match value {
        "captain" | "Captain" | "Капитан" => "Stream",
        "Area captain" | "Капитан области" => "Platform",
        "starpom" | "First mate" | "First Mate" | "Старпом" => "Team Lead",
        "adjutant" | "Adjutant" | "Адъютант" => "Enablement",
        "No verified captain to write to" => "No verified Stream for this project",
        "The project captain could not be verified."
        | "The remote captain’s membership in this project could not be verified."
        | "A linked session could not be found on any configured host; the captain could not be verified."
        | "The project captain could not be verified. Refresh Tasks before sending."
        | "The remote captain’s membership in this project could not be verified. Refresh Tasks before sending."
        | "A linked session could not be found on any configured host; the captain could not be verified. Refresh Tasks before sending."
        | "This project no longer has a linked root captain; refresh Tasks" =>
            "Couldn’t verify Stream. Refresh the project before sending.",
        "This project has multiple eligible captains; refresh Tasks" =>
            "More than one Stream is linked. Choose a session in the project.",
        "The project captain changed; refresh Tasks before sending" =>
            "Stream changed. Refresh the project before sending.",
        "An active project is required for a captain follow-up" => "Resume the project to message Stream.",
        "Ask the captain" => "Ask Stream",
        _ => {
            for (prefix, role) in [
                ("captain-", "Stream"), ("adjutant-", "Enablement"),
                ("starpom-", "Team Lead"), ("first-mate-", "Team Lead"),
            ] {
                if let Some(suffix) = value.strip_prefix(prefix)
                    && !suffix.is_empty()
                    && suffix.chars().all(|c| c.is_alphanumeric() || c == '-')
                {
                    return format!("{role} · {suffix}");
                }
            }
            value
        }
    }.into()
}

pub fn session_title(value: &str) -> String {
    let Some((prefix, title)) = value
        .split_once(": ")
        .filter(|(_, title)| !title.is_empty())
    else {
        return value.into();
    };
    let role = match prefix {
        "Капитан области" | "Area captain" => "Platform",
        "Капитан Opus" => "Stream · Opus",
        "Капитан Astra" => "Stream · Astra",
        "Капитан Fable" => "Stream · Fable",
        "Капитан" | "Captain" => "Stream",
        "Старпом" | "First Mate" | "First mate" => "Team Lead",
        "Адъютант" | "Adjutant" => "Enablement",
        _ => return value.into(),
    };
    format!("{role}: {title}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_copy_is_limited_to_system_fields_and_known_session_prefixes() {
        assert_eq!(session_title("Капитан области: CI"), "Platform: CI");
        assert_eq!(session_title("First Mate: Build"), "Team Lead: Build");
        assert_eq!(session_title("Адъютант: Почта"), "Enablement: Почта");
        assert_eq!(session_title("Капитан Astra: App"), "Stream · Astra: App");
        assert_eq!(system_copy("captain-opus"), "Stream · opus");
        for title in [
            "Choose a captain",
            "Captain: ",
            "My Captain: Build",
            "captain-v2 notes",
        ] {
            assert_eq!(session_title(title), title);
            assert_eq!(system_copy(title), title);
        }
    }
}
