//! The window and its queue. Service IDs stay opaque: the bridge owns routing.
mod approvals;
mod cache;
mod fixtures;
mod history;
mod keyboard;
pub(crate) use keyboard::key as project_work_key;
mod reader;
mod session_status;
mod sessions;
pub use sessions::fixture_all_sessions;
mod session_settlement;
pub(crate) mod session_host;
pub(crate) mod sidekick;
mod snapshot_scene;
#[cfg(test)]
mod tests;
mod window;
pub use fixtures::*;
pub use snapshot_scene::{snapshot_composer, snapshot_queue, snapshot_reader};
pub use window::view;
pub(crate) use window::{
    age, icon_control_tx, reader_width, session_mosaic, sidebar_split, sidebar_width, type_glyph,
};

use crate::{
    backend::Backend,
    cards::{self, Cards},
    projects::{self, Projects},
};
use chrono::{DateTime, Datelike, Days, Local, NaiveTime, TimeZone};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct State {
    pub(crate) focus_light: Option<String>,
    pub cards: Cards,
    pub projects: Projects,
    sidekick: sidekick::Sidekick,
    pub(crate) sidekick_terminal: crate::sidekick_terminal::Terminal,
    pub(crate) sidekick_browser: crate::sidekick_browser::Browser,
    approvals: approvals::Approvals,
    pub rows: Vec<Value>,
    pub selected: Option<String>,
    pub history: Vec<Value>,
    history_request: Option<(u64, String)>,
    history_prefetch: Option<history::Prefetch>,
    browse_up: bool,
    history_cache: HashMap<String, Vec<Value>>,
    timeline: reader::Timeline,
    pub notice: String,
    backend: Option<Backend>,
    pending: HashMap<u64, (String, Value)>,
    triage: HashMap<String, Value>,
    // Display-only until the write completes. Snapshots update the confirmed map underneath.
    pending_triage: HashMap<String, Value>,
    read: HashSet<(String, i64)>,
    receipts_known: bool,
    pub demo: bool,
    loaded: bool,
    pub(crate) show_projects: bool,
    pub(crate) show_sessions: bool,
    pub(crate) sessions: sessions::Sessions,
    workspace_focus: [Option<String>; 3],
    view_scroll: std::rc::Rc<std::cell::RefCell<[HashMap<String, f32>; 3]>>,
    session_history_origin: Option<String>,
    hidden: bool,
    include_settled: bool,
    help: bool,
    leader: bool,
    pub(crate) editing: bool,
    reading: bool,
    selecting_text: bool,
    close_prompt: bool,
    quit_after_prompt: bool,
    synced: Option<DateTime<Local>>,
    scene_now: Option<DateTime<Local>>,
    cache: Option<cache::QueueCache>,
    settlements: session_settlement::Settlements,
    project_cache: Option<cache::PrivateCache>,
    selection_cache: Option<cache::PrivateCache>,
    // Keep the startup anchor while the owning source is incomplete.
    restore_selection: Option<cache::SavedSelection>,
    // A replacement row can be highlighted without recording a read.
    selection_fallback: bool,
    showing_saved: bool,
    snapshot_request: Option<(u64, Instant)>,
    refresh_after_pending: bool,
    changed_during_refresh: bool,
    compact_reader: bool,
    sidebar_width: Option<f32>,
    window_visible: bool,
    window_focused: bool,
    snooze: Option<(Vec<Value>, usize)>,
    snooze_animated: bool,
    parked_work: Vec<projects::work::ParkedWork>,
    stale: String,
    next_refresh: Option<Instant>,
    triage_previews: HashMap<u64, Vec<Value>>,
    session_key: String,
    session_status: String,
    session_status_next: Option<Instant>,
    session_status_request: Option<u64>,
}

fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}
fn array(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}
fn read_item(row: &Value) -> Value {
    json!({"id":row["id"], "source":row["source"], "revision":row["revision"].as_i64().unwrap_or(1)})
}
fn priority(v: &Value) -> usize {
    let declared = field(v, "priority");
    if v["card"]["kind"] == "checklist" {
        match field(v, "disposition") {
            "open" if matches!(declared, "blocking" | "async") => return 0,
            "answered" => return 2,
            _ => {}
        }
    }
    match declared {
        "blocking" => 0,
        "async" | "ack" => 1,
        _ => 2,
    }
}
fn title_parts(v: &Value) -> (&str, &str) {
    let title = field(v, "title");
    if let Some((source, title)) = title.strip_prefix('[').and_then(|s| s.split_once("] ")) {
        (source, title)
    } else {
        (field(v, "host"), title)
    }
}
fn project(row: &Value) -> &str {
    if field(row, "projectStatus") == "unavailable" {
        return "Project unavailable";
    }
    row["projects"]
        .as_array()
        .and_then(|p| p.first())
        .map(|p| field(p, "name"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| field(row, "projectLabel"))
}
fn project_source(row: &Value) -> String {
    if let Ok([source, kind, _]) = serde_json::from_str::<[String; 3]>(field(row, "sessionID"))
        && kind == "session"
    {
        return source;
    }
    match (field(row, "sourceID"), field(row, "host")) {
        ("", "") => "local",
        ("", host) => host,
        (source, _) => source,
    }
    .into()
}

// Paths and IDs are scoped to their source; a label can change independently.
fn queue_project(row: &Value) -> (bool, String, &str, &str) {
    let source = project_source(row);
    let name = project(row).trim();
    let p = &row["projects"][0];
    for key in ["path", "projectID", "id"] {
        let value = field(p, key);
        if !value.is_empty() {
            return (false, source, key, value);
        }
    }
    (name.is_empty() && source == "local", source, "label", name)
}

fn queue_project_label(row: &Value) -> String {
    let name = project(row).trim();
    let name = if name.is_empty() { "No project" } else { name };
    let source = project_source(row);
    if source == "local" {
        return name.into();
    }
    let (host, _) = title_parts(row);
    let host = if host.is_empty() { &source } else { host };
    format!("{name} · {host}")
}

fn local_project_path(row: &Value) -> Option<&str> {
    let path = field(&row["projects"][0], "path");
    (!path.is_empty() && project_source(row) == "local").then_some(path)
}

fn project_history_session(row: &Value) -> Option<String> {
    let raw = field(row, "sessionID");
    if let Ok([source, kind, id]) = serde_json::from_str::<[String; 3]>(raw) {
        return (kind == "session" && !matches!(source.as_str(), "" | "unknown") && !id.is_empty())
            .then(|| raw.to_owned());
    }
    if raw.starts_with("demo:") {
        return Some(raw.to_owned());
    }
    // Older saved rows can carry a bare OpenCode ID. Do not route a bare
    // remote ID from its display host; only sourceID is a routing identifier.
    let legacy = raw.strip_prefix("ses_")?;
    if legacy.is_empty() || !legacy.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let source = match (field(row, "sourceID"), field(row, "host")) {
        ("", "" | "local") => "local",
        ("", _) | ("unknown", _) => return None,
        (source, _) => source,
    };
    Some(json!([source, "session", raw]).to_string())
}

fn queue_preview(body: &str) -> String {
    let (heading, rest) = reader::split_message(body);
    let preview = if heading.is_empty() {
        rest.lines().next().unwrap_or("")
    } else {
        heading
    };
    reader::plain_markdown(preview)
}

#[cfg(test)]
#[path = "ui/queue_tests.rs"]
mod queue_tests;

fn thread_key(v: &Value) -> &str {
    if field(v, "source") == "native" || field(v, "threadID").is_empty() {
        field(v, "id")
    } else {
        field(v, "threadID")
    }
}

// Mirrors inbox/queue.ts: only passive informational posts fold together.
// threadID is already source-qualified by the bridge; titles/projects/sessions
// are attribution, not conversation identity.
fn passive_fyi(row: &Value) -> bool {
    field(row, "source") == "message"
        && field(row, "priority") == "info"
        && !field(row, "threadID").is_empty()
        && row["queueIndependent"] != true
        && (row["card"].is_null() || field(&row["card"], "kind") == "fyi")
}

fn newer_fyi(a: &Value, b: &Value) -> bool {
    a["createdAt"]
        .as_i64()
        .cmp(&b["createdAt"].as_i64())
        .then_with(|| field(b, "id").cmp(field(a, "id")))
        .is_gt()
}

/// Current disposition of an original thread post. Replies and receipts have
/// no archive state of their own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum HistoryState {
    Inbox,
    Archived,
    Snoozed,
}

