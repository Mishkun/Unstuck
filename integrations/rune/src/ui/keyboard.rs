use super::*;
use rune::{Key, KeyEvent, Tx};

pub(super) type Hint = (&'static str, &'static str);
const GLOBAL: &[Hint] = &[
    ("1/2/3", "Inbox / Projects / Sessions"),
    ("⌘1/⌘2/⌘3", "Inbox / Projects / Sessions while editing"),
    ("r", "Refresh"),
    ("Tab/⇧Tab", "Next / previous control"),
    ("↩", "Activate control"),
    ("⌘↩", "Send if ready"),
    ("PgUp/PgDn", "Scroll"),
    ("?/F1", "Keyboard shortcuts"),
    ("⌘W/⌘Q", "Close / quit"),
];
const LEADER: &[Hint] = &[
    ("1/2/3", "Inbox / Projects / Sessions"),
    (";", "Status menu · Rex"),
    ("r", "Reload"),
    ("?", "Keys"),
    ("Esc", "Cancel"),
];

fn reader_visible(s: &State, compact: bool) -> bool {
    !s.show_projects
        && !s.show_sessions
        && s.selected_row().is_some()
        && (!compact || s.compact_reader)
}

fn leader_hints(s: &State, compact: bool) -> Vec<Hint> {
    let mut hints = LEADER.to_vec();
    if s.show_projects {
        hints.extend([("t", "Tasks"), ("m", "Sessions")]);
    } else if !s.show_sessions {
        hints.extend([("X", "Hidden queue"), ("H", "Settled filter")]);
        if reader_visible(s, compact)
            && cards::key_hints(s)
                .iter()
                .any(|(key, _)| *key == "Ctrl-X w")
        {
            hints.push(("w", "Retry save"));
        }
    }
    hints
}

