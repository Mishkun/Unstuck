use crate::graphite::{self as g, FocusLight, mono, paint};
use crate::ui::{State, age, field, session_host, session_mosaic};
use rune::{Cx, El, GrowthSpec, ScrollSpec, TextStyle, Tx, col, row, text};
use serde_json::Value;
use std::rc::Rc;

const ROW_HEIGHT: f32 = 52.;

enum Entry {
    Heading(String, usize),
    Session(usize),
}

impl Entry {
    fn key(&self, s: &State) -> String {
        match self {
            Self::Heading(agent, _) => format!("sessions-agent-{agent}"),
            Self::Session(index) => row_key(field(&s.sessions.rows[*index], "id")),
        }
    }
}

// Input is recent-first. The first visible session determines each group's rank.
pub(super) fn groups(s: &State) -> (Vec<(&str, Vec<usize>)>, usize) {
    let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
    let mut positions = std::collections::HashMap::new();
    let mut settled = 0;
    for (index, item) in s.sessions.rows.iter().enumerate() {
        let id = field(item, "id");
        if id.is_empty() {
            continue;
        }
        let archived = s.session_settled(id);
        settled += usize::from(archived);
        if archived != s.sessions.settled {
            continue;
        }
        let agent = match field(item, "agent").trim() {
            "" => "Unknown",
            name => name,
        };
        let pos = *positions.entry(agent).or_insert_with(|| {
            groups.push((agent, Vec::new()));
            groups.len() - 1
        });
        groups[pos].1.push(index);
    }
    (groups, settled)
}

fn footer(archive: bool, count: usize) -> El {
    let title = if archive { "Back to sessions" } else { "Settled" };
    let label = if archive { title.to_owned() } else { format!("{title}, {count}") };
    row()
        .key("sessions-footer")
        .instant_changes()
        .px(8.)
        .h(48.)
        .border_sides([1., 0., 0., 0.], paint(g::HAIR))
        .center_y()
        .child(row()
            .key("sessions-archive")
            .role("button")
            .label(&label)
            .help(format!("{label} (Shift-X)"))
            .focusable(true)
            .press_on_return()
            .h(28.)
            .px(8.)
            .center()
            .gap(6.)
            .radius(4.)
            .fill(paint(if archive { g::SEGMENT } else { g::CLEAR }))
            .hover_fill(paint(g::SELECTED))
            .press_fill(paint(g::SEGMENT))
            .focus_light()
            .child(text(title).font(TextStyle::new(12.5, 500.))
                .color(paint(if archive { g::ACCENT } else { g::BODY })))
            .children((!archive).then(|| mono(count.to_string(), 11., g::META)))
            .child(mono("X", 11., g::META))
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.set_sessions_filter(!s.sessions.settled, tx);
            }))
}

fn row_key(id: &str) -> String {
    format!("sessions-row-{id}")
}

fn session_row(s: &State, item: &Value, compact: bool, now: i64) -> El {
    let id = field(item, "id");
    let selected = s.sessions.selected.as_deref() == Some(id);
    let host = session_host::label(id);
    let title = field(item, "title").replace(char::is_control, " ");
    let title = match title.trim() {
        "" => "Untitled session".to_owned(),
        name => g::session_title(name),
    };
    let elapsed = age(item["updatedAt"].as_i64(), now);
    let metadata = row()
        .center_y()
        .gap(6.)
        .child(
            mono(&host, 11., g::META)
                .grow(1.)
                .min_w(0.)
                .truncate()
                .help_when_truncated(&host),
        )
        .child(mono(&elapsed, 11., g::META));

    row()
        .key(row_key(id))
        .role("option")
        .label(format!("{title} · {host} · {elapsed}"))
        .checked(selected)
        .focusable(true)
        .focus_selected(selected)
        .press_on_return()
        .w_full()
        .h(ROW_HEIGHT)
        .px(8.)
        .gap(14.)
        .center_y()
        .radius(4.)
        .fill(paint(if selected { g::SELECTED } else { g::BASE }))
        .border(1., paint(if selected { g::LINE } else { g::CLEAR }))
        .hover_fill(paint(g::SELECTED))
        .press_fill(paint(g::SEGMENT))
        .focus_light()
        .child(session_mosaic(id, &title))
        .child(
            col()
                .grow(1.)
                .min_w(0.)
                .gap(3.)
                .child(
                    text(&title)
                        .font(TextStyle::new(13., 500.).lh(18.))
                        .color(paint(g::TITLE))
                        .truncate()
                        .help_when_truncated(&title),
                )
                .child(metadata),
        )
        .on_press({
            let id = id.to_owned();
            move |s: &mut State, tx: &mut Tx| {
                tx.instant();
                s.open_session_row(&id, compact, tx);
            }
        })
}