/// Archiving a passive status update also archives its known thread peers.
/// Needs-you messages and native forms stay single-target.
pub(super) fn archive_scope(row: &Value) -> (&'static str, &'static str) {
    if passive_fyi(row) {
        (
            "Archive all status updates in this thread",
            "Archives all current status updates in this thread; new updates will still appear.",
        )
    } else {
        (
            "Archive this message",
            "Archives only this message. Other thread messages stay in the inbox.",
        )
    }
}

impl State {
    pub(crate) fn now(&self) -> DateTime<Local> {
        self.scene_now.unwrap_or_else(Local::now)
    }

    pub fn selected_row(&self) -> Option<&Value> {
        let id = self.selected.as_deref()?;
        self.rows.iter().find(|r| field(r, "id") == id)
    }
    pub fn request(&mut self, method: &str, params: Value) -> Option<u64> {
        match self.submit(method, params) {
            Ok(id) => Some(id),
            Err(error) => {
                if !self.demo {
                    self.notice = error;
                }
                None
            }
        }
    }

    pub(crate) fn request_quiet(&mut self, method: &str, params: Value) -> Option<u64> {
        self.submit(method, params).ok()
    }

    fn submit(&mut self, method: &str, params: Value) -> Result<u64, String> {
        if self.demo {
            return Err("Bridge is disabled in preview.".into());
        }
        let backend = self
            .backend
            .as_ref()
            .ok_or("Inbox service is not connected.")?;
        let id = backend.request(method, params.clone())?;
        self.pending.insert(id, (method.into(), params));
        Ok(id)
    }

    pub(crate) fn save_projects(&self, snapshot: &projects::SavedProjects) {
        if let Some(cache) = &self.project_cache {
            let _ = cache.save(snapshot);
        }
    }

    fn load_projects(&mut self, cache: Option<cache::PrivateCache>) {
        if let Some(saved) = cache.as_ref().and_then(|cache| cache.load()) {
            projects::restore(self, saved);
        }
        self.project_cache = cache;
    }

    #[cfg(test)]
    pub(crate) fn test_project_cache(&mut self, path: std::path::PathBuf) {
        self.load_projects(Some(cache::PrivateCache::at(path)));
    }
    pub fn refresh(&mut self) {
        if self.snapshot_request.is_some() {
            self.refresh_after_pending = true;
        } else {
            self.snapshot_request = self
                .request("snapshot.progressive", json!({"watchChanges":true}))
                .map(|id| (id, Instant::now() + SNAPSHOT_TIMEOUT));
        }
    }
    fn schedule_hidden_change(&mut self) {
        // A busy source can emit many changes. Coalesce them while nobody is
        // looking, but do not postpone forever while more changes arrive.
        let due = Instant::now() + Duration::from_secs(3);
        self.next_refresh = Some(self.next_refresh.map_or(due, |already| already.min(due)));
    }
    pub fn show_thread(&mut self) {
        self.load_history();
    }
    fn hidden_state(&self, row: &Value) -> Option<&Value> {
        let id = field(row, "id");
        let pending = self
            .pending_triage
            .get(id)
            .filter(|state| state["revision"] == row["revision"]);
        pending.or_else(|| self.triage.get(id)).filter(|state| {
            state["revision"].as_i64() == row["revision"].as_i64()
                && (state["until"].is_null()
                    || state["until"].as_i64().unwrap_or(0) > self.now().timestamp_millis())
        })
    }
    fn visible(&self, row: &Value) -> bool {
        self.matches_queue_filters(row, self.hidden)
            && (!self.folds_into_thread(row)
                || !self.rows.iter().any(|other| {
                    thread_key(other) == thread_key(row)
                        && newer_fyi(other, row)
                        && self.folds_into_thread(other)
                }))
    }
    fn folds_into_thread(&self, row: &Value) -> bool {
        // An archived revision leaves the active fold and has its own hidden
        // row. Snoozed and settled posts still participate in head selection.
        !self.parked_project_row(row)
            && passive_fyi(row)
            && !self
                .hidden_state(row)
                .is_some_and(|state| state["until"].is_null())
    }
    fn matches_queue_filters(&self, row: &Value, hidden: bool) -> bool {
        !self.parked_project_row(row)
            && self.hidden_state(row).is_some() == hidden
            && (hidden
                || self.include_settled
                || field(row, "disposition") == "open"
                || row["card"]["kind"] == "checklist" && row["disposition"] == "answered"
                || field(row, "source") == "native")
    }