pub(super) fn screen_hints(s: &State, compact: bool) -> Vec<Hint> {
    if s.close_prompt {
        return vec![
            ("Esc", "Keep editing"),
            (
                "!",
                if s.quit_after_prompt {
                    "Focus quit without saving"
                } else {
                    "Focus close window"
                },
            ),
            ("↵", "Confirm focused choice"),
        ];
    }
    if s.snooze.is_some() {
        return vec![
            ("j/k", "Choose time"),
            ("g/G", "First / last"),
            ("↵", "Confirm snooze"),
            ("Esc", "Cancel"),
        ];
    }
    if s.leader {
        return leader_hints(s, compact);
    }
    if s.selecting_text {
        return vec![
            ("⇧ arrows", "Select text"),
            ("⌘A", "Select all"),
            ("⌘C", "Copy"),
            ("⇧F10", "Copy / quote menu"),
            ("Esc", "Exit selection"),
        ];
    }
    if !s.show_projects && !s.show_sessions && !s.hidden && approvals::selected(s) {
        let settled = s
            .selected
            .as_deref()
            .is_some_and(|id| s.approvals.receipt(id).is_some());
        let mut hints = if settled {
            vec![("j/k", "Move")]
        } else {
            match approvals::selected_mode(s) {
                approvals::Mode::Always => return vec![("↩", "Save and allow"), ("esc", "Cancel")],
                approvals::Mode::Reject => return vec![("↩", "Reject"), ("esc", "Cancel")],
                approvals::Mode::Rest => vec![
                    ("j/k", "Move"),
                    ("y", "Allow once"),
                    ("a", "Always allow"),
                    ("n", "Reject"),
                ],
            }
        };
        if sidekick::can_open(s) {
            hints.push(("o", "Open sidekick"));
        }
        if sidekick::visible(s) {
            hints.push(("⌘W", "Close sidekick"));
        }
        return hints;
    }
    if s.show_projects && projects::work::menu_open(s) {
        return projects::key_hints(s);
    }
    if s.editing {
        return vec![
            ("Esc", "Leave insert mode"),
            ("⌘↩", "Send if ready"),
            ("Tab", "Next field"),
        ];
    }
    if s.show_sessions {
        let mut hints = vec![("j/k", "Move"), ("l", "Open session"), ("X", "Toggle settled")];
        if !compact || s.sessions.reader {
            hints.extend([("i", "Write to session"), ("h / Esc", "Back to list")]);
        }
        return hints;
    }
    if s.show_projects {
        let mut hints = Vec::new();
        if let Some(hint) = projects::sidekick_open_hint(s) {
            hints.push(("o / ⌘]", hint));
        }
        if sidekick::visible(s) {
            hints.push(("⌘W", "Close sidekick"));
        }
        hints.extend(projects::key_hints(s));
        return hints;
    }
    let mut hints = if s.reading {
        vec![("j/k", "Scroll thread"), ("l", "Card controls")]
    } else {
        vec![("j/k", "Move"), ("l", "Enter reader")]
    };
    if reader_visible(s, compact) {
        hints.push(("h", "Back to queue"));
        for pair in cards::key_hints(s) {
            if !matches!(pair.0, "j/k" | "g/G" | "l" | "h") {
                hints.push(pair);
            }
        }
        if s.selected_row().and_then(local_project_path).is_some() {
            hints.push(("p", "Open project"));
        }
        hints.push(("V", "Select reader text"));
        if reader::has_history(s) {
            hints.push(("T", "Go to thread history"));
        }
    }
    if sidekick::can_open(s) {
        hints.push(("o", "Open sidekick"));
    }
    if sidekick::visible(s) {
        hints.push(("⌘W", "Close sidekick"));
    }
    if s.selected.is_some() {
        if s.hidden {
            hints.push(("b", "Restore"));
        } else {
            hints.extend([("z", "Snooze"), ("x", "Archive")]);
        }
    }
    hints.extend([
        ("g/G", "First / last"),
        ("X", "Hidden queue"),
        ("H", "Settled filter"),
    ]);
    // Surface the next meaningful action before secondary controls on narrow windows.
    hints.sort_by_key(|(key, _)| match *key {
        "w" | "b" | "I" | "=" => 0,
        "j/k" | "l" => 1,
        "a" | "c" => 1,
        "o" | "⌘W" => 2,
        "d" | "u" | "-" | "i" => 2,
        "z" | "x" | "h" => 3,
        _ => 4,
    });
    hints
}

pub(super) fn reference(s: &State, compact: bool) -> Vec<(&'static str, Vec<Hint>)> {
    let hints = screen_hints(s, compact);
    let include_bring_back = s.show_projects && !hints.iter().any(|(key, _)| *key == "b");
    let mut sections = vec![("THIS SCREEN", hints)];
    if include_bring_back {
        sections.push(("PROJECT WORK", vec![("b", "Bring back")]));
    }
    if s.show_projects {
        sections.push((
            "PROJECT FOLLOW-UPS",
            vec![
                ("Tasks · i", "Write to the verified Stream"),
                ("Sessions · i", "Write to the selected session"),
                ("⌘↩", "Send to the displayed recipient"),
            ],
        ));
    }
    if s.show_projects {
        sections.push((
            "PROJECT SIDEKICK",
            vec![
                (
                    "Tasks · o / ⌘]",
                    "Open the task’s local claimant or Stream in Sessions",
                ),
                (
                    "Sessions · o / ⌘]",
                    "Open the selected local session in the sidekick",
                ),
                ("Enter", "Open the session externally"),
                ("⌘[", "Previous terminal / return to session or close"),
                ("⌘]", "Next terminal"),
                ("⌘W", "Close sidekick"),
            ],
        ));
    } else if !s.show_sessions {
        sections.push((
            "SIDEKICK",
            vec![
                (
                    "a",
                    "Annotate the card in Plannotator; feedback goes to the draft",
                ),
                ("c", "Cancel annotation from the card"),
                ("o", "Open sidekick"),
                ("⌘[", "Previous stop / return to Inbox"),
                ("⌘]", "Next stop"),
                ("⌘W", "Close sidekick"),
            ],
        ));
    }
    sections.extend([
        ("WINDOW", GLOBAL.to_vec()),
        ("AFTER CTRL-X", leader_hints(s, compact)),
    ]);
    sections
}