pub(crate) fn sidebar(s: &State, compact: bool, _cx: &Cx<State>) -> El {
    let sessions = &s.sessions;
    let (groups, settled) = groups(s);
    let mut visible = Vec::new();
    for (agent, rows) in groups {
        visible.push(Entry::Heading(agent.to_owned(), rows.len()));
        visible.extend(rows.into_iter().map(Entry::Session));
    }

    let failed = !sessions.error.is_empty();
    let offline = !sessions.unavailable.is_empty();
    let content = if visible.is_empty() {
        let message = if sessions.loading {
            "Loading sessions…"
        } else if failed || offline {
            "No sessions available"
        } else if sessions.settled {
            "No settled sessions"
        } else {
            "No active sessions"
        };
        text(message)
            .key("sessions-empty")
            .font(TextStyle::new(14., 500.))
            .color(paint(g::SECONDARY))
            .padding(8.)
            .wrap()
    } else {
        // Group headings and sessions share a single virtual scroll viewport.
        let indices = Rc::new(visible);
        let keys = indices.clone();
        let now = s.now().timestamp_millis();
        col()
            .key("sessions-rows")
            .role("listbox")
            .label("Sessions by primary agent")
            .focus_group()
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                indices.len(),
                ROW_HEIGHT,
                move |s: &State, i| keys[i].key(s).into(),
                move |s: &State, i| match &indices[i] {
                    Entry::Session(index) => session_row(s, &s.sessions.rows[*index], compact, now),
                    Entry::Heading(agent, count) => row()
                        .key(indices[i].key(s))
                        .role("heading")
                        .label(format!("{agent}, {count}"))
                        .h(ROW_HEIGHT)
                        .w_full()
                        .px(8.)
                        .center_y()
                        .child(g::section(agent, *count, g::SECONDARY, 0, None).grow(1.).min_w(0.)),
                },
            )
    };

    let list = col()
        .key("sessions-list")
        .on_scroll_offset(s.track_scroll("sessions-list"))
        .grow(1.)
        .min_h(0.)
        .px(8.)
        .pb(14.)
        .scroll(ScrollSpec::default())
        .scroll_edge_fade(9.)
        .child(content);
    let mut pane = col()
        .h_full()
        .min_h(0.)
        .min_w(0.)
        .instant_changes()
        .fill(paint(g::BASE))
        .children(sessions.settled.then(|| text("Settled")
            .key("sessions-archive-heading")
            .font(TextStyle::new(20., 600.))
            .color(paint(g::TITLE)).pl(16.).pt(8.)))
        .child(list);
    if offline || failed {
        let status = if offline {
            format!("Offline: {}", sessions.unavailable.join(", "))
        } else {
            "Refresh failed".to_owned()
        };
        let help = if failed {
            format!("{status}. {} Use Refresh to retry.", sessions.error)
        } else {
            format!("{status}. Use Refresh to reconnect.")
        };
        pane = pane.child(
            row()
                .key("sessions-status")
                .role("status")
                .label(&help)
                .help(help)
                .h(36.)
                .px(16.)
                .center_y()
                .border_sides([1., 0., 0., 0.], paint(g::HAIR))
                .child(
                    text(status)
                        .font(TextStyle::new(12., 500.))
                        .color(paint(if failed { g::DANGER } else { g::SIGNAL }))
                        .grow(1.)
                        .min_w(0.)
                        .truncate(),
                ),
        );
    }
    pane.child(footer(sessions.settled, settled))
}