    fn parked_project_row(&self, row: &Value) -> bool {
        if project_source(row) != "local" {
            return false;
        }
        let now = self.now().timestamp_millis();
        let applies = |path: &str| {
            self.parked_work
                .iter()
                .any(|work| work.path == path && work.current(now))
        };
        if let Some(paths) = row["projects"].as_array().filter(|paths| !paths.is_empty()) {
            // A card shared with live work must remain actionable.
            return paths.iter().all(|project| applies(field(project, "path")));
        }
        self.parked_work.iter().any(|work| {
            work.current(now) && work.sessions.iter().any(|id| id == field(row, "sessionID"))
        })
    }

    pub(crate) fn project_attention<'a>(
        &'a self,
        path: &'a str,
    ) -> impl Iterator<Item = &'a Value> {
        self.rows.iter().filter(move |row| {
            project_source(row) == "local"
                && row["projects"].as_array().is_some_and(|projects| {
                    projects
                        .iter()
                        .any(|project| field(project, "path") == path)
                })
                && self.hidden_state(row).is_none()
                && !self.parked_project_row(row)
                && (field(row, "source") == "native"
                    || field(row, "disposition") == "open" && priority(row) < 2)
        })
    }

    /// Jump from a project's request to its Inbox card. Like the tab control,
    /// a jump replaces the window's content in one frame: a press otherwise
    /// commits animated, which springs the layout and fades both tabs.
    pub(crate) fn open_project_request(&mut self, id: String, tx: &mut rune::Tx) {
        tx.instant();
        self.hidden = false;
        self.tab(false);
        self.select(id);
        sidekick::reconcile(self, tx);
    }

    pub(crate) fn refresh_project_queue(&mut self) {
        if self.snapshot_request.is_some() {
            self.refresh_after_pending = true;
        } else {
            self.refresh();
        }
    }

    pub(crate) fn apply_project_park(
        &mut self,
        path: &str,
        scope: Option<projects::work::ParkedWork>,
    ) {
        self.parked_work.retain(|entry| entry.path != path);
        self.parked_work.extend(scope);
        if self
            .selected_row()
            .is_some_and(|row| self.parked_project_row(row))
        {
            self.clear_selection();
        }
    }
    fn queue(&self) -> Vec<&Value> {
        self.queue_for(self.hidden)
    }
    fn queue_for(&self, hidden: bool) -> Vec<&Value> {
        let mut rows = Vec::new();
        let mut heads: HashMap<&str, &Value> = HashMap::new();
        for row in &self.rows {
            if self.folds_into_thread(row) {
                let head = heads.entry(thread_key(row)).or_insert(row);
                if newer_fyi(row, head) {
                    *head = row;
                }
            } else if self.matches_queue_filters(row, hidden) {
                rows.push(row);
            }
        }
        rows.extend(
            heads
                .into_values()
                .filter(|r| self.matches_queue_filters(r, hidden)),
        );
        // A project keeps its incoming timestamp within each urgency section.
        // Archive changes membership, never activity. Only visible rows create
        // groups, so archived-only projects cannot leave empty headings.
        let mut groups = HashMap::new();
        for row in rows {
            let (newest, visible) = groups
                .entry((priority(row), queue_project(row)))
                .or_insert_with(|| (None, Vec::new()));
            *newest = (*newest).max(row["createdAt"].as_i64());
            visible.push(row);
        }
        if !hidden {
            for row in &self.rows {
                if self
                    .hidden_state(row)
                    .is_some_and(|state| state["until"].is_null())
                    && !self.parked_project_row(row)
                    && let Some((newest, _)) = groups.get_mut(&(priority(row), queue_project(row)))
                {
                    *newest = (*newest).max(row["createdAt"].as_i64());
                }
            }
        }
        let mut groups: Vec<_> = groups.into_iter().collect();
        for (_, (_, group)) in &mut groups {
            group.sort_by_key(|r| (std::cmp::Reverse(r["createdAt"].as_i64()), field(r, "id")));
        }
        groups.sort_by(
            |((a, project_a), (time_a, _)), ((b, project_b), (time_b, _))| {
                a.cmp(b)
                    .then_with(|| time_b.cmp(time_a))
                    .then_with(|| project_a.cmp(project_b))
            },
        );
        groups.into_iter().flat_map(|(_, (_, rows))| rows).collect()
    }
    fn load_selection(&mut self, cache: Option<cache::PrivateCache>) {
        self.restore_selection = cache.as_ref().and_then(|cache| cache.load());
        self.selection_cache = cache;
    }
    fn save_selection(&self) {
        if let Some(cache) = &self.selection_cache {
            let selected = self.selected_row().map(|row| cache::SavedSelection {
                id: field(row, "id").into(),
                kind: if approvals::is_approval(row) {
                    cache::SelectionKind::Permission
                } else if field(row, "source") == "native" {
                    cache::SelectionKind::Form
                } else {
                    cache::SelectionKind::Message
                },
            });
            let _ = cache.save(&selected);
        }
    }
    fn select(&mut self, id: String) {
        let remember = self.selected.as_ref() != Some(&id)
            || self.restore_selection.is_some()
            || self.selection_fallback;
        self.restore_selection = None;
        self.selection_fallback = false;
        self.show_selection(id);
        if remember {
            self.save_selection();
        }
    }
    fn show_selection(&mut self, id: String) {
        self.compact_reader = true;
        if self.selected.as_ref() != Some(&id) {
            let same_thread = self.selected_row().is_some_and(|current| {
                field(current, "source") == "message"
                    && self.rows.iter().any(|next| {
                        field(next, "id") == id
                            && field(next, "source") == "message"
                            && !field(next, "threadID").is_empty()
                            && next["threadID"] == current["threadID"]
                    })
            });
            if !same_thread {
                self.history.clear();
                self.history_request = None;
            }
            self.approvals.selection_changed(&mut self.rows);
            self.selected = Some(id);
            self.notice.clear();
            self.reset_session_status();
            cards::select(self);
            self.show_thread();
            // Status is auxiliary: request it once here, then refresh only
            // while the reader is visible. Failures keep the local Unknown.
            self.ensure_session_status();
        }
    }
    fn mark_displayed(&mut self) {
        if self.selection_fallback || self.backend.is_none() && !self.demo {
            return;
        }
        let Some(item) = self
            .selected_row()
            .filter(|row| !approvals::is_approval(row))
            .map(read_item)
        else {
            return;
        };
        let key = (
            field(&item, "id").to_owned(),
            item["revision"].as_i64().unwrap_or(1),
        );
        if self.read.insert(key) {
            self.request("markRead", json!({"items":[item]}));
        }
    }
    fn clear_selection(&mut self) {
        let had_selection = self.restore_selection.take().is_some() || self.selected.is_some();
        self.reset_selection();
        if had_selection {
            self.save_selection();
        }
    }
    fn reset_selection(&mut self) {
        self.selection_fallback = false;
        self.approvals.selection_changed(&mut self.rows);
        self.editing = false;
        self.selected = None;
        self.history.clear();
        self.history_request = None;
        self.compact_reader = false;
        self.snooze = None;
        self.reset_session_status();
        cards::select(self);
    }
    fn hidden_view(&mut self) {
        self.hidden = !self.hidden;
        self.clear_selection();
        self.notice.clear();
    }
    fn toggle_settled(&mut self) {
        self.include_settled = !self.include_settled;
        if self.selected_row().is_some_and(|r| !self.visible(r)) {
            self.clear_selection();
        }
    }
    fn items(&self, whole_thread: bool) -> Vec<Value> {
        let Some(row) = self.selected_row() else {
            return vec![];
        };
        if !whole_thread {
            return vec![read_item(row)];
        }
        self.queue()
            .into_iter()
            .filter(|r| {
                field(r, "source") == field(row, "source") && thread_key(r) == thread_key(row)
            })
            .map(read_item)
            .collect()
    }
    fn has_pending(&self, method: &str) -> bool {
        self.pending.values().any(|(m, _)| m == method)
    }
    pub(super) fn history_row<'a>(&'a self, entry: &Value) -> Option<&'a Value> {
        if entry["activity"].is_object() {
            return None;
        }
        self.rows.iter().find(|row| {
            field(row, "source") == "message"
                && field(row, "messageID") == field(entry, "messageID")
                && row["threadID"] == entry["threadID"]
                && row["revision"] == entry["revision"]
        })
    }
    pub(super) fn history_state(&self, entry: &Value) -> Option<HistoryState> {
        if entry["activity"].is_object() {
            return None;
        }
        let row = self.rows.iter().find(|row| {
            field(row, "source") == "message"
                && field(row, "messageID") == field(entry, "messageID")
                && row["threadID"] == entry["threadID"]
        })?;
        match self.hidden_state(row) {
            None => Some(HistoryState::Inbox),
            Some(state) if state["until"].is_null() => Some(HistoryState::Archived),
            Some(_) => Some(HistoryState::Snoozed),
        }
    }
    pub(super) fn history_archive_help(&self, entry: &Value) -> Option<&'static str> {
        let row = self.history_row(entry)?;
        self.hidden_state(row)
            .is_none()
            .then(|| archive_scope(row).1)
    }
    /// Reachable, unarchived status updates already known for the same
    /// source-qualified thread. Future arrivals stay outside this preview.
    fn archive_preview(&self, items: &[Value]) -> Vec<Value> {
        let mut preview = Vec::new();
        let mut seen = HashSet::new();
        for item in items {
            // Callers pass read_item(), which carries identity but not the
            // passive/thread attributes. Resolve the full row first.
            let origin = self.rows.iter().find(|row| {
                field(row, "id") == field(item, "id")
                    && field(row, "source") == field(item, "source")
                    && row["revision"] == item["revision"]
            });
            let Some(origin) = origin.filter(|row| passive_fyi(row)) else {
                if seen.insert(field(item, "id").to_owned()) {
                    preview.push(item.clone());
                }
                continue;
            };
            let source = field(origin, "source");
            let thread = thread_key(origin);
            for row in &self.rows {
                if field(row, "source") != source
                    || thread_key(row) != thread
                    || !passive_fyi(row)
                    || self.hidden_state(row).is_some()
                    || self.pending_triage.contains_key(field(row, "id"))
                {
                    continue;
                }
                if seen.insert(field(row, "id").to_owned()) {
                    preview.push(read_item(row));
                }
            }
        }
        preview
    }
    fn apply_triage(&mut self, items: Vec<Value>, until: Value) {
        if items.is_empty()
            || items
                .iter()
                .any(|item| self.pending_triage.contains_key(field(item, "id")))
        {
            return;
        }
        let preview = if until.is_null() {
            self.archive_preview(&items)
        } else {
            items.clone()
        };
        self.notice.clear();
        let request = if self.demo {
            None
        } else {
            self.request("triage", json!({"items":items, "until":until}))
        };
        if !self.demo && request.is_none() {
            return;
        }
        if let Some(id) = request {
            self.triage_previews.insert(id, preview.clone());
        }
        // Send only the selected item; preview known thread peers locally so
        // an older status never flashes before the authoritative refresh.
        self.preview_triage(&preview, &until);
        if self.demo {
            self.finish_triage(&preview, Ok(Value::Null));
        }
    }

    fn preview_triage(&mut self, items: &[Value], until: &Value) {
        let queue = self.queue();
        let index = queue
            .iter()
            .position(|row| Some(field(row, "id")) == self.selected.as_deref());
        let moved: HashSet<_> = items.iter().map(|item| field(item, "id")).collect();
        let next = index.and_then(|i| {
            queue[i + 1..]
                .iter()
                .chain(queue[..i].iter().rev())
                .map(|r| field(r, "id"))
                .find(|id| !moved.contains(id))
                .map(str::to_owned)
        });
        let archived_thread = index
            .filter(|&i| until.is_null() && passive_fyi(queue[i]))
            .map(|i| thread_key(queue[i]).to_owned());
        for item in items {
            let mut state = item.clone();
            state["until"] = until.clone();
            self.pending_triage.insert(field(item, "id").into(), state);
        }
        if self
            .selected
            .as_deref()
            .is_some_and(|id| moved.contains(id))
        {
            let next = next.or_else(|| {
                let thread = archived_thread?;
                self.queue()
                    .into_iter()
                    .find(|row| passive_fyi(row) && thread_key(row) == thread)
                    .map(|row| field(row, "id").to_owned())
            });
            if let Some(next) = next {
                let reader_open = self.compact_reader;
                self.select(next);
                self.compact_reader = reader_open;
            } else {
                self.clear_selection();
            }
        }
    }

    fn finish_triage(&mut self, items: &[Value], result: Result<Value, String>) {
        for item in items {
            let id = field(item, "id");
            if let Some(state) = self.pending_triage.remove(id)
                && result.is_ok()
            {
                if state["until"] == "restore" {
                    self.triage.remove(id);
                } else {
                    self.triage.insert(id.into(), state);
                }
            }
        }
        if let Err(error) = result {
            if self.selected.is_none()
                && !self.show_projects && !self.show_sessions
                && let Some(id) = self
                    .queue()
                    .into_iter()
                    .find(|row| items.iter().any(|item| item["id"] == row["id"]))
                    .map(|row| field(row, "id").to_owned())
            {
                let reader_open = self.compact_reader;
                self.select(id);
                self.compact_reader = reader_open;
            }
            self.notice = error;
        }
    }
    fn archive_selected(&mut self) {
        if let Some(item) = self.selected_row().map(read_item) {
            self.archive_item(item);
        }
    }
    fn archive_item(&mut self, item: Value) {
        self.apply_triage(vec![item], Value::Null);
    }
    fn restore_item(&mut self, item: Value) {
        self.apply_triage(vec![item], json!("restore"));
    }
    fn open_snooze(&mut self, group: bool) {
        self.snooze_animated = false;
        if !self.hidden && self.selected.is_some() {
            self.snooze = Some((self.items(group), 0));
        }
    }
    fn confirm_snooze(&mut self, choice: usize) {
        if let Some((items, _)) = self.snooze.take() {
            if let Some(at) = deadline(choice, self.now()) {
                self.apply_triage(items, json!(at.timestamp_millis()))
            } else {
                self.notice = "Could not resolve the local snooze time.".into();
            }
        }
    }
    pub(crate) fn track_scroll(&self, key: impl Into<String>) -> impl Fn(rune::ScrollPos) + 'static {
        let offsets = self.view_scroll.clone();
        let key = key.into();
        let index = self.view_index();
        move |pos| {
            let mut offsets = offsets.borrow_mut();
            if let Some(value) = offsets[index].get_mut(&key) {
                *value = pos.offset[1];
            } else {
                // A workspace has one list and one current reader.
                if key.starts_with("project-reader-") || key.starts_with("sessions-history-") {
                    offsets[index].retain(|k,_| !k.starts_with("project-reader-") && !k.starts_with("sessions-history-"));
                }
                offsets[index].insert(key.clone(), pos.offset[1]);
            }
        }
    }

    fn view_index(&self) -> usize {
        if self.show_sessions { 2 } else { usize::from(self.show_projects) }
    }

    fn switch_view(&mut self, view: u8, tx: &mut rune::Tx) {
        if !(1..=3).contains(&view) { return; }
        let from = self.view_index();
        let to = usize::from(view - 1);
        if from == to { return; }
        tx.instant();
        self.workspace_focus[from] = tx.focused().map(str::to_owned);
        tx.blur();
        self.focus_light = None;
        let returning = self.show_projects && view == 1 && self.has_session_history_origin();
        if view == 3 {
            self.show_sessions = true;
            self.show_projects = false;
            self.snooze = None;
            self.editing = false;
            self.leader = false;
            self.notice.clear();
            self.load_sessions(false);
            self.reconcile_sessions(false);
            sidekick::reconcile(self, tx);
        } else {
            self.switch_workspace(view == 2, tx);
        }
        if !returning {
            for (key, y) in &self.view_scroll.borrow()[to] {
                tx.scroll_to_instant(key.clone(), 0., *y);
            }
            if let Some(key) = self.workspace_focus[to].take() {
                tx.focus_when_shown(key, true);
            }
        }
    }

    fn tab(&mut self, projects_tab: bool) {
        self.show_sessions = false;
        self.notice.clear();
        self.leader = false;
        self.editing = false;
        self.show_projects = projects_tab;
        self.snooze = None;
        if projects_tab {
            projects::prewarm(self);
        } else {
            self.session_history_origin = None;
            self.refresh();
        }
    }
    fn switch_workspace(&mut self, projects_tab: bool, tx: &mut rune::Tx) {
        let origin = if self.show_projects && !projects_tab {
            self.session_history_origin.take()
        } else {
            None
        };
        self.tab(projects_tab);
        if let Some(id) = origin.as_ref()
            && self.selected.as_ref() != Some(id)
            && self
                .rows
                .iter()
                .any(|row| field(row, "id") == id && self.visible(row))
        {
            self.select(id.clone());
        }
        sidekick::reconcile(self, tx);
        if origin.is_some() && self.selected == origin {
            tx.focus_when_shown("reader-session-name", tx.by_keys());
            tx.scroll_into_view("reader-session-name");
        }
    }

    pub(crate) fn has_session_history_origin(&self) -> bool {
        self.session_history_origin.is_some()
    }

    pub(crate) fn return_from_session_history(&mut self, tx: &mut rune::Tx) -> bool {
        if !self.has_session_history_origin() {
            return false;
        }
        tx.instant();
        self.switch_workspace(false, tx);
        true
    }

    fn refresh_tab(&mut self) {
        if self.show_sessions {
            self.load_sessions(true);
            self.refresh();
        } else if self.show_projects {
            projects::refresh(self);
        } else {
            approvals::check(self);
            self.refresh();
        }
    }
    /// Jump from the selected card to its project; snaps like `open_project_request`.
    fn visit_linked_project(&mut self, tx: &mut rune::Tx) {
        if let Some(path) = self
            .selected_row()
            .and_then(local_project_path)
            .map(str::to_owned)
        {
            tx.instant();
            self.tab(true);
            projects::open_path(self, &path);
            sidekick::reconcile(self, tx);
        }
    }
    fn visit_linked_session(&mut self, tx: &mut rune::Tx) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let Some(id) = project_history_session(row) else {
            return;
        };
        let path = field(&row["projects"][0], "path");
        if path.is_empty() {
            self.notice = "No project is linked to this session.".into();
            return;
        }
        let path = path.to_owned();
        tx.instant();
        self.tab(true);
        self.session_history_origin = self.selected.clone();
        projects::open_session_history(self, &path, &id, tx);
        sidekick::reconcile(self, tx);
    }
    fn snapshot(&mut self, data: Value) {
        if let Some(scopes) = data.get("parkedWork")
            && let Ok(scopes) = serde_json::from_value(scopes.clone())
        {
            self.parked_work = scopes;
        }
        self.invalidate_history_prefetch();
        self.synced = Some(self.now());
        self.receipts_known = data["read"].is_array();
        for item in array(&data["read"]) {
            if let Some(rev) = item["revision"].as_i64() {
                self.read.insert((field(&item, "id").to_owned(), rev));
            }
        }
        self.stale = field(&data, "warning").to_owned();
        self.triage = array(&data["triage"])
            .into_iter()
            .map(|t| (field(&t, "id").to_owned(), t))
            .collect();
        self.rows = array(&data["messages"])
            .into_iter()
            .map(|mut row| {
                row["id"] = row["messageID"].clone();
                row["source"] = json!("message");
                row
            })
            .collect();
        for mut form in array(&data["forms"]) {
            form["source"] = json!("native");
            form["priority"] = json!("blocking");
            form["revision"] = json!(1);
            form["title"] = form["sessionTitle"].clone();
            if field(&form, "body").is_empty() {
                form["body"] = json!(form["fields"]
                    .as_array()
                    .and_then(|a| a.first())
                    .and_then(|v| v["description"]
                        .as_str()
                        .or(v["title"].as_str())
                        .or(v["key"].as_str()))
                    .unwrap_or("Answer the session’s question"));
            }
            self.rows.push(form)
        }
        self.approvals
            .merge_snapshot(&mut self.rows, &array(&data["completePermissionSources"]));
        self.loaded = true;
        if self.selected.is_some()
            && !self.selected_row().is_some_and(|r| {
                self.visible(r)
                    || self.restore_selection.is_none()
                        && !self.parked_project_row(r)
                        && self.hidden_state(r).is_none()
                        && cards::retains_delivery_draft(self, r)
            })
        {
            self.reset_selection();
        }
    }

    fn reconcile_saved_selection(&mut self, allow_fallback: bool, authoritative: bool) {
        let Some(saved) = &self.restore_selection else {
            return;
        };
        let queue = self.queue();
        let exact = queue.iter().any(|row| field(row, "id") == saved.id);
        let id = if exact {
            Some(saved.id.clone())
        } else if allow_fallback && self.selected.is_none() {
            // Like queue navigation with no selection: start at the first
            // visible row in queue order. Leave the saved anchor untouched.
            queue.first().map(|row| field(row, "id").to_owned())
        } else {
            None
        };
        if let Some(id) = id.filter(|id| self.selected.as_ref() != Some(id)) {
            self.selection_fallback = !exact;
            self.show_selection(id);
            self.compact_reader = exact;
        }
        if authoritative {
            self.restore_selection = None;
        }
    }

    fn restore_queue(&mut self, saved: cache::SavedQueue) {
        self.snapshot(saved.snapshot);
        self.synced = Some(saved.at);
        self.showing_saved = true;
        self.reconcile_saved_selection(true, false);
    }

    // Coverage is per source: a timed-out host is not an authoritative empty
    // inbox. Never lose its messages, native forms, or archive/snooze state.
    fn apply_live(&mut self, mut data: Value, partial: bool) {
        // Inspect only bridge publications, before merging cached rows or local receipts.
        self.observe_publications(&data, partial);
        if self.show_sessions { self.reconcile_sessions(false); }
        let msg_sources = if partial && data["messages"].is_array() {
            vec![data["sourceID"].clone()]
        } else if partial {
            vec![]
        } else {
            array(&data["completeMessageSources"])
        };
        let form_sources = if partial {
            vec![]
        } else {
            array(&data["completeFormSources"])
        };
        let permission_sources = if partial {
            vec![]
        } else {
            array(&data["completePermissionSources"])
        };
        let message_complete = |row: &Value| covered(row, &msg_sources);
        let form_complete = |row: &Value| {
            covered(
                row,
                if approvals::is_approval(row) {
                    &permission_sources
                } else {
                    &form_sources
                },
            )
        };
        let mut messages = array(&data["messages"]);
        let mut forms = array(&data["forms"]);
        let fresh_forms: HashMap<_, _> = forms
            .iter()
            .enumerate()
            .map(|(index, f)| (field(f, "id").to_owned(), index))
            .collect();
        for row in &self.rows {
            if field(row, "source") == "native" {
                if let Some(&index) = fresh_forms.get(field(row, "id")) {
                    if partial && row["sessionID"] == forms[index]["sessionID"] {
                        forms[index]["projects"] = row["projects"].clone();
                        forms[index]["projectStatus"] = row["projectStatus"].clone();
                    }
                } else if !form_complete(row) {
                    forms.push(row.clone());
                }
            } else if !message_complete(row) {
                messages.push(row.clone());
            }
        }
        let mut triage = array(&data["triage"]);
        triage.extend(
            self.triage
                .values()
                .filter(|row| !message_complete(row))
                .cloned(),
        );
        data["messages"] = json!(messages);
        data["forms"] = json!(forms);
        data["triage"] = json!(triage);

        let synced = self.synced;
        let warning = std::mem::take(&mut self.stale);
        let sources = array(&data["sourceIDs"]);
        if !partial
            && !sources.is_empty()
            && sources
                .iter()
                .all(|id| msg_sources.contains(id) && form_sources.contains(id))
        {
            if let Some(cache) = &self.cache {
                let _ = cache.save(&data, Local::now());
            }
        }
        let authoritative = !partial
            && self.restore_selection.as_ref().is_some_and(|saved| {
                let sources = match saved.kind {
                    cache::SelectionKind::Message => &msg_sources,
                    cache::SelectionKind::Form => &form_sources,
                    cache::SelectionKind::Permission => &permission_sources,
                };
                covers_id(&saved.id, sources)
            });
        self.snapshot(data);
        self.reconcile_saved_selection(!partial || self.showing_saved, authoritative);
        if partial {
            self.synced = synced;
            self.stale = warning;
            // Fence older reads and merge cached activity only for unchanged
            // revisions until the final snapshot revalidates the history.
            self.preview_selected_history();
            // New/changed partial rows have unknown receipt status until the
            // final lookup; confirmed seen revisions remain in `read`.
            self.receipts_known = false;
        } else {
            self.showing_saved = false;
            // Final snapshots also cover reply/receipt-only changes. Fence an
            // older read before asking for the authoritative current history.
            self.history_request = None;
            self.history.clear();
            self.show_thread();
            cards::refresh_checklist(self);
        }
    }
}