fn focus_row(s: &mut State, id: &str, tx: &mut Tx) {
    let target = format!("row-{id}");
    s.compact_reader = false;
    tx.focus_when_shown(target.clone(), true);
    tx.scroll_into_view(target);
}

fn scroll_reader(key: &Key, action: &str, tx: &mut Tx) -> bool {
    match (key, action) {
        (Key::PageDown, _) | (_, "j") => tx.scroll_page("reader-scroll", 1),
        (Key::PageUp, _) | (_, "k") => tx.scroll_page("reader-scroll", -1),
        (_, "g") => tx.scroll_to_y("reader-scroll", 0.),
        (_, "G") => tx.scroll_to_bottom_instant("reader-scroll"),
        _ => return false,
    }
    true
}

fn browse_queue(s: &mut State, input: &str, compact: bool, tx: &mut Tx) -> bool {
    if !matches!(input, "j" | "k" | "g" | "G") {
        return false;
    }
    let rows: Vec<_> = s
        .queue()
        .into_iter()
        .filter(|row| {
            let id = field(row, "id");
            s.selected.as_deref() == Some(id) || s.approvals.receipt(id).is_none()
        })
        .collect();
    if rows.is_empty() {
        return false;
    }
    let last = rows.len() - 1;
    let current = rows
        .iter()
        .position(|v| Some(field(v, "id")) == s.selected.as_deref());
    let index = match input {
        "g" => 0,
        "G" => last,
        "j" => current.map_or(0, |i| (i + 1).min(last)),
        "k" => current.unwrap_or(0).saturating_sub(1),
        _ => return false,
    };
    let id = field(rows[index], "id").to_owned();
    let keep_tray_open =
        s.compact_reader && approvals::selected(s) && approvals::is_approval(rows[index]);
    s.browse_up = input == "k" || input == "G";
    s.select(id.clone());
    sidekick::reconcile(s, tx);
    if compact && !keep_tray_open {
        s.compact_reader = false;
    }
    let key = format!("row-{id}");
    if compact && keep_tray_open {
        tx.focus_when_shown("reader-pane", true);
    } else {
        tx.focus(key.clone(), true);
    }
    tx.scroll_into_view(key);
    if approvals::selected(s) && (!compact || keep_tray_open) {
        tx.scroll_into_view(format!("approval-card-{id}"));
    }
    true
}

fn overlay(s: &mut State, event: &KeyEvent, input: &str, tx: &mut Tx) -> Option<bool> {
    if s.close_prompt {
        match input {
            "h" => s.close_prompt = false,
            "!" => tx.focus("discard-close", true),
            "j" | "G" => tx.focus("discard-close", true),
            "k" | "g" => tx.focus("keep-editing", true),
            _ if event.key == Key::Escape => s.close_prompt = false,
            _ => return Some(!matches!(event.key, Key::Enter | Key::Tab) && input != " "),
        }
    } else if s.help {
        if matches!(event.key, Key::Escape | Key::Function(1)) || matches!(input, "?" | "h") {
            s.help = false;
        } else if input == "g" {
            tx.scroll_to_y("keys-scroll", 0.);
        } else if input == "G" {
            tx.scroll_to_bottom_instant("keys-scroll");
        } else if input == "j" || event.key == Key::PageDown || event.key == Key::Down {
            tx.scroll_page("keys-scroll", 1);
        } else if input == "k" || event.key == Key::PageUp || event.key == Key::Up {
            tx.scroll_page("keys-scroll", -1);
        } else {
            return Some(event.key != Key::Tab);
        }
    } else if let Some((_, index)) = s.snooze.as_mut() {
        match input {
            "j" => *index = (*index + 1).min(2),
            "k" => *index = index.saturating_sub(1),
            "g" => *index = 0,
            "G" => *index = 2,
            _ if event.key == Key::Enter => {
                let choice = *index;
                s.confirm_snooze(choice);
                return Some(true);
            }
            "h" => {
                s.snooze = None;
                return Some(true);
            }
            _ if event.key == Key::Escape => {
                s.snooze = None;
                return Some(true);
            }
            _ => return Some(event.key != Key::Tab && input != " "),
        }
        tx.focus(format!("snooze-{index}"), true);
    } else {
        return None;
    }
    Some(true)
}

