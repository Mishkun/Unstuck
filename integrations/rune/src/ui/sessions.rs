use super::{State, field, session_host};
use crate::{
    cards,
    graphite::{self as g, FocusLight as _, paint},
    projects::{self, session_history},
};
use rune::{
    Cx, El, Key, KeyEvent, ScrollSpec, TextEdit, TextStyle, Tx, col, row, text, text_input,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

mod list;
pub(super) use list::sidebar;

#[derive(Default)]
pub(crate) struct Sessions {
    rows: Vec<Value>,
    pub(super) selected: Option<String>,
    settled: bool,
    loading: bool,
    unavailable: Vec<String>,
    error: String,
    pub(super) reader: bool,
    pub(crate) history: session_history::History,
    drafts: HashMap<String, Draft>,
    request: Option<u64>,
    reload: bool,
    last: [Option<String>; 2],
}

#[derive(Default)]
struct Draft {
    text: TextEdit,
    pending: Option<u64>,
    uncertain: bool,
    status: String,
    request_id: Option<String>,
}

impl Sessions {
    pub(super) fn unsaved(&self) -> bool {
        self.drafts
            .values()
            .any(|d| !d.text.text.is_empty() || d.pending.is_some())
    }

    fn selected_row(&self) -> Option<&Value> {
        let id = self.selected.as_deref()?;
        self.rows.iter().find(|r| field(r, "id") == id)
    }
}

pub(super) fn history_key(id: &str) -> String {
    format!("sessions-history-{id}")
}
fn editor_key(id: &str) -> String {
    format!("sessions-compose-{id}")
}

impl State {
    pub(super) fn load_sessions(&mut self, reload: bool) {
        if self.demo {
            return;
        }
        self.sessions.reload |= reload;
        if self.sessions.loading {
            return;
        }
        let request = self.request_quiet("sessions.list", json!({}));
        self.sessions.request = request;
        self.sessions.loading = request.is_some();
        if request.is_none() {
            self.sessions.error = "Offline. Reconnect and refresh Sessions.".into();
        }
    }

    fn session_visible(&self, id: &str) -> bool {
        self.session_settled(id) == self.sessions.settled
            && self.sessions.rows.iter().any(|r| field(r, "id") == id)
    }

    pub(super) fn reconcile_sessions(&mut self, reload: bool) {
        let old = self.sessions.selected.clone();
        let wanted = old
            .clone()
            .or_else(|| self.sessions.last[self.sessions.settled as usize].clone());
        let missing_host = !self.sessions.unavailable.is_empty()
            && wanted
                .as_ref()
                .is_some_and(|id| !self.sessions.rows.iter().any(|r| field(r, "id") == id));
        let next = wanted.filter(|id| self.session_visible(id)).or_else(|| {
            if missing_host {
                return None;
            }
            self.sessions
                .rows
                .iter()
                .map(|r| field(r, "id"))
                .find(|id| self.session_settled(id) == self.sessions.settled)
                .map(str::to_owned)
        });
        if next != old {
            if let Some(id) = old.as_ref()
                && let Some(d) = self.sessions.drafts.get_mut(id)
            {
                d.text.focused = false;
            }
            self.sessions.reader = false;
            self.sessions.selected = next.clone();
        }
        if let Some(id) = next {
            self.sessions.last[self.sessions.settled as usize] = Some(id.clone());
            if !self.demo && self.show_sessions {
                session_history::open_history(self, &id, true, reload);
            }
        }
    }

    pub(super) fn receive_sessions(&mut self, rpc: u64, result: Result<Value, String>) {
        if self.sessions.request != Some(rpc) {
            return;
        }
        self.sessions.request = None;
        self.sessions.loading = false;
        let reload = std::mem::take(&mut self.sessions.reload);
        match result {
            Err(e) => {
                self.sessions.error = g::system_copy(&e);
            }
            Ok(data) => {
                let Some(rows) = data["sessions"].as_array() else {
                    self.sessions.error = "Invalid session list. Refresh to retry.".into();
                    return;
                };
                let mut seen = HashSet::new();
                let mut rows: Vec<_> = rows
                    .iter()
                    .filter(|r| {
                        let id = field(r, "id");
                        self.session_action(id).is_some() && seen.insert(id)
                    })
                    .cloned()
                    .collect();
                rows.sort_by_key(|r| std::cmp::Reverse(r["updatedAt"].as_i64().unwrap_or(0)));
                self.sessions.unavailable = data["unavailable"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                self.sessions.error.clear();
                let updated = |s: &Sessions| s.selected_row().and_then(|r| r["updatedAt"].as_i64());
                let before = updated(&self.sessions);
                self.sessions.rows = rows;
                self.reconcile_sessions(reload || before != updated(&self.sessions));
            }
        }
    }

    fn set_sessions_filter(&mut self, settled: bool, tx: &mut Tx) {
        if self.sessions.settled == settled {
            return;
        }
        tx.instant();
        self.sessions.reader = false;
        self.sessions.settled = settled;
        self.sessions.selected = None;
        self.reconcile_sessions(false);
        tx.scroll_to_instant("sessions-list", 0., 0.);
    }

    fn open_session_row(&mut self, id: &str, compact: bool, tx: &mut Tx) {
        if !self.session_visible(id) {
            return;
        }
        tx.instant();
        if self.sessions.selected.as_deref() != Some(id) {
            self.editing = false;
        }
        self.sessions.selected = Some(id.to_owned());
        self.sessions.reader = compact;
        self.reconcile_sessions(false);
        if compact {
            tx.focus_when_shown(history_key(id), true);
        }
    }

    fn settle_selected_session(&mut self, id: &str, tx: &mut Tx) {
        if self.sessions.selected.as_deref() != Some(id) {
            return;
        }
        self.toggle_session_settled(id);
        if !self.session_visible(id) {
            tx.instant();
            self.reconcile_sessions(false);
        }
    }
}

pub(super) fn send(s: &mut State) -> bool {
    if !s.show_sessions {
        return false;
    }
    let Some(id) = s.sessions.selected.clone() else {
        return true;
    };
    if !s.session_visible(&id) || !s.sessions.error.is_empty() {
        return true;
    }
    let Some(d) = s.sessions.drafts.get_mut(&id) else {
        return true;
    };
    if d.pending.is_some() || d.uncertain || d.text.text.trim().is_empty() {
        return true;
    }
    if s.demo {
        s.notice = "Preview only — nothing sent.".into();
        return true;
    }
    let token = d.request_id.get_or_insert_with(|| {
        format!(
            "rune:session:{}:{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        )
    });
    let params = json!({"sessionID":id,"text":d.text.text,"requestID":token});
    let rpc = s.request_quiet("sessions.send", params);
    let d = s.sessions.drafts.get_mut(&id).unwrap();
    d.pending = rpc;
    d.status = if rpc.is_some() {
        "Sending…"
    } else {
        "Offline. Draft kept."
    }
    .into();
    true
}

pub(super) fn sent(
    s: &mut State,
    rpc: u64,
    params: &Value,
    result: Result<Value, String>,
    unknown: bool,
) {
    let id = field(params, "sessionID");
    let Some(d) = s
        .sessions
        .drafts
        .get_mut(id)
        .filter(|d| d.pending == Some(rpc))
    else {
        return;
    };
    d.pending = None;
    match result {
        Ok(ref ack)
            if ack["status"] == "admitted"
                && ack["inputID"].as_str().is_some_and(|id| !id.is_empty()) =>
        {
            *d = Draft::default();
            d.status = "Queued".into();
            if s.show_sessions {
                s.load_sessions(true);
            }
        }
        Ok(_) => {
            d.uncertain = true;
            d.status = "Delivery unconfirmed. Check history first.".into();
        }
        Err(e) => {
            d.uncertain = unknown;
            d.status = if unknown {
                "Delivery uncertain. Check history before composing a new message.".into()
            } else {
                g::system_copy(&e)
            };
        }
    }
}

pub(super) fn key(
    s: &mut State,
    event: &KeyEvent,
    input: &str,
    tx: &mut Tx,
    compact: bool,
) -> bool {
    if tx.text_focused() {
        if event.key == Key::Escape {
            tx.blur();
            return true;
        }
        return false;
    }
    let selected = s.sessions.selected.clone();
    if event.mods.cmd
        && event.mods.shift
        && !event.mods.ctrl
        && !event.mods.alt
        && input.eq_ignore_ascii_case("s")
    {
        if !tx.key_repeat()
            && let Some(id) = selected
        {
            s.settle_selected_session(&id, tx);
        }
        return true;
    }
    if event.mods.cmd || event.mods.ctrl || event.mods.alt {
        return false;
    }
    if input == "X" {
        if !tx.key_repeat() {
            s.set_sessions_filter(!s.sessions.settled, tx);
        }
        return true;
    }
    if input == "h" || event.key == Key::Escape {
        s.sessions.reader = false;
        if let Some(id) = selected {
            tx.focus_when_shown(format!("sessions-row-{id}"), true);
            tx.scroll_into_view(format!("sessions-row-{id}"));
        }
        return true;
    }
    if let Some(id) = selected.as_deref() {
        let pane = history_key(id);
        if tx.focused() == Some(&pane) {
            match (&event.key, input) {
                (Key::PageDown, _) | (_, "j") => {
                    tx.scroll_page(pane, 1);
                    return true;
                }
                (Key::PageUp, _) | (_, "k") => {
                    tx.scroll_page(pane, -1);
                    return true;
                }
                (_, "g") => {
                    tx.scroll_to_y(pane, 0.);
                    return true;
                }
                (_, "G") => {
                    tx.scroll_to_bottom_instant(pane);
                    return true;
                }
                _ => {}
            }
        }
    }
    match input {
        "j" | "k" => {
            let ids: Vec<_> = list::groups(s).0.into_iter()
                .flat_map(|(_, rows)| rows)
                .map(|index| field(&s.sessions.rows[index], "id"))
                .collect();
            if ids.is_empty() {
                return true;
            }
            let at = ids
                .iter()
                .position(|id| Some(*id) == selected.as_deref())
                .unwrap_or(0);
            let next = if input == "j" {
                (at + 1).min(ids.len() - 1)
            } else {
                at.saturating_sub(1)
            };
            let id = ids[next].to_owned();
            s.open_session_row(&id, false, tx);
            tx.focus_when_shown(format!("sessions-row-{id}"), true);
            tx.scroll_into_view(format!("sessions-row-{id}"));
        }
        "i" | "l" => {
            if let Some(id) = selected {
                s.open_session_row(&id, compact, tx);
                tx.focus_when_shown(
                    if input == "i" {
                        editor_key(&id)
                    } else {
                        history_key(&id)
                    },
                    true,
                );
            }
        }
        _ => return false,
    }
    true
}

pub(super) fn reader(s: &State, compact: bool, cx: &Cx<State>) -> El {
    let mut pane = col()
        .key("sessions-reader")
        .grow(1.)
        .min_h(0.)
        .min_w(0.)
        .fill(paint(g::PANEL));
    if compact {
        pane = pane.child(
            projects::button("sessions-back", "‹ Sessions", false)
                .on_press(|s: &mut State| s.sessions.reader = false),
        );
    }
    let Some(item) = s.sessions.selected_row() else {
        return pane
            .center()
            .child(g::caption("Select a session to read its history", g::META));
    };
    let id = field(item, "id");
    let host = session_host::label(id);
    let display = g::session_title(&field(item, "title").replace(char::is_control, " "));
    let name = display.as_str();
    let title = if name.trim().is_empty() {
        "Untitled session"
    } else {
        name
    };
    let target = id.to_owned();
    let action = s.session_action(id).unwrap_or("Settle");
    let header = row()
        .gap(10.)
        .center_y()
        .px(16.)
        .py(10.)
        .child(
            col()
                .grow(1.)
                .min_w(0.)
                .gap(4.)
                .child(
                    text(title)
                        .font(TextStyle::new(16., 600.).lh(21.))
                        .color(paint(g::TITLE))
                        .truncate()
                        .help(title),
                )
                .child(g::caption(host.clone(), g::SECONDARY)),
        )
        .child(
            projects::button("sessions-settle", action, false)
                .help(format!("{action} · ⌘⇧S"))
                .on_press(move |s: &mut State, tx: &mut Tx| s.settle_selected_session(&target, tx)),
        );
    let mut scroll = col()
        .key(history_key(id))
        .on_scroll_offset(s.track_scroll(history_key(id)))
        .role("region")
        .label("Session history")
        .focusable(true)
        .radius(g::READER_RADIUS)
        .focus_light()
        .grow(1.)
        .min_h(0.)
        .px(16.)
        .pb(12.)
        .scroll(ScrollSpec::default());
    if let Some(panel) = session_history::panel(&s.sessions.history, id, true) {
        scroll = scroll.child(panel);
    }
    let empty = Draft::default();
    let d = s.sessions.drafts.get(id).unwrap_or(&empty);
    let edit = id.to_owned();
    let change = id.to_owned();
    let submit = id.to_owned();
    let blocked = d.pending.is_some() || !s.sessions.error.is_empty();
    let editor = text_input(&d.text, TextStyle::new(14., 400.).lh(22.))
        .key(editor_key(id))
        .label(format!("Continue {title} on {host}"))
        .no_focus_ring()
        .placeholder("Continue this session…", paint(g::OFF))
        .wrap()
        .w_full()
        .h(48.)
        .scroll(ScrollSpec::default())
        .color(paint(g::TITLE))
        .caret_color(paint(g::ACCENT))
        .read_only(d.pending.is_some() || d.uncertain)
        .on_focus_change(|s: &mut State, f, _| s.editing = f)
        .on_edit(move |s: &mut State| &mut s.sessions.drafts.entry(edit.clone()).or_default().text)
        .on_input_change(move |s: &mut State, _| {
            let d = s.sessions.drafts.entry(change.clone()).or_default();
            d.request_id = None;
            d.status.clear();
        })
        .on_submit(move |s: &mut State, _| {
            let d = s.sessions.drafts.entry(submit.clone()).or_default();
            if !d.uncertain && d.pending.is_none() {
                d.text.insert("\n");
                d.request_id = None;
            }
        });
    let enabled = !blocked && !d.uncertain && !d.text.text.trim().is_empty();
    let target = id.to_owned();
    let tools = row()
        .center_y()
        .gap(10.)
        .child(
            g::caption(format!("To {host}"), g::META)
                .grow(1.)
                .min_w(0.)
                .truncate(),
        )
        .child(
            projects::button("sessions-send", "Send  ⌘↩", enabled)
                .disabled(!enabled)
                .on_press(move |s: &mut State| {
                    if s.sessions.selected.as_ref() == Some(&target) {
                        send(s);
                    }
                }),
        );
    let mut composer = cards::composer::shell(
        "sessions-shell",
        s.editing && d.text.focused,
        s.focus_motion_active(),
        10.,
        10.,
        cx,
    )
    .gap(6.)
    .child(editor);
    if !d.status.is_empty() {
        composer = composer.child(
            g::caption(&d.status, g::SECONDARY)
                .role("status")
                .wrap_anywhere(),
        );
    }
    if d.uncertain {
        let target = id.to_owned();
        composer = composer.child(
            projects::button("sessions-checked", "Checked history · clear draft", false).on_press(
                move |s: &mut State| {
                    if s.sessions.drafts.get(&target).is_some_and(|d| d.uncertain) {
                        s.sessions.drafts.remove(&target);
                    }
                },
            ),
        );
    }
    pane.child(header)
        .child(scroll)
        .child(composer.child(tools))
}
pub fn fixture_all_sessions(s: &mut State) {
    super::fixture(s);
    s.show_projects = false;
    s.show_sessions = true;
    let now = s.now().timestamp_millis();
    for (index, (host, title, minutes)) in [
        ("ssh:home-server", "Release checks", 2),
        ("local", "Review the navigation", 7),
        ("local", "Release checks", 21),
        ("ssh:home-server", "Search experiments", 58),
        ("local", "Update the setup guide", 145),
        ("ssh:home-server", "Sync workspace preferences", 239),
    ]
    .into_iter()
    .enumerate()
    {
        let agent = ["Project", "Fleeting", "Project", "Fleeting", "Area", "Area"][index];
        let raw = if index == 2 { 0 } else { index };
        let id = json!([host, "session", format!("ses_Demo{raw}")]).to_string();
        s.sessions
            .rows
            .push(json!({"id":id,"agent":agent,"title":title,"updatedAt":now-minutes*60_000}));
    }
    s.reconcile_sessions(false);
    let id = s.sessions.selected.as_ref().unwrap();
    s.sessions.history.preview(id,json!([
        {"id":"a","role":"user","at":"2026-01-15T19:31:00Z","text":"Which build is ready for staging?"},
        {"id":"b","role":"assistant","at":"2026-01-15T19:40:00Z","text":"Build 184 passed the release checks. It includes the fix for duplicate notifications."},
        {"id":"c","role":"user","at":"2026-01-15T19:45:00Z","text":"Did you check the upgrade from the previous release?"},
        {"id":"d","role":"assistant","at":"2026-01-15T19:58:00Z","text":"Yes. I upgraded from build 183 and checked the saved settings and drafts. Both were preserved."}
    ]));
}

#[cfg(test)]
mod tests;