fn covered(row: &Value, sources: &[Value]) -> bool {
    covers_id(field(row, "id"), sources)
}

fn covers_id(id: &str, sources: &[Value]) -> bool {
    let Ok(parts) = serde_json::from_str::<Vec<String>>(id) else {
        return false;
    };
    parts.first().is_some_and(|host| {
        sources
            .iter()
            .any(|source| source.as_str() == Some(host.as_str()))
    })
}
pub fn may_close(s: &mut State) -> bool {
    s.sidekick.flush();
    s.quit_after_prompt = false;
    if s.demo
        || !(cards::has_unsaved(s)
            || projects::creation_unsaved(s)
            || projects::followup_unsaved(s)
            || s.sessions.unsaved())
    {
        return true;
    }
    s.leader = false;
    s.help = false;
    s.snooze = None;
    s.close_prompt = true;
    false
}
pub fn may_quit(s: &mut State) -> bool {
    let allowed = may_close(s);
    s.quit_after_prompt = !allowed;
    if allowed {
        crate::sidekick_browser::shutdown(s);
    }
    allowed
}

fn deadline(choice: usize, now: DateTime<Local>) -> Option<DateTime<Local>> {
    if choice == 0 {
        return Some(now + chrono::Duration::hours(1));
    }
    let days = match choice {
        1 => 1,
        2 => 7 - now.weekday().num_days_from_monday() as u64,
        _ => return None,
    };
    let target = now
        .date_naive()
        .checked_add_days(Days::new(days))?
        .and_time(NaiveTime::from_hms_opt(9, 0, 0)?);
    Local.from_local_datetime(&target).earliest()
}
pub fn start(s: &mut State, waker: rune::Waker) {
    s.sidekick.load();
    crate::sidekick_browser::start(s, waker.clone());
    #[cfg(target_os = "macos")]
    {
        s.sidebar_width = opencode_inbox::macos_status::sidebar_width();
    }
    s.cache = cache::QueueCache::configured();
    let saved = s.cache.as_ref().and_then(|cache| cache.load());
    s.settlements = session_settlement::Settlements::load(
        cache::PrivateCache::preferences("settled-sessions-v1"),
    );
    s.load_selection(cache::PrivateCache::configured("selection-v1"));
    s.load_projects(cache::PrivateCache::configured("projects-v1"));
    let backend_error = match Backend::start() {
        Ok(backend) => {
            backend.set_waker(waker);
            s.backend = Some(backend);
            None
        }
        Err(error) => Some(error),
    };
    if let Some(saved) = saved {
        s.restore_queue(saved);
    }
    if let Some(error) = backend_error {
        s.stale = error;
    } else {
        s.refresh();
        projects::prewarm(s);
    }
    s.next_refresh = Some(Instant::now() + Duration::from_secs(10));
}