/// Translate command input only. Rune still receives the original event for editing.
fn command_text<'a>(text: &'a str, event: &KeyEvent, tx: &Tx) -> &'a str {
    use rune::PhysicalKeyCode::*;
    if tx.physical_key() == Some(Slash) && event.mods.shift {
        return "?";
    }
    if text.is_ascii() && !text.chars().any(char::is_control) {
        return text;
    }
    let pair = match tx.physical_key() {
        Some(KeyA) => ("a", "A"),
        Some(KeyB) => ("b", "B"),
        Some(KeyC) => ("c", "C"),
        Some(KeyD) => ("d", "D"),
        Some(KeyE) => ("e", "E"),
        Some(KeyF) => ("f", "F"),
        Some(KeyG) => ("g", "G"),
        Some(KeyH) => ("h", "H"),
        Some(KeyI) => ("i", "I"),
        Some(KeyJ) => ("j", "J"),
        Some(KeyK) => ("k", "K"),
        Some(KeyL) => ("l", "L"),
        Some(KeyM) => ("m", "M"),
        Some(KeyN) => ("n", "N"),
        Some(KeyO) => ("o", "O"),
        Some(KeyP) => ("p", "P"),
        Some(KeyQ) => ("q", "Q"),
        Some(KeyR) => ("r", "R"),
        Some(KeyS) => ("s", "S"),
        Some(KeyT) => ("t", "T"),
        Some(KeyU) => ("u", "U"),
        Some(KeyV) => ("v", "V"),
        Some(KeyW) => ("w", "W"),
        Some(KeyX) => ("x", "X"),
        Some(KeyY) => ("y", "Y"),
        Some(KeyZ) => ("z", "Z"),
        Some(Semicolon) => (";", ":"),
        _ => return text,
    };
    if event.mods.shift || text.chars().any(char::is_uppercase) {
        pair.1
    } else {
        pair.0
    }
}

fn workspace_index(key: &Key) -> Option<u8> {
    match key {
        Key::Text(text) => match text.as_str() {
            "1" => Some(1),
            "2" => Some(2),
            "3" => Some(3),
            _ => None,
        },
        Key::Command(digit @ '1'..='3') => Some(*digit as u8 - b'0'),
        _ => None,
    }
}

pub(super) fn workspace_chord(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let m = event.mods;
    if !m.cmd || m.ctrl || m.alt || m.shift {
        return false;
    }
    let Some(index) = workspace_index(&event.key) else {
        return false;
    };
    if s.help
        || s.close_prompt
        || s.snooze.is_some()
        || (s.show_projects && (projects::work::menu_open(s) || projects::creation_open(s)))
    {
        return false;
    }
    s.leader = false;
    tx.instant();
    s.switch_view(index, tx);
    true
}

pub(super) fn send_chord(s: &mut State, event: &KeyEvent, compact: bool) -> bool {
    let m = event.mods;
    let send = event.key == Key::Enter && m.cmd && !m.ctrl && !m.alt && !m.shift;
    if send && !s.leader && !s.help && !s.close_prompt && s.snooze.is_none() {
        if s.show_sessions {
            return (!compact || s.sessions.reader) && super::sessions::send(s);
        }
        if s.show_projects {
            return !projects::creation_open(s) && projects::send_followup(s);
        }
        if reader_visible(s, compact) && !approvals::selected(s) {
            cards::send(s);
            return true;
        }
    }
    false
}

pub(crate) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx, compact: bool) -> bool {
    if !s.show_sessions && sidekick::chord(s, event, tx) {
        return true;
    }
    // The browser/terminal has already had the key. Keep any unhandled
    // input from falling through to native workspace commands.
    if sidekick::embedded_focus(s, tx) {
        return true;
    }
    s.notice.clear();
    tx.instant();
    let input = match &event.key {
        Key::Text(s) => command_text(s, event, tx),
        Key::Down => "j",
        Key::Up => "k",
        Key::Home => "g",
        Key::End => "G",
        Key::Right => "l",
        Key::Left => "h",
        _ => "",
    };
    if let Some(consumed) = overlay(s, event, input, tx) {
        return consumed;
    }
    if s.show_projects && projects::work::menu_open(s) {
        return projects::work::key(s, event, input, tx);
    }
    if s.show_projects && projects::creation_open(s) {
        return false;
    }
    if workspace_chord(s, event, tx) {
        return true;
    }
    if tx.focused() == Some("sidebar-divider")
        && matches!(
            event.key,
            Key::Left | Key::Right | Key::Home | Key::End | Key::Enter
        )
    {
        return false;
    }
    if event.key == Key::Function(1) {
        s.leader = false;
        s.help = true;
        return true;
    }
    let ctrl = event.mods.ctrl && !event.mods.cmd && !event.mods.alt && !event.mods.shift;
    // The key layer can run before preview when no element has focus. Either
    // path consumes the confirmation chord; letter shortcuts run only below.
    if (!s.show_sessions && approvals::preview_key(s, event, tx, compact))
        || send_chord(s, event, compact)
    {
        return true;
    }
    if ctrl
        && input.eq_ignore_ascii_case("c")
        && !s.show_projects
        && !s.help
        && !s.leader
        && !s.close_prompt
        && s.snooze.is_none()
        && reader_visible(s, compact)
    {
        if tx.text_focused() {
            // Only the current reply editor can discard. Unrelated text
            // fields keep their own Control-C handling (and Command-C copy).
            let reply = s.selected.as_ref().map(|id| format!("reply-{id}"));
            if tx.focused().map(str::to_owned) != reply {
                return false;
            }
            return cards::discard_current(s);
        }
        if cards::discard_current(s) {
            return true;
        }
    }
    if tx.text_focused() {
        if event.key == Key::Escape {
            if s.show_projects || s.show_sessions || !cards::keyboard(s, "leave-edit", tx) {
                tx.blur();
            }
            s.editing = false;
            return true;
        }
        return false;
    }
    if s.show_projects && !s.leader && event.mods.cmd && event.mods.shift
        && !event.mods.ctrl && !event.mods.alt && input.eq_ignore_ascii_case("s")
    {
        return projects::keyboard(s, "toggle-session-settlement", tx);
    }
    if !s.show_sessions && tx.focused() == Some("reader-scroll") && s.selecting_text {
        if event.key == Key::Escape {
            tx.blur();
            return true;
        }
        return false;
    }
    if ctrl && input.eq_ignore_ascii_case("x") {
        s.leader = !s.leader;
        return true;
    }
    if matches!(event.key, Key::Modifier { .. }) {
        return false;
    }
    let leader = std::mem::take(&mut s.leader);
    if event.mods.cmd || event.mods.ctrl || event.mods.alt {
        return s.show_sessions && !leader && super::sessions::key(s, event, input, tx, compact);
    }
    if input == "?" {
        s.help = true;
        return true;
    }
    if let Some(index) = workspace_index(&event.key) {
        s.switch_view(index, tx);
        return true;
    }
    match input {
        "r" => {
            if !(leader
                && (if s.show_projects {
                    projects::keyboard(s, "retry-load", tx)
                } else {
                    reader_visible(s, compact) && cards::keyboard(s, "retry-load", tx)
                }))
            {
                s.refresh_tab();
            }
            return true;
        }
        ";" if leader => {
            #[cfg(target_os = "macos")]
            if !s.demo {
                opencode_inbox::macos_status::show_menu();
            }
            return true;
        }
        "H" if !s.show_projects && !s.show_sessions => {
            s.toggle_settled();
            return true;
        }
        "X" if !s.show_projects && !s.show_sessions => {
            tx.blur();
            s.hidden_view();
            return true;
        }
        "w" if leader && reader_visible(s, compact) => {
            cards::keyboard(s, "retry-save", tx);
            return true;
        }
        _ if leader && !(s.show_projects && matches!(input, "t" | "m")) => return true,
        _ => {}
    }
    if s.show_sessions {
        return super::sessions::key(s, event, input, tx, compact);
    }
    let action = if event.key == Key::Escape { "h" } else { input };
    if !s.show_projects && !s.hidden && approvals::selected(s) {
        let decision = match action {
            "y" => Some(approvals::Decision::Once),
            "a" => Some(approvals::Decision::Always),
            "n" => Some(approvals::Decision::Reject),
            _ => None,
        };
        if let Some(decision) = decision {
            if !tx.key_repeat() {
                let id = s.selected.clone().unwrap();
                approvals::activate(s, tx, &id, decision);
            }
            return true;
        }
        if matches!(action, "j" | "k") {
            return browse_queue(s, action, compact, tx);
        }
    }
    if reader_visible(s, compact) && reader::history_key(s, action, tx) {
        return true;
    }
    if s.show_projects {
        let handled = projects::keyboard(s, action, tx);
        sidekick::reconcile(s, tx);
        return handled;
    }
    let focused_row = tx
        .focused()
        .and_then(|k| k.strip_prefix("row-"))
        .map(str::to_owned);
    let group = focused_row.is_some() || compact && !s.compact_reader;
    if tx.focused() == Some("reader-pane") && scroll_reader(&event.key, action, tx) {
        return true;
    }
    if matches!(action, "l" | "x" | "b" | "z")
        && let Some(id) = focused_row
        && s.selected.as_deref() != Some(&id)
    {
        s.select(id);
        if compact {
            s.compact_reader = false;
        }
    }
    match action {
        "h" => {
            if let Some(id) = s.selected.clone() {
                focus_row(s, &id, tx);
                return true;
            }
        }
        "l" => {
            if s.selection_fallback
                && let Some(id) = s.selected.clone()
            {
                s.select(id);
            }
            if s.selected.is_none() {
                let Some(id) = s.queue().first().map(|r| field(r, "id").to_owned()) else {
                    return false;
                };
                s.select(id);
            }
            s.compact_reader = true;
            if group || tx.focused().is_none() {
                tx.focus_when_shown("reader-pane", true);
            } else if !cards::keyboard(s, "l", tx) {
                tx.focus_when_shown("open-session", true);
            }
            return true;
        }
        "x" | "b" if (action == "b") == s.hidden => {
            if s.hidden {
                if let Some(item) = s.selected_row().map(read_item) {
                    s.restore_item(item);
                }
            } else {
                s.archive_selected();
            }
            if group && let Some(id) = s.selected.clone() {
                focus_row(s, &id, tx);
            }
            return true;
        }
        "z" if !s.hidden => {
            s.open_snooze(group);
            if s.snooze.is_some() {
                tx.focus_when_shown("snooze-0", true);
            }
            return true;
        }
        "p" if reader_visible(s, compact)
            && s.selected_row().and_then(local_project_path).is_some() =>
        {
            s.visit_linked_project(tx);
            return true;
        }
        "o" if !tx.key_repeat() => return sidekick::open(s, tx),
        "V" if reader_visible(s, compact) => {
            tx.focus("reader-scroll", true);
            return true;
        }
        _ => {}
    }
    if reader_visible(s, compact)
        && cards::keyboard(s, if action == "I" { "inspect" } else { action }, tx)
    {
        return true;
    }
    browse_queue(s, action, compact, tx)
}