impl State {
    pub(crate) fn focus_motion_active(&self) -> bool {
        self.window_visible && self.window_focused && !self.close_prompt && !self.help
    }
}

pub fn poll(s: &mut State, visible: bool, tx: &mut rune::Tx) -> bool {
    // Drop or reattach an editor's renderer track even without backend events.
    let redraw = s.editing && s.window_visible != visible;
    poll_at(s, visible, tx, Instant::now()) || redraw
}

fn poll_at(s: &mut State, visible: bool, tx: &mut rune::Tx, now: Instant) -> bool {
    if s.demo {
        s.window_visible = visible;
        return false;
    }
    if visible && !s.window_visible {
        s.next_refresh = Some(now);
    }
    s.window_visible = visible;
    if visible {
        s.ensure_session_status();
    }
    if s.backend.as_ref().is_some_and(Backend::take_invalidated) {
        s.invalidate_history_prefetch();
        s.preview_selected_history();
        if !visible {
            s.schedule_hidden_change();
        } else if s.snapshot_request.is_some() {
            s.changed_during_refresh = true;
        } else {
            s.refresh();
        }
    }
    let events = s.backend.as_ref().map(Backend::drain).unwrap_or_default();
    let mut changed = !events.is_empty();
    if changed && s.show_projects {
        tx.instant();
    }
    for event in events {
        if event.partial {
            if let Some(data) = event.result {
                match s.pending.get(&event.id).map(|(method, _)| method.as_str()) {
                    Some("snapshot.progressive") if !s.refresh_after_pending => {
                        s.apply_live(data, true);
                    }
                    Some("projects.detail") => {
                        projects::receive_local_detail(s, event.id, data, tx);
                    }
                    _ => {}
                }
            }
            continue;
        }
        let Some((method, params)) = s.pending.remove(&event.id) else {
            continue;
        };
        let unknown = event
            .error_detail
            .as_ref()
            .is_some_and(|e| e["outcome"] == "unknown");
        let result = event.error.map_or_else(
            || Ok(event.result.unwrap_or(Value::Null)),
            |error| {
                if unknown && method != "session.history" && !method.starts_with("projects.") {
                    Err(format!("{error} Check the thread before trying again."))
                } else {
                    Err(error)
                }
            },
        );
        match method.as_str() {
            "snapshot.progressive" => {
                s.snapshot_request = None;
                let changed_again = std::mem::take(&mut s.changed_during_refresh);
                if std::mem::take(&mut s.refresh_after_pending) {
                    s.refresh();
                } else {
                    match result {
                        Ok(v) => s.apply_live(v, false),
                        Err(e) => {
                            s.stale = e;
                            s.reconcile_saved_selection(true, false);
                        }
                    }
                    if changed_again {
                        if visible {
                            s.refresh();
                        } else {
                            s.schedule_hidden_change();
                        }
                    }
                }
            }
            "sessions.list" => s.receive_sessions(event.id, result),
            "sessions.send" => sessions::sent(s, event.id, &params, result, unknown),
            "session.history" => {
                let first = s.sessions.history.awaiting_first(event.id);
                projects::received(s, event.id, &method, result);
                if first && s.show_sessions && let Some(id) = &s.sessions.selected {
                    tx.scroll_to_bottom_instant(sessions::history_key(id));
                }
            }
            "history" => {
                s.receive_history(event.id, &params, result);
            }
            "session.status" => {
                s.receive_session_status(event.id, &params, result);
            }
            "markRead" => {
                if let Err(e) = result {
                    for item in array(&params["items"]) {
                        s.read.remove(&(
                            field(&item, "id").into(),
                            item["revision"].as_i64().unwrap_or(1),
                        ));
                    }
                    s.notice = e;
                }
            }
            "triage" => {
                let preview = s
                    .triage_previews
                    .remove(&event.id)
                    .unwrap_or_else(|| array(&params["items"]));
                s.finish_triage(&preview, result);
                s.refresh();
            }
            "session.open" => {
                if let Err(e) = &result {
                    s.notice = e.clone();
                }
                projects::received(s, event.id, &method, result);
            }
            "file.open" => {
                s.notice = match result {
                    Ok(value) if value["opened"] == true => String::new(),
                    Ok(_) => "Inbox service did not confirm the document opened.".into(),
                    Err(error) => error,
                };
            }
            "form.reply" if approvals::owns_reply(s, event.id) => {
                approvals::receive_reply(s, event.id, result, unknown);
            }
            "form.get" if approvals::is_form_id(field(&params, "id")) => {
                approvals::receive_check(s, field(&params, "id"), result);
            }
            "projects.create" => projects::receive_create(s, event.id, result, unknown, tx),
            "projects.session.create" => {
                projects::receive_session_create(s, event.id, result, unknown, tx)
            }
            "projects.followup" => projects::receive_followup(s, event.id, result, unknown),
            "projects.images.import" => projects::receive_images(s, event.id, result),
            m if m.starts_with("projects.") => {
                projects::received(s, event.id, &method, result);
                if m == "projects.detail" {
                    projects::focus_requested_followup(s, tx);
                }
                if matches!(m, "projects.preview" | "projects.list" | "projects.detail") {
                    projects::resolve_session_history(s, tx);
                }
            }
            _ => match result {
                Ok(value) => {
                    // Animate only a confirmed delivery that actually removes a
                    // visible queue row. Refreshes, retries and keyboard input land immediately.
                    let target = params["messageID"].as_str().filter(|id| {
                        visible
                            && !s.show_projects && !s.show_sessions
                            && !s.hidden
                            && !s.include_settled
                            && (method == "reply"
                                || method == "checklist.send" && params["expect"] == "final")
                            && value["status"] == "admitted"
                            && s.rows.iter().any(|r| field(r, "id") == *id && s.visible(r))
                    });
                    cards::received(s, event.id, &method, Ok(value));
                    if !sidekick::embedded_focus(s, tx) {
                        cards::restore_composer_focus(s, tx);
                    }
                    if let Some(id) = target
                        && s.rows.iter().any(|r| field(r, "id") == id && !s.visible(r))
                    {
                        tx.animated();
                        tx.motion_curve(rune::Curve::tween(0.22, crate::graphite::EASE_OUT));
                    }
                }
                Err(_)
                    if method == "checklist.send"
                        && event
                            .error_detail
                            .as_ref()
                            .is_some_and(|v| v["code"] == "checklist_changed") =>
                {
                    cards::checklist_changed(s, event.id);
                }
                Err(message) => cards::received_failure(
                    s,
                    event.id,
                    &method,
                    message,
                    event
                        .error_detail
                        .as_ref()
                        .and_then(|v| v["outcome"].as_str())
                        .unwrap_or("unknown"),
                ),
            },
        }
    }
    if let Some((id, deadline)) = s.snapshot_request
        && now >= deadline
    {
        // Keep any applied partials. A missing final must not block later
        // changes, and a late final cannot replace a newer snapshot.
        s.pending.remove(&id);
        s.snapshot_request = None;
        s.stale = "Inbox refresh timed out.".into();
        s.reconcile_saved_selection(true, false);
        changed = true;
        let changed_again = std::mem::take(&mut s.changed_during_refresh);
        if std::mem::take(&mut s.refresh_after_pending) || changed_again && visible {
            s.next_refresh = Some(now);
        } else if changed_again {
            s.schedule_hidden_change();
        }
    }
    if s.next_refresh.is_some_and(|at| now >= at) {
        if visible && s.show_sessions { s.load_sessions(false); }
        s.next_refresh = Some(now + Duration::from_secs(if s.window_visible { 10 } else { 300 }));
        if s.snapshot_request.is_none() {
            s.refresh();
        } else if !visible {
            s.changed_during_refresh = true;
        }
    }
    if let Some((_, deadline)) = s.snapshot_request {
        tx.wake_after(deadline.saturating_duration_since(now));
    }
    if let Some(next) = s.next_refresh {
        tx.wake_after(next.saturating_duration_since(now));
    }
    let epoch = s.now().timestamp_millis();
    let previous = s.parked_work.len();
    s.parked_work.retain(|work| work.current(epoch));
    changed |= s.parked_work.len() != previous;
    if let Some(next) = s.parked_work.iter().filter_map(|work| work.until).min() {
        tx.wake_after(Duration::from_millis(next.saturating_sub(epoch) as u64));
    }
    // At rest Rune stops drawing. A deadline must wake the poll hook even
    // when the session changes without publishing another Inbox message.
    if visible
        && !s.show_projects && !s.show_sessions
        && s.session_status_request.is_none()
        && let Some(next) = s.session_status_next
    {
        tx.wake_after(next.saturating_duration_since(Instant::now()));
    }
    changed |= crate::sidekick_browser::poll(s, visible);
    crate::sidekick_browser::wake_after(s, tx);
    changed |= cards::annotation::poll(s, tx, now);
    changed | sidekick::poll(s, tx, now)
}
