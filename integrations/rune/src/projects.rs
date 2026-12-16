//! Native project queue and reader. Request IDs fence superseded navigation.
use crate::graphite::FocusLight as _;
use crate::graphite::{self as g, paint, ACCENT, BODY, LINE, SECONDARY, SEGMENT, SELECTED};
use crate::ui::State;
use chrono::{DateTime, Local};
use rune::{col, el, text, Color, El, TextStyle};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
#[cfg(test)]
mod cache_tests;
pub(crate) mod design_fixture;
mod keyboard;
mod layout;
pub(crate) mod work;
pub(crate) use layout::{header, open_control, view};
mod session_actions;
pub use session_actions::{followup_unsaved, pane_paste, receive_followup, receive_images};
mod session_creation;
mod session_history;
pub use session_creation::receive_session_create;
mod new_project;
pub use new_project::{creation_dialog, creation_open, creation_unsaved, receive_create};

#[derive(Clone, Deserialize, Serialize)]
struct Summary {
    path: String,
    name: String,
    status: String,
    open: u64,
    active: u64,
    closed: u64,
    #[serde(default, rename = "activityAt")]
    activity_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    live: Option<Live>,
    #[serde(default, rename = "workState", skip_serializing_if = "Option::is_none")]
    work_state: Option<work::WorkState>,
    #[serde(
        default,
        rename = "parkedUntil",
        skip_serializing_if = "Option::is_none"
    )]
    parked_until: Option<i64>,
}
#[derive(Clone, Deserialize, Serialize)]
struct Live {
    working: u64,
    waiting: u64,
}
#[derive(Clone, Deserialize, Serialize)]
struct Task {
    id: String,
    title: String,
    status: String,
    deps: Vec<String>,
    owners: Vec<String>,
}
#[derive(Clone, Deserialize, Serialize)]
struct Session {
    id: String,
    title: String,
    status: String,
    goal: Option<Goal>,
}
impl Session {
    fn remote_host(&self) -> Option<String> {
        let [source, kind, _] = serde_json::from_str::<[String; 3]>(&self.id).ok()?;
        if kind != "session" || matches!(source.as_str(), "" | "local" | "unknown") {
            return None;
        }
        let host = source.strip_prefix("ssh:").unwrap_or(&source);
        (!host.is_empty()).then(|| host.to_owned())
    }

    fn display_name(&self) -> String {
        g::session_title(self.name())
    }

    fn name(&self) -> &str {
        if self.title.is_empty() {
            &self.id
        } else {
            &self.title
        }
    }
}
#[derive(Clone, Deserialize, Serialize)]
struct Goal {
    status: String,
    objective: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Captain {
    Resolved {
        #[serde(rename = "sessionID")]
        session_id: String,
    },
    None,
    Ambiguous,
    Unavailable {
        reason: Option<String>,
    },
    #[default]
    #[serde(other)]
    Unverified,
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Detail {
    tasks: Vec<Task>,
    sessions: Vec<Session>,
    #[serde(rename = "mainSessionID", skip_serializing_if = "Option::is_none")]
    main_session_id: Option<String>,
    #[serde(default)]
    captain: Captain,
    warning: Option<String>,
    #[serde(
        default,
        rename = "workContext",
        skip_serializing_if = "Option::is_none"
    )]
    work_context: Option<work::WorkContext>,
    // A creation reply confirms the project/session, but does not contain a task snapshot.
    #[serde(skip)]
    provisional: bool,
    // Outlines and disk-restored details are read-only until revalidated.
    #[serde(skip)]
    preview: bool,
    // This snapshot verifies local rows while the same request checks remote hosts.
    #[serde(skip)]
    local_only: bool,
}

impl Detail {
    fn captain_id(&self) -> Option<&str> {
        match &self.captain {
            Captain::Resolved { session_id } => Some(session_id),
            _ => None,
        }
    }
}

const RECENT_LIMIT: usize = 8;

#[derive(Deserialize, Serialize)]
pub(crate) struct SavedProjects {
    at: DateTime<Local>,
    list: Vec<Summary>,
    outlines: HashMap<String, Detail>,
    details: VecDeque<(String, Detail)>,
}

#[derive(Deserialize)]
struct CatalogEntry {
    #[serde(flatten)]
    summary: Summary,
    outline: Option<Detail>,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Tab {
    #[default]
    Tasks,
    Sessions,
}

#[derive(Default)]
pub struct Projects {
    work: work::Controls,
    creation: new_project::Creation,
    list: Vec<Summary>,
    selected: Option<String>,
    detail: Option<Detail>,
    // Keep details and pending reads keyed by path when the reader moves elsewhere.
    recent: VecDeque<(String, Detail)>,
    outlines: HashMap<String, Detail>,
    confirmed_list: Option<Vec<Summary>>,
    confirmed_details: VecDeque<(String, Detail)>,
    list_request: Option<u64>,
    list_preview_request: Option<u64>,
    refresh_after_mutation: bool,
    detail_request: Option<u64>,
    other_details_pending: HashMap<String, u64>,
    open_request: Option<u64>,
    loaded: bool,
    list_error: Option<String>,
    detail_error: Option<String>,
    tab: Tab,
    reader: bool,
    pending_path: Option<String>,
    updated: Option<DateTime<Local>>,
    cursor: Option<String>,
    expanded_closed: HashSet<String>,
    selected_session: Option<String>,
    history: session_history::History,
    captain_followup: Option<String>,
    session_actions: session_actions::Actions,
    session_creation: std::collections::HashMap<String, session_creation::Creation>,
}

fn empty_tasks(p: &Projects) -> bool {
    p.tab == Tab::Tasks
        && p.detail
            .as_ref()
            .is_some_and(|detail| !detail.provisional && !detail.preview && detail.tasks.is_empty())
}

pub fn last_updated(s: &State) -> Option<DateTime<Local>> {
    s.projects.updated
}

pub fn refresh_error(s: &State) -> Option<String> {
    let p = &s.projects;
    p.list_error
        .as_deref()
        .filter(|_| p.loaded)
        .map(|error| {
            format!(
                "Showing saved project list. Refresh to retry: {}",
                g::system_copy(error)
            )
        })
        .or_else(|| {
            p.detail_error
                .as_deref()
                .filter(|_| p.detail.is_some())
                .map(|error| {
                    format!(
                        "Showing saved project details. Refresh to retry: {}",
                        g::system_copy(error)
                    )
                })
        })
}

fn remember(recent: &mut VecDeque<(String, Detail)>, path: String, detail: Detail) {
    recent.retain(|(key, _)| key != &path);
    recent.push_front((path, detail));
    recent.truncate(RECENT_LIMIT);
}

pub(crate) fn restore(s: &mut State, mut saved: SavedProjects) {
    let now = s.now().timestamp_millis();
    saved
        .details
        .retain(|(path, _)| saved.list.iter().any(|entry| entry.path == *path));
    saved.details.truncate(RECENT_LIMIT);
    for (_, detail) in &mut saved.details {
        detail.preview = true;
    }
    let p = &mut s.projects;
    p.list = saved.list.clone();
    p.outlines = saved.outlines;
    p.confirmed_details = saved.details;
    p.loaded = true;
    p.updated = Some(saved.at);
    p.confirmed_list = Some(saved.list);
    if let Some(path) = p
        .list
        .iter()
        .find(|project| !project.group(now).finished())
        .map(|project| project.path.clone())
    {
        choose(s, &path);
        s.projects.reader = false;
    }
}

pub fn prewarm(s: &mut State) {
    load(s, false);
}

pub fn refresh(s: &mut State) {
    load(s, true);
}

fn load(s: &mut State, force: bool) {
    if s.demo {
        if !s.projects.loaded {
            fixture(s);
        }
        s.notice = "Preview · showing sample projects.".into();
        return;
    }
    if s.projects.list_request.is_some() && !force {
        return;
    }
    request_list(s);
    if !s.projects.loaded && s.projects.list_preview_request.is_none() {
        s.projects.list_preview_request = s.request_quiet("projects.preview", json!({}));
    }
    if force {
        // An explicit refresh supersedes the active read even during enrichment.
        s.projects.detail_request = None;
    }
    if let Some(path) = s.projects.selected.clone() {
        request_detail(s, &path);
    }
}

fn request_list(s: &mut State) {
    s.projects.list_error = None;
    s.projects.list_request = s.request_quiet("projects.list", json!({}));
    if s.projects.list_request.is_none() {
        s.projects.list_error = Some("Offline. Connect the bridge, then refresh.".into());
    }
}

/// A mutation has finished. Only a read started after it may reconcile its effects.
pub fn open(s: &mut State) {
    let p = &mut s.projects;
    p.list_preview_request = None;
    p.detail_request = None;
    p.other_details_pending.clear();
    p.refresh_after_mutation = true;
    request_list(s);
}

/// Open the tasks of an attributed project only when it belongs to the catalog.
pub fn open_path(s: &mut State, path: &str) {
    s.projects.pending_path = None;
    s.projects.history.clear();
    if s.projects.tab != Tab::Tasks {
        session_actions::clear_editor_focus(&mut s.projects);
    }
    s.projects.tab = Tab::Tasks;
    if s.demo && !s.projects.loaded {
        fixture(s);
    }
    if !s.projects.list.iter().any(|project| project.path == path) {
        if s.demo {
            missing_project(s, path);
        } else {
            leave_selection(&mut s.projects);
            s.projects.pending_path = Some(path.to_owned());
            s.projects.reader = true;
            prewarm(s);
        }
        return;
    }
    if s.demo {
        choose(s, path);
    } else {
        select(s, path.to_owned());
    }
}

fn missing_project(s: &mut State, path: &str) {
    s.notice = format!("Project {path} is not in the loaded list. Refresh Projects and try again.");
}

pub(crate) fn open_session_history(s: &mut State, path: &str, id: &str, tx: &mut rune::Tx) {
    session_history::open_at(s, path, id, tx);
}

pub(crate) fn clear_session_history(s: &mut State) {
    s.projects.history.clear();
}

pub(crate) fn resolve_session_history(s: &mut State, tx: &mut rune::Tx) {
    session_history::resolve_target(s, tx);
}

fn leave_selection(p: &mut Projects) {
    p.history.clear();
    session_actions::clear_editor_focus(p);
    if let Some(previous) = p.selected.take()
        && p.list.iter().any(|entry| entry.path == previous)
    {
        if let Some(detail) = p.detail.take()
            && !detail.preview
        {
            remember(&mut p.recent, previous.clone(), detail);
        }
        if let Some(id) = p.detail_request.take() {
            p.other_details_pending.insert(previous, id);
        }
    }
    p.detail_request = None;
    p.detail = None;
    p.cursor = None;
    p.selected_session = None;
    p.captain_followup = None;
    p.detail_error = None;
}

fn choose(s: &mut State, path: &str) {
    let p = &mut s.projects;
    if p.selected.as_deref() != Some(path) {
        s.notice.clear();
        leave_selection(p);
        p.detail = p
            .recent
            .iter()
            .position(|(key, _)| key == path)
            .and_then(|at| p.recent.remove(at))
            .map(|(_, detail)| detail)
            .or_else(|| {
                p.confirmed_details
                    .iter()
                    .find(|(key, _)| key == path)
                    .map(|(_, detail)| detail.clone())
            })
            .or_else(|| outline(p, path));
        if let Some(detail) = &mut p.detail
            && let Some(creation) = p.session_creation.get_mut(path)
        {
            creation.reconcile(detail);
        }
        p.detail_request = p.other_details_pending.remove(path);
    }
    p.selected = Some(path.to_owned());
    p.reader = true;
}

fn select(s: &mut State, path: String) {
    choose(s, &path);
    request_detail(s, &path);
}

fn request_detail(s: &mut State, path: &str) {
    if s.projects.detail_request.is_some() {
        return;
    }
    s.projects.detail_error = None;
    s.projects.detail_request = s.request_quiet("projects.detail", json!({"path":path}));
    if s.projects.detail_request.is_none() {
        s.projects.detail_error = Some("Offline. Connect the bridge, then refresh.".into());
    }
}

fn outline(p: &Projects, path: &str) -> Option<Detail> {
    let mut detail = p.outlines.get(path)?.clone();
    detail.preview = true;
    Some(detail)
}

fn showing_preview(s: &State) -> bool {
    s.projects
        .detail
        .as_ref()
        .is_some_and(|detail| detail.preview)
}

pub(crate) fn sidekick_session(s: &State) -> Option<(&str, &str)> {
    let p = &s.projects;
    if !s.show_projects || !p.reader || p.tab != Tab::Sessions || showing_preview(s) {
        return None;
    }
    let session = keyboard::recipient(p)?;
    keyboard::local_session(session).then_some((&session.id, session.name()))
}

pub(crate) fn reader_open(s: &State) -> bool {
    s.projects.reader
}

pub(crate) fn sidekick_open_hint(s: &State) -> Option<&'static str> {
    keyboard::sidekick_target(s).ok().map(|(_, hint)| hint)
}

pub(crate) fn sidekick_open_name(s: &State) -> Option<&str> {
    keyboard::sidekick_target(s)
        .ok()
        .map(|(session, _)| session.name())
}

pub(crate) fn sidekick_reason(s: &State) -> Option<&str> {
    (s.show_projects && s.projects.reader)
        .then(|| keyboard::sidekick_target(s).err())
        .flatten()
}

pub(crate) fn select_sidekick_target(s: &mut State) -> bool {
    let Ok((session, _)) = keyboard::sidekick_target(s) else {
        return false;
    };
    let id = session.id.clone();
    keyboard::select_session(s, &id);
    true
}

pub(crate) fn focus_sidekick_origin(s: &mut State, tx: &mut rune::Tx) {
    keyboard::focus_reader(s, tx);
}

pub fn keyboard(s: &mut State, input: &str, tx: &mut rune::Tx) -> bool {
    if showing_preview(s)
        && s.projects.reader
        && (matches!(input, "o" | "send") || input == "i" && s.projects.tab == Tab::Sessions)
    {
        return false;
    }
    keyboard::keyboard(s, input, tx)
}

pub fn key_hints(s: &State) -> Vec<(&'static str, &'static str)> {
    let mut hints = keyboard::key_hints(s);
    if showing_preview(s) && s.projects.reader && !work::menu_open(s) {
        hints.retain(|(key, _)| {
            matches!(
                *key,
                "j/k" | "g/G" | "h / Esc" | "t" | "m" | "l" | "Ctrl-X r" | "z" | "d" | "x" | "b"
            ) || (*key == "l / Enter" && s.projects.tab == Tab::Tasks)
        });
    }
    hints
}

pub fn send_followup(s: &mut State) -> bool {
    !showing_preview(s) && !work::menu_open(s) && session_actions::send_followup(s)
}
pub(crate) fn focus_requested_followup(s: &mut State, tx: &mut rune::Tx) {
    keyboard::focus_requested_followup(s, tx);
}

fn open_session(s: &mut State, id: String) {
    if showing_preview(s)
        || !s.projects.detail.as_ref().is_some_and(|detail| {
            detail.sessions.iter().any(|session| session.id == id)
                || detail.tasks.iter().any(|task| task.owners.contains(&id))
        })
    {
        return;
    }
    if s.projects.open_request.is_some() {
        s.notice = "A session is already opening…".into();
        return;
    }
    if s.demo {
        s.notice = "Preview · sample sessions cannot be opened.".into();
        return;
    }
    s.projects.open_request = s.request("session.open", json!({"sessionID":id}));
    s.notice = if s.projects.open_request.is_some() {
        "Opening originating session…"
    } else {
        "Offline. Connect the bridge to open this session."
    }
    .into();
}

pub fn received(s: &mut State, id: u64, method: &str, result: Result<Value, String>) {
    match method {
        "projects.work.change" | "projects.context.change" => work::receive(s, id, method, result),
        "projects.preview" if s.projects.list_preview_request == Some(id) => {
            s.projects.list_preview_request = None;
            if !s.projects.loaded
                && let Ok(list) = result.and_then(decode::<Vec<CatalogEntry>>)
            {
                apply_catalog(s, list, false);
            }
        }
        "projects.list" if s.projects.list_request == Some(id) => {
            s.projects.list_request = None;
            match result.and_then(decode::<Vec<CatalogEntry>>) {
                Ok(list) => apply_catalog(s, list, true),
                Err(e) => s.projects.list_error = Some(e),
            }
        }
        "session.history" => session_history::receive(s, id, result),
        "projects.detail" => receive_detail(s, id, result.and_then(decode::<Detail>), false),
        "session.open" if s.projects.open_request == Some(id) => {
            s.projects.open_request = None;
            s.notice = match result {
                Ok(_) => String::new(),
                Err(e) => format!("Could not open session: {}", g::system_copy(&e)),
            };
        }
        _ => {}
    }
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}

fn apply_catalog(s: &mut State, entries: Vec<CatalogEntry>, confirmed: bool) {
    let now = s.now().timestamp_millis();
    let mut list = Vec::with_capacity(entries.len());
    let mut outlines = HashMap::new();
    for entry in entries {
        if let Some(outline) = entry.outline {
            outlines.insert(entry.summary.path.clone(), outline);
        }
        list.push(entry.summary);
    }
    list.sort_by_key(|project| std::cmp::Reverse(project.activity_at));
    let p = &mut s.projects;
    let contains = |path: &str| list.iter().any(|project| project.path == path);
    let path = if let Some(requested) = &p.pending_path {
        contains(requested).then(|| requested.clone())
    } else if let Some(selected) = &p.selected {
        contains(selected).then(|| selected.clone())
    } else {
        list.iter()
            .find(|project| !project.group(now).finished())
            .map(|project| project.path.clone())
    };
    if confirmed {
        p.list_preview_request = None;
        p.recent.retain(|(path, _)| contains(path));
        p.confirmed_details.retain(|(path, _)| contains(path));
        p.other_details_pending.retain(|path, _| contains(path));
        p.list_error = None;
    }
    // Both catalog reads confirm pj membership and outlines. Only the full
    // read supplies final ordering; a cold preview cannot overwrite it.
    p.updated = Some(Local::now());
    p.confirmed_list = Some(list.clone());
    let refresh = confirmed && std::mem::take(&mut p.refresh_after_mutation);
    let changed = p.selected != path;
    p.list = list;
    p.outlines = outlines;
    p.loaded = true;
    if let Some(path) = path {
        p.pending_path = None;
        if changed || refresh {
            let reader = p.reader;
            let target = p.history.take_target_for(&path);
            select(s, path);
            s.projects.history.restore_target(target);
            s.projects.reader = reader;
        } else if p.detail.is_none() {
            p.detail = outline(p, &path);
        }
    } else {
        leave_selection(p);
        if confirmed && let Some(requested) = p.pending_path.take() {
            missing_project(s, &requested);
        }
    }
    save(s);
}

pub(crate) fn receive_local_detail(s: &mut State, id: u64, value: Value, tx: &mut rune::Tx) {
    let focused_session = s.projects.detail_request == Some(id)
        && s.projects.tab == Tab::Sessions
        && tx
            .focused()
            .is_some_and(|key| key.starts_with("project-session-"));
    receive_detail(s, id, decode::<Detail>(value), true);
    if focused_session
        && !s.projects.history.has_target()
        && s.projects
            .detail
            .as_ref()
            .is_some_and(|detail| detail.local_only)
    {
        keyboard::focus_reader(s, tx);
    }
    resolve_session_history(s, tx);
}

fn receive_detail(s: &mut State, id: u64, result: Result<Detail, String>, partial: bool) {
    let p = &mut s.projects;
    let active = p.detail_request == Some(id);
    let path = if active {
        if !partial {
            p.detail_request = None;
        }
        p.selected.clone()
    } else {
        let path = p
            .other_details_pending
            .iter()
            .find(|(_, request)| **request == id)
            .map(|(path, _)| path.clone());
        if !partial && let Some(path) = &path {
            p.other_details_pending.remove(path);
        }
        path
    };
    let Some(path) = path else { return };
    let mut detail = match result {
        Ok(detail) => detail,
        Err(error) => {
            if active && !partial {
                p.detail_error = Some(error);
            }
            return;
        }
    };
    if partial {
        detail.local_only = true;
        detail.captain = Captain::Unverified;
    } else {
        remember(&mut p.confirmed_details, path.clone(), detail.clone());
    }
    if let Some(creation) = p.session_creation.get_mut(&path) {
        creation.reconcile(&mut detail);
    }
    if active {
        if !partial {
            p.history.retain_session(&detail);
        }
        // Keep the currently addressed follow-up even if live results reorder sessions.
        let previous = p.selected_session.as_ref().or_else(|| {
            let detail = p.detail.as_ref().filter(|detail| !detail.preview)?;
            if p.tab != Tab::Sessions {
                return None;
            }
            keyboard::default_session(detail).map(|session| &session.id)
        });
        let reading_outline = partial && p.detail.as_ref().is_some_and(|detail| detail.preview);
        let recipient = previous
            .filter(|id| {
                !reading_outline && detail.sessions.iter().any(|session| session.id == **id)
            })
            .or_else(|| {
                if p.tab != Tab::Sessions {
                    return None;
                }
                keyboard::default_session(&detail).map(|session| &session.id)
            })
            .cloned();
        let changed_recipient = match p.tab {
            Tab::Tasks => p.detail.as_ref().and_then(Detail::captain_id) != detail.captain_id(),
            Tab::Sessions => previous != recipient.as_ref(),
        };
        if changed_recipient {
            session_actions::clear_editor_focus(p);
        }
        if p.reader && p.tab == Tab::Sessions {
            p.cursor = recipient.as_deref().map(keyboard::session_key);
        }
        p.selected_session = recipient;
        p.detail = Some(detail);
        p.detail_error = None;
    } else {
        remember(&mut p.recent, path, detail);
    }
    if !partial {
        save(s);
    }
}

fn save(s: &State) {
    let p = &s.projects;
    if let (Some(at), Some(list)) = (p.updated, &p.confirmed_list) {
        let details = p
            .confirmed_details
            .iter()
            .filter(|(path, _)| list.iter().any(|entry| entry.path == *path))
            .cloned()
            .collect();
        s.save_projects(&SavedProjects {
            at,
            list: list.clone(),
            outlines: p.outlines.clone(),
            details,
        });
    }
}

fn label(value: &str) -> String {
    value.replace(['_', '-'], " ")
}
fn small(value: impl Into<String>) -> El {
    text(value.into())
        .font(TextStyle::new(12.5, 400.))
        .color(paint(SECONDARY))
        .wrap_anywhere()
}
fn button(key: impl Into<String>, title: impl Into<String>, primary: bool) -> El {
    let title = title.into();
    let mut control = col()
        .key(key)
        .self_start()
        .min_w(0.)
        .min_h(28.)
        .center()
        .role("button")
        .label(&title)
        .focusable(true)
        .press_on_return()
        .px(10.)
        .py(6.)
        .radius(4.)
        .frame_motion(rune::Anim::INSTANT)
        .focus_light()
        .child(
            text(title)
                .font(TextStyle::new(12.5, 550.).lh(16.))
                .wrap_anywhere()
                .color(paint(if primary { g::ON_PRIMARY } else { BODY })),
        );
    if primary {
        let fill = paint(g::PRIMARY);
        control = control
            .fill(fill)
            .hover_fill(fill.mix(Color::BLACK, 0.1))
            .press_fill(fill.mix(Color::BLACK, 0.18));
    } else {
        control = control
            .fill(paint(g::WELL))
            .border(1., paint(LINE))
            .hover_fill(paint(SELECTED))
            .press_fill(paint(SEGMENT));
    }
    control
}

/// The inset separator is painted without taking a point from the adjacent rows.
fn seam(left: f32, right: f32, tone: g::Tone) -> El {
    el().h(1.)
        .fill(paint(tone))
        .pin(Some(left), None, Some(right), Some(0.))
        .a11y_hidden()
}

fn task_rank(task: &Task) -> u8 {
    match task.status.as_str() {
        "in_progress" | "in-progress" => 0,
        "closed" | "done" => 2,
        _ => 1,
    }
}
/// Synthetic data only. No private project/session information or bridge traffic.
pub fn fixture(s: &mut State) {
    s.projects = Projects {
        loaded: true,
        updated: Some(s.now()),
        selected: Some("projects/native-demo".into()),
        list: serde_json::from_value(json!([
            {"path":"projects/native-demo","name":"Native workspace","status":"in-progress","open":2,"active":1,"closed":1},
            {"path":"projects/release-demo","name":"Release preparation","status":"waiting","open":2,"active":0,"closed":3}
        ])).unwrap(),
        detail: Some(serde_json::from_value(json!({
            "tasks":[
                {"id":"demo-1","title":"Agree on the native interaction model","status":"closed","deps":[],"owners":[]},
                {"id":"demo-2","title":"Build the project reader","status":"in_progress","deps":["demo-1"],"owners":["demo:ses_builder"]},
                {"id":"demo-3","title":"Verify keyboard and narrow-window navigation","status":"open","deps":["demo-2"],"owners":["demo:ses_review"]},
                {"id":"demo-4","title":"Prepare the release checklist","status":"open","deps":["demo-1","external-review"],"owners":[]}
            ],
            "mainSessionID":"demo:ses_builder",
            "captain":{"status":"resolved","sessionID":"demo:ses_builder"},
            "sessions":[
                {"id":"demo:ses_builder","title":"Build the native project reader","status":"working","goal":{"status":"active","objective":"Deliver keyboard-accessible project sessions and follow-ups."}},
                {"id":"demo:ses_review","title":"Review interaction details","status":"waiting"},
                {"id":"demo:ses_notes","title":"Capture implementation notes","status":"idle"}
            ]
        })).unwrap()),
        ..Default::default()
    };
}

pub fn fixture_sessions(s: &mut State) {
    fixture(s);
    s.projects.tab = Tab::Sessions;
    s.projects.reader = true;
}

pub(crate) fn fixture_sidekick_sessions(s: &mut State, selected_id: &str) -> String {
    fixture_sessions(s);
    s.show_projects = true;
    let detail = s.projects.detail.as_mut().unwrap();
    let captain = json!(["local", "session", "ses_Captain"]).to_string();
    detail.main_session_id = Some(captain.clone());
    detail.captain = Captain::Resolved {
        session_id: captain.clone(),
    };
    detail.sessions[0].id = captain.clone();
    detail.sessions[0].title = "Captain: Native workspace".into();
    detail.sessions[1].id = selected_id.to_owned();
    detail.sessions[2].id = json!(["ssh:example-host", "session", "ses_Remote"]).to_string();
    detail.sessions[2].title = "Review on example-host".into();
    detail.sessions[2].status = "unknown".into();
    detail.sessions.push(Session {
        id: json!(["unknown", "session", "ses_Unknown"]).to_string(),
        title: "Unverified session host".into(),
        status: "unknown".into(),
        goal: None,
    });
    detail.work_context = Some(work::WorkContext::default());
    detail.tasks[1].owners = vec![detail.sessions[2].id.clone(), selected_id.to_owned()];
    detail.tasks[2].owners = vec![detail.sessions[2].id.clone(), detail.sessions[3].id.clone()];
    keyboard::select_session(s, selected_id);
    captain
}

pub fn fixture_empty_tasks(s: &mut State) {
    fixture(s);
    s.projects.reader = true;
    let project = &mut s.projects.list[0];
    project.open = 0;
    project.active = 0;
    project.closed = 0;
    s.projects.detail = Some(Detail::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn press(rt: &mut rune::Runtime<State>, key: rune::Key) {
        rt.key(rune::KeyEvent {
            key,
            mods: Default::default(),
        });
        rt.frame(1. / 60.);
    }

    pub(super) fn letter(rt: &mut rune::Runtime<State>, key: &str) {
        press(rt, rune::Key::Text(key.into()));
    }

    #[test]
    fn needs_you_cards_support_keyboard_and_mouse_round_trips() {
        for width in [560., 1080.] {
            let path = "projects/native-demo";
            let mut s = State::default();
            fixture_empty_tasks(&mut s);
            s.demo = true;
            s.show_projects = true;
            s.projects.reader = false;
            s.projects.detail.as_mut().unwrap().work_context = Some(work::WorkContext::default());
            let now = s.now().timestamp_millis();
            s.rows = vec![
                json!({"id":"decision","source":"message","priority":"blocking","disposition":"open",
                    "body":"Pick a release date", "createdAt":now - 3_900_000,
                    "projects":[{"path":path}],"card":{"kind":"decision"}}),
                json!({"id":"review","source":"message","priority":"async","disposition":"open",
                    "body":"Review the release notes", "createdAt":now - 1_530_000,
                    "projects":[{"path":path}],"card":{"kind":"review"}}),
            ];
            let mut rt =
                rune::Runtime::new(s, crate::ui::view, (width, 800.), rune::Env::default());
            rt.frame(0.);
            letter(&mut rt, "l");
            assert_eq!(rt.presented_focus_key(), Some(work::GOAL));
            letter(&mut rt, "j");
            assert_eq!(rt.presented_focus_key(), Some(work::FEAR));
            letter(&mut rt, "j");
            assert_eq!(rt.presented_focus_key(), Some("project-request-decision"));
            assert!(key_hints(&rt.state).contains(&("l / Enter", "Open Inbox card")));
            let right_edge = |key: &str| {
                let [x, _, w, _] = rt.presented(key).unwrap().0;
                x + w
            };
            for (id, elapsed) in [("decision", "1h"), ("review", "25m")] {
                assert!(rt.find(&format!("project-request-type-{id}")).is_some());
                let age_key = format!("project-request-age-{id}");
                assert!(rt.elements().iter().any(|e| {
                    e.key.as_deref() == Some(&age_key) && e.text.as_deref() == Some(elapsed)
                }));
                assert_eq!(
                    right_edge(&age_key),
                    right_edge(&format!("project-request-{id}"))
                );
            }
            letter(&mut rt, "j");
            assert_eq!(rt.presented_focus_key(), Some("project-request-review"));
            letter(&mut rt, "k");
            press(&mut rt, rune::Key::Enter);
            assert!(!rt.state.show_projects);
            assert_eq!(rt.state.selected.as_deref(), Some("decision"));
            assert!(rt.find("reader-pane").is_some());

            letter(&mut rt, "2");
            assert!(rt.state.show_projects && rt.state.projects.reader);
            assert_eq!(rt.state.projects.selected.as_deref(), Some(path));
            letter(&mut rt, "j");
            assert_eq!(rt.presented_focus_key(), Some("project-request-review"));
            letter(&mut rt, "l");
            assert!(!rt.state.show_projects);
            assert_eq!(rt.state.selected.as_deref(), Some("review"));

            letter(&mut rt, "2");
            let (x, y) = rt.find("project-request-decision").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.);
            assert!(!rt.state.show_projects);
            assert_eq!(rt.state.selected.as_deref(), Some("decision"));
            letter(&mut rt, "2");
            assert_eq!(rt.state.projects.selected.as_deref(), Some(path));
        }
    }

    #[test]
    fn sessions_show_main_badge_only_for_designated_id() {
        let mut s = State::default();
        fixture_sessions(&mut s);
        let mut rt = rune::Runtime::new(s, view, (1080., 860.), rune::Env::default());
        rt.frame(1.);
        assert!(rt.find("main-session-demo:ses_builder").is_some());
        assert!(rt.find("main-session-demo:ses_review").is_none());
        rt.update(|s, _| {
            s.projects.detail.as_mut().unwrap().main_session_id = None;
        });
        rt.frame(1.);
        assert!(rt.find("main-session-demo:ses_builder").is_none());
    }

    #[test]
    fn captain_first_refresh_preserves_the_focused_non_captain() {
        let mut s = State::default();
        fixture_sessions(&mut s);
        s.show_projects = true;
        s.projects.detail.as_mut().unwrap().captain = decode(json!({
            "status":"resolved","sessionID":"demo:ses_notes"
        }))
        .unwrap();
        let mut rt = rune::Runtime::new(s, crate::ui::view, (1080., 860.), rune::Env::default());
        rt.frame(0.);
        let notes = "project-session-demo:ses_notes";
        let builder = "project-session-demo:ses_builder";
        let review = "project-session-demo:ses_review";
        assert!(rt.find(notes).unwrap().1 < rt.find(builder).unwrap().1);
        assert!(rt.find(builder).unwrap().1 < rt.find(review).unwrap().1);
        assert!(rt.find("captain-session-demo:ses_notes").is_some());
        assert!(rt.find("captain-session-demo:ses_builder").is_none());
        assert!(rt.find("main-session-demo:ses_builder").is_some());
        letter(&mut rt, "g");
        assert_eq!(rt.presented_focus_key(), Some(notes));
        letter(&mut rt, "j");
        assert_eq!(rt.presented_focus_key(), Some(builder));
        rt.update(|s, tx| {
            tx.instant();
            s.projects.detail_request = Some(42);
            let mut refreshed = s.projects.detail.clone().unwrap();
            refreshed.sessions.reverse();
            refreshed.main_session_id = None;
            refreshed.captain = Captain::Resolved {
                session_id: "demo:ses_review".into(),
            };
            received(
                s,
                42,
                "projects.detail",
                Ok(serde_json::to_value(refreshed).unwrap()),
            );
        });
        rt.frame(0.);
        assert!(rt.find(review).unwrap().1 < rt.find(notes).unwrap().1);
        assert_eq!(rt.presented_focus_key(), Some(builder));
        assert_eq!(
            rt.state.projects.selected_session.as_deref(),
            Some("demo:ses_builder")
        );
        assert!(rt.find("captain-session-demo:ses_review").is_some());
        assert!(rt.find("captain-session-demo:ses_notes").is_none());
    }

    #[test]
    fn refreshing_loaded_projects_keeps_rows_stationary() {
        for (tab, key) in [
            (Tab::Tasks, "project-task-demo-2"),
            (Tab::Sessions, "project-session-demo:ses_builder"),
        ] {
            let mut s = State::default();
            fixture(&mut s);
            s.projects.tab = tab;
            let mut rt = rune::Runtime::new(s, view, (1080., 760.), rune::Env::default());
            rt.frame(1.);
            let positions = |rt: &rune::Runtime<State>| {
                ["project-projects/native-demo", key].map(|key| rt.presented(key).unwrap())
            };
            let before = positions(&rt);
            rt.update(|s, _| {
                s.projects.list_request = Some(7);
                s.projects.detail_request = Some(8);
            });
            for dt in [0., 0.125, 1.] {
                rt.frame(dt);
                assert_eq!(positions(&rt), before);
            }
            rt.update(|s, _| {
                received(s, 7, "projects.list", Err("offline".into()));
                received(s, 8, "projects.detail", Err("offline".into()));
            });
            assert!(refresh_error(&rt.state)
                .unwrap()
                .contains("Refresh to retry"));
            for dt in [0., 0.125, 1.] {
                rt.frame(dt);
                assert_eq!(positions(&rt), before);
            }
        }
    }

    #[test]
    fn revisiting_a_project_shows_only_its_last_loaded_details_until_revalidated() {
        let mut s = State::default();
        fixture(&mut s);
        select(&mut s, "projects/release-demo".into());
        assert!(s.projects.detail.is_none());
        s.projects.detail_request = Some(1);
        received(
            &mut s,
            1,
            "projects.detail",
            Ok(json!({"tasks":[],"sessions":[]})),
        );
        select(&mut s, "projects/native-demo".into());
        assert_eq!(s.projects.detail.as_ref().map(|d| d.tasks.len()), Some(4));
        select(&mut s, "projects/release-demo".into());
        assert_eq!(s.projects.detail.as_ref().map(|d| d.tasks.len()), Some(0));
    }

    #[test]
    fn keyboard_enters_project_and_jumps_to_preferred_task_session() {
        let mut s = State::default();
        fixture(&mut s);
        s.demo = true;
        s.projects.detail.as_mut().unwrap().tasks[1].owners = [
            "demo:missing",
            "demo:ses_builder",
            "demo:ses_notes",
            "demo:ses_review",
        ]
        .map(str::to_owned)
        .to_vec();
        let mut rt =
            rune::Runtime::new(s, crate::ui::view, (1080., 760.), rune::Env::new(false, 1.));
        rt.frame(0.);
        letter(&mut rt, "2");
        assert!(rt.find("projects-panel").is_some());
        letter(&mut rt, "g");
        assert_eq!(
            rt.presented_focus_key(),
            Some("project-projects/native-demo")
        );
        letter(&mut rt, "j");
        assert!(!rt.state.projects.reader);
        assert_eq!(
            rt.state.projects.selected.as_deref(),
            Some("projects/release-demo")
        );
        assert!(rt.state.projects.detail_request.is_none());
        letter(&mut rt, "g");
        press(&mut rt, rune::Key::Enter);
        assert!(rt.state.projects.reader);
        assert_eq!(rt.presented_focus_key(), Some("project-task-demo-2"));
        press(&mut rt, rune::Key::Enter);
        assert!(rt.state.projects.tab == Tab::Sessions);
        assert_eq!(
            rt.presented_focus_key(),
            Some("project-session-demo:ses_review")
        );
        assert_eq!(
            rt.state.projects.selected_session.as_deref(),
            Some("demo:ses_review")
        );
        assert!(rt
            .elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("project-followup-recipient")
                && e.text.as_deref() == Some("Review interaction details")));
        assert_ne!(
            rt.state.notice,
            "Preview · sample sessions cannot be opened."
        );
        press(&mut rt, rune::Key::Enter);
        assert!(rt.state.notice.starts_with("Preview"));
        assert!(rt.state.projects.open_request.is_none());
        letter(&mut rt, "i");
        assert_eq!(
            rt.presented_focus_key(),
            Some("project-followup-demo:ses_review")
        );
        press(&mut rt, rune::Key::Escape);
        assert_eq!(
            rt.presented_focus_key(),
            Some("project-session-demo:ses_review")
        );
        letter(&mut rt, "G");
        assert_eq!(
            rt.presented_focus_key(),
            Some("project-session-demo:ses_notes")
        );
        letter(&mut rt, "t");
        assert_eq!(rt.presented_focus_key(), Some("project-task-demo-2"));
        letter(&mut rt, "h");
        assert_eq!(
            rt.presented_focus_key(),
            Some("project-projects/native-demo")
        );
    }

    #[test]
    fn compact_demo_catalog_browses_without_entering_the_reader() {
        let mut s = State::default();
        fixture(&mut s);
        s.demo = true;
        let mut rt =
            rune::Runtime::new(s, crate::ui::view, (640., 600.), rune::Env::new(false, 1.));
        rt.frame(0.);
        letter(&mut rt, "2");
        for key in ["g", "j", "k", "G", "g"] {
            letter(&mut rt, key);
        }
        assert!(!rt.state.projects.reader);
        assert!(rt.find("projects-panel").is_none());
        assert!(rt.state.projects.detail_request.is_none());
        letter(&mut rt, "l");
        assert!(rt.state.projects.reader);
        assert_eq!(rt.presented_focus_key(), Some("project-task-demo-2"));
        letter(&mut rt, "l");
        assert_eq!(
            rt.presented_focus_key(),
            Some("project-session-demo:ses_builder")
        );
        letter(&mut rt, "h");
        assert!(!rt.state.projects.reader);
        assert_eq!(
            rt.presented_focus_key(),
            Some("project-projects/native-demo")
        );
    }

    #[test]
    fn tasks_to_deduplicates_captain_and_uses_the_bridge_unavailable_reason() {
        let mut s = State::default();
        design_fixture::workplace(&mut s);
        let mut rt = rune::Runtime::new(s, crate::ui::view, (1080., 760.), Default::default());
        rt.frame(0.);
        assert!(rt.elements().iter().any(|e| {
            e.key.as_deref() == Some("project-followup-recipient")
                && e.text.as_deref() == Some("Stream · Unstuck release")
        }));

        let reason = "The remote captain’s membership in this project could not be verified.";
        rt.update(|s, _| {
            s.projects.detail.as_mut().unwrap().captain =
                serde_json::from_value(json!({"status":"unavailable","reason":reason})).unwrap();
        });
        rt.frame(0.);
        let expected = g::system_copy(reason);
        for key in ["project-captain-unavailable", "footer-notice"] {
            assert!(rt.elements().iter().any(|e| {
                e.key.as_deref() == Some(key) && e.text.as_deref() == Some(expected.as_str())
            }));
        }
        assert!(rt.find("project-followup-recipient").is_none());
    }

    #[test]
    fn resolved_remote_captain_is_addressable_in_tasks_but_has_no_local_terminal() {
        let mut s = State::default();
        design_fixture::workplace(&mut s);
        let id = r#"["ssh:home","session","ses_Captain"]"#;
        let detail = s.projects.detail.as_mut().unwrap();
        detail.captain =
            serde_json::from_value(json!({"status":"resolved","sessionID":id})).unwrap();
        detail.sessions.last_mut().unwrap().id = id.into();

        let mut rt = rune::Runtime::new(s, crate::ui::view, (1080., 760.), Default::default());
        rt.frame(0.);
        assert!(sidekick_open_hint(&rt.state).is_none());
        assert_eq!(
            sidekick_reason(&rt.state),
            Some("The Stream session is not on this Mac.")
        );
        letter(&mut rt, "o");
        assert!(rt.state.projects.tab == Tab::Tasks);
        assert!(rt.find("sidekick-content").is_none());
        assert!(rt.elements().iter().any(|e| {
            e.key.as_deref() == Some("project-followup-recipient")
                && e.text.as_deref() == Some("Stream · Unstuck release")
        }));
        letter(&mut rt, "i");
        assert!(rt.elements().iter().any(|e| {
            e.key.as_deref() == Some("project-followup-host") && e.text.as_deref() == Some("Home")
        }));
        let draft = format!("project-captain-followup-{id}");
        assert_eq!(rt.presented_focus_key(), Some(draft.as_str()));
        press(&mut rt, rune::Key::Escape);
        letter(&mut rt, "m");
        let host = format!("project-session-{id}-host");
        assert!(rt.find(&host).is_some());
        assert!(rt
            .elements()
            .iter()
            .any(|e| { e.path.contains(&host) && e.text.as_deref() == Some("Home") }));
        assert!(rt.find("project-followup-recipient").is_none());
    }

    #[test]
    fn keyboard_open_uses_offline_feedback_and_pending_request_guard() {
        let mut s = State::default();
        let selected = json!(["local", "session", "ses_Reviewer"]).to_string();
        fixture_sidekick_sessions(&mut s, &selected);
        let mut tx = rune::Tx::default();
        assert!(!keyboard(&mut s, "retry-load", &mut tx));
        s.projects.detail_request = Some(12);
        assert!(!keyboard(&mut s, "retry-load", &mut tx));
        s.projects.detail_request = None;
        keyboard(&mut s, "g", &mut tx);
        keyboard(&mut s, "open-external", &mut tx);
        assert!(s.notice.starts_with("Offline"));
        s.projects.open_request = Some(99);
        keyboard(&mut s, "open-external", &mut tx);
        assert_eq!(s.projects.open_request, Some(99));
        assert!(s.notice.contains("already opening"));
        s.projects.detail_error = Some("failed".into());
        keyboard(&mut s, "retry-load", &mut tx);
        assert!(s
            .projects
            .detail_error
            .as_deref()
            .unwrap()
            .starts_with("Offline"));
        assert!(!keyboard(&mut s, "Enter", &mut tx));
    }

    #[test]
    fn graphite_projects_geometry() {
        for dark in [false, true] {
            let mut s = State::default();
            design_fixture::tasks(&mut s);
            let mut rt =
                rune::Runtime::new(s, crate::ui::view, (1080., 760.), rune::Env::new(dark, 2.));
            rt.frame(0.);
            let rect = |rt: &rune::Runtime<State>, key| {
                rt.presented(key).unwrap_or_else(|| panic!("{key}")).0
            };
            for (key, expected) in [
                ("projects-panel", [340., 44., 740., 684.]),
                ("projects-open-session", [1008., 8., 32., 28.]),
                ("refresh", [1042., 8., 32., 28.]),
                ("project-task-tsk-0101", [348., 84., 724., 70.]),
                ("project-task-tsk-0102", [348., 190., 724., 32.]),
                ("project-task-tsk-0105", [348., 286., 724., 50.]),
                ("project-task-tsk-0106", [348., 336., 724., 52.]),
                ("project-tasks-closed", [348., 396., 724., 32.]),
            ] {
                assert_eq!(rect(&rt, key), expected, "{key}");
            }
            let at_right = |r: [f32; 4]| r[0] + r[2];
            assert_eq!(at_right(rect(&rt, "projects-switch")), 992.);
            for key in ["project-task-tsk-0101-id", "project-task-tsk-0106-id"] {
                assert_eq!(at_right(rect(&rt, key)), 1064.);
                assert_eq!(rect(&rt, key)[3], 20.);
            }
            assert!(rt.find("project-task-tsk-0108").is_none());
            assert!(rt.find("project-followup-shell").is_none());
            rt.update(|s, _| design_fixture::sessions(s));
            rt.frame(0.);
            assert_eq!(at_right(rect(&rt, "projects-switch")), 992.);
            assert_eq!(rect(&rt, "projects-open-session"), [1008., 8., 32., 28.]);
            let main = rect(&rt, "project-session-demo:projects-main");
            assert_eq!([main[0], main[1], main[2]], [348., 48., 724.]);
            let waiting = rect(&rt, "project-session-demo:projects-0101");
            assert!(waiting[3] > main[3]);
            let disclosure = rect(&rt, "project-history-toggle-demo:projects-0101");
            assert_eq!(at_right(disclosure), 1064.);
            assert_eq!([disclosure[2], disclosure[3]], [28., 28.]);
            let state = rect(&rt, "project-session-demo:projects-0101-state");
            assert!(at_right(state) < disclosure[0]);
            let goal = rect(&rt, "project-session-demo:projects-0101-goal");
            assert!(goal[1] >= state[1] + state[3]);
            assert!(rt
                .elements()
                .iter()
                .any(|el| { el.text.as_deref() == Some("Reader spacing") }));
            assert_eq!(
                rect(&rt, "project-followup-shell"),
                [340., 626., 740., 102.]
            );
            assert_eq!(rect(&rt, "project-followup-attach"), [356., 686., 30., 32.]);
            let send = rect(&rt, "project-followup-send");
            assert_eq!(at_right(send), 1064.);
            assert_eq!([send[1], send[3]], [686., 32.]);
        }
    }

    fn catalog() -> Value {
        json!([{"path":"projects/requested","name":"Requested","status":"in-progress","open":1,"active":0,"closed":0},
            {"path":"projects/other","name":"Other","status":"backlog","open":0,"active":0,"closed":0}])
    }

    #[test]
    fn project_counts_share_columns_despite_different_digit_counts_and_statuses() {
        let mut s = State::default();
        fixture(&mut s);
        s.projects.list[1].open = 146;
        s.projects.list[1].closed = 21;
        for width in [390., 800., 1080., 1440.] {
            let mut rt = rune::Runtime::new(s, view, (width, 800.), rune::Env::default());
            rt.frame(0.);
            for (col, x) in [("active", 44.), ("open", 84.), ("closed", 124.)] {
                let cell = |project: &str| {
                    rt.presented(&format!("project-{col}-projects/{project}"))
                        .unwrap()
                        .0
                };
                let (a, b) = (cell("native-demo"), cell("release-demo"));
                assert_eq!((a[0], a[2]), (x, 40.));
                assert_eq!((b[0], b[2]), (x, 40.));
                let title = format!("{}{}", col[..1].to_uppercase(), &col[1..]);
                assert!(rt.find(&format!("project-column-{title}")).is_none());
            }
            s = std::mem::take(&mut rt.state);
        }
    }

    #[test]
    fn catalog_clamps_to_two_lines_and_hides_only_live_marks_below_300_points() {
        let mut s = State::default();
        design_fixture::tasks(&mut s);
        s.projects.list[0].name = "A deliberately long title ".repeat(20);
        s.projects.list[1].name = "Inbox redesign".into();
        let mut rt = rune::Runtime::new(s, crate::ui::view, (1080., 760.), rune::Env::default());
        rt.frame(0.);
        let row = "project-projects/inbox-design";
        assert_eq!(rt.presented("project-projects/bughunt").unwrap().0[3], 70.);
        assert_eq!(rt.presented(row).unwrap().0[3], 52.);
        assert!(rt.find("project-waiting-projects/inbox-design").is_some());
        assert!(rt.find("project-working-projects/inbox-design").is_some());
        assert!(rt.find("project-waiting-projects/bughunt").is_none());
        let age = rt.presented("project-age-projects/inbox-design").unwrap().0;
        assert_eq!(age[0] + age[2], 324.);
        assert!(rt.elements().iter().any(|e| {
            e.key.as_deref() == Some(row)
                && e.label
                    .as_deref()
                    .is_some_and(|label| label.ends_with("1 waiting, 4 working"))
        }));
        let mut rt = rune::Runtime::new(
            std::mem::take(&mut rt.state),
            crate::ui::view,
            (900., 760.),
            rune::Env::default(),
        );
        rt.frame(0.);
        assert!(rt.find("project-waiting-projects/inbox-design").is_none());
        assert!(rt.find("project-working-projects/inbox-design").is_none());
        assert!(rt.find("project-open-projects/inbox-design").is_some());
    }

    #[test]
    fn closed_rows_fold_independently_per_project_and_join_keyboard_order_when_expanded() {
        let mut s = State::default();
        fixture(&mut s);
        s.show_projects = true;
        s.projects.reader = true;
        let mut rt = rune::Runtime::new(s, crate::ui::view, (1080., 760.), rune::Env::default());
        rt.frame(0.);
        assert!(rt.find("project-task-demo-1").is_none());
        letter(&mut rt, "G");
        assert_eq!(rt.presented_focus_key(), Some(keyboard::CLOSED));
        press(&mut rt, rune::Key::Enter);
        assert!(keyboard::closed_expanded(&rt.state.projects));
        assert!(rt.find("project-task-demo-1").is_some());
        letter(&mut rt, "j");
        assert_eq!(rt.presented_focus_key(), Some("project-task-demo-1"));
        letter(&mut rt, "k");
        assert_eq!(rt.presented_focus_key(), Some(keyboard::CLOSED));
        rt.update(|s, _| {
            choose(s, "projects/release-demo");
            let detail = s.projects.recent.front().unwrap().1.clone();
            s.projects.detail = Some(detail);
        });
        rt.frame(0.);
        assert!(!keyboard::closed_expanded(&rt.state.projects));
        assert!(rt.find("project-task-demo-1").is_none());
        rt.update(|s, _| choose(s, "projects/native-demo"));
        rt.frame(0.);
        assert!(keyboard::closed_expanded(&rt.state.projects));
        let (x, y) = rt.find(keyboard::CLOSED).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.);
        assert!(rt.find("project-task-demo-1").is_none());
    }

    #[test]
    fn task_session_line_click_jumps_and_reveals_offscreen_recipient_without_opening_it() {
        let mut s = State::default();
        design_fixture::tasks(&mut s);
        let detail = s.projects.detail.as_mut().unwrap();
        let i = detail
            .sessions
            .iter()
            .position(|v| v.id == "demo:projects-0101")
            .unwrap();
        let desired = detail.sessions.remove(i);
        detail.sessions.push(desired);
        let mut rt =
            rune::Runtime::new(s, crate::ui::view, (560., 600.), rune::Env::new(false, 1.));
        rt.frame(0.);
        letter(&mut rt, "j");
        let (x, y) = rt.find("project-task-tsk-0102").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.);
        press(&mut rt, rune::Key::Enter);
        assert!(rt.state.projects.tab == Tab::Tasks);
        assert_eq!(rt.state.notice, "This task has no session.");
        let (x, y) = rt.find("project-task-tsk-0101-session").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.);
        assert!(rt.state.projects.tab == Tab::Sessions);
        let key = "project-session-demo:projects-0101";
        assert_eq!(rt.presented_focus_key(), Some(key));
        let [_, y, _, h] = rt.presented(key).unwrap().0;
        let shell = rt.presented("project-followup-shell").unwrap().0;
        assert!(
            y >= 80. && y + h <= shell[1],
            "{y} + {h}, shell at {}",
            shell[1]
        );
        assert!(rt
            .elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("project-followup-recipient")
                && e.text.as_deref() == Some("Reader spacing")));
        assert!(rt.state.projects.open_request.is_none());
        assert!(!rt.state.notice.starts_with("Preview"));
    }

    #[test]
    fn project_activity_reorders_catalog_without_stealing_selection() {
        let mut s = State::default();
        let mut list = catalog();
        list[0]["activityAt"] = json!(7);
        list[1]["activityAt"] = json!(10);
        s.projects.list_request = Some(1);
        received(&mut s, 1, "projects.list", Ok(list.clone()));
        assert_eq!(s.projects.list[0].path, "projects/other");
        list[0]["activityAt"] = json!(12);
        s.projects.list_request = Some(2);
        received(&mut s, 2, "projects.list", Ok(list));
        assert_eq!(s.projects.list[0].path, "projects/requested");
        assert_eq!(s.projects.selected.as_deref(), Some("projects/other"));
    }

    #[test]
    fn session_refresh_keeps_the_recipient_when_the_default_row_moves() {
        let mut s = State::default();
        fixture_sessions(&mut s);
        let first = s.projects.detail.as_ref().unwrap().sessions[0].id.clone();
        assert!(s.projects.selected_session.is_none());
        s.projects.detail_request = Some(8);
        received(
            &mut s,
            8,
            "projects.detail",
            Ok(json!({
                "tasks": [],
                "sessions": [{"id":"recent","status":"working","title":"Newer session"},
                             {"id":first,"status":"idle","title":"Original recipient"}]
            })),
        );
        assert_eq!(s.projects.selected_session.as_ref(), Some(&first));
    }

    #[test]
    fn unloaded_breadcrumb_selects_only_requested_match() {
        let mut s = State::default();
        open_path(&mut s, "projects/requested");
        assert_eq!(
            s.projects.pending_path.as_deref(),
            Some("projects/requested")
        );
        s.projects.list_request = Some(20);
        received(&mut s, 20, "projects.list", Ok(catalog()));
        assert_eq!(s.projects.selected.as_deref(), Some("projects/requested"));
        assert!(s.projects.pending_path.is_none());
        assert!(s.projects.reader);
        assert!(last_updated(&s).is_some());
    }

    #[test]
    fn absent_breadcrumb_never_selects_default_project() {
        let mut s = State::default();
        open_path(&mut s, "projects/missing");
        s.projects.list_request = Some(20);
        received(&mut s, 20, "projects.list", Ok(catalog()));
        assert!(s.projects.selected.is_none());
        assert!(s.projects.detail_request.is_none());
        assert!(s.notice.contains("projects/missing"));
    }

    #[test]
    fn newer_breadcrumb_fences_stale_catalog_and_detail() {
        let mut s = State::default();
        open_path(&mut s, "projects/requested");
        s.projects.list_request = Some(20);
        s.projects.detail_request = Some(19);
        open_path(&mut s, "projects/other");
        s.projects.list_request = Some(21);
        received(&mut s, 20, "projects.list", Ok(catalog()));
        assert!(!s.projects.loaded);
        received(
            &mut s,
            19,
            "projects.detail",
            Ok(json!({"tasks":[],"sessions":[]})),
        );
        assert!(s.projects.detail.is_none());
        received(&mut s, 21, "projects.list", Ok(catalog()));
        assert_eq!(s.projects.selected.as_deref(), Some("projects/other"));
    }

    #[test]
    fn unseeded_demo_breadcrumb_and_session_preview_do_not_request() {
        let mut s = State::default();
        s.demo = true;
        open_path(&mut s, "projects/native-demo");
        assert!(s.projects.loaded && s.projects.reader);
        assert_eq!(s.projects.selected.as_deref(), Some("projects/native-demo"));
        assert!(s.projects.list_request.is_none());
        assert!(s.projects.detail_request.is_none());
        open_session(&mut s, "demo:ses_builder".into());
        assert!(s.notice.starts_with("Preview"));
        assert!(s.projects.open_request.is_none());
    }

    #[test]
    fn task_rows_show_dependency_ids_and_closed_checks_on_one_line() {
        let mut s = State::default();
        fixture(&mut s);
        let mut rt = rune::Runtime::new(s, view, (1080., 760.), rune::Env::default());
        rt.frame(0.);
        let entries = rt.elements();
        for (key, label) in [
            ("project-task-demo-2-needs", "needs demo-1 ✓"),
            ("project-task-demo-3-needs", "needs demo-2"),
            (
                "project-task-demo-4-needs",
                "needs demo-1 ✓ · external-review",
            ),
        ] {
            let entry = entries
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap();
            assert_eq!(entry.text.as_deref(), Some(label));
            assert_eq!(entry.rect[3], 18.);
        }
    }

    #[test]
    fn attributed_project_navigation_is_bounded_and_fixture_safe() {
        let mut s = State::default();
        fixture_sessions(&mut s);
        s.demo = true;
        open_path(&mut s, "projects/native-demo");
        assert!(s.projects.tab == Tab::Tasks && s.projects.reader);
        assert!(s.projects.detail_request.is_none());
        open_path(&mut s, "projects/not-loaded");
        assert!(s.notice.contains("Refresh Projects"));
        assert_eq!(s.projects.selected.as_deref(), Some("projects/native-demo"));
    }

    #[test]
    fn narrow_reader_has_explicit_return_and_independent_tabs() {
        for (width, header_height) in [(560., 36.), (390., 72.)] {
            let mut s = State::default();
            design_fixture::tasks(&mut s);
            let mut rt = rune::Runtime::new(
                s,
                crate::ui::view,
                (width, 760.),
                rune::Env {
                    system_dark: false,
                    scale: 1.0,
                },
            );
            rt.frame(0.);
            assert!(rt.find("projects-back").is_some());
            assert_eq!(
                rt.presented("projects-context").unwrap().0,
                [0., 44., width, header_height]
            );
            let switch = rt.presented("projects-switch").unwrap().0;
            assert!(switch[0] >= 16.);
            assert!(switch[0] + switch[2] <= width - 16.);
            let (x, y) = rt.find("projects-sessions-tab").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.0 / 60.0);
            assert!(rt.state.projects.tab == Tab::Sessions);
            let [x, y, w, _] = rt
                .presented("project-session-demo:projects-main")
                .unwrap()
                .0;
            assert_eq!([x, y, w], [8., 48. + header_height, width - 16.]);
            assert_eq!(
                rt.presented("project-followup-shell").unwrap().0,
                [0., 626., width, 102.]
            );
            let (x, y) = rt.find("projects-back").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.0 / 60.0);
            assert!(!rt.state.projects.reader);
            assert!(rt.find("project-projects/inbox-design").is_some());
        }
    }

    #[test]
    fn late_detail_reply_cannot_replace_current_selection() {
        let mut s = State::default();
        fixture(&mut s);
        s.projects.detail_request = Some(42);
        received(
            &mut s,
            41,
            "projects.detail",
            Ok(json!({"tasks":[],"sessions":[]})),
        );
        assert_eq!(s.projects.detail.as_ref().unwrap().tasks.len(), 4);
        assert_eq!(s.projects.detail_request, Some(42));
        received(
            &mut s,
            42,
            "projects.detail",
            Ok(json!({"tasks":[],"sessions":[]})),
        );
        assert!(s.projects.detail.as_ref().unwrap().tasks.is_empty());
        assert_eq!(s.projects.detail_request, None);
    }

    #[test]
    fn failed_refresh_preserves_loaded_data_and_reports_error() {
        let mut s = State::default();
        fixture(&mut s);
        s.projects.list_request = Some(7);
        received(&mut s, 7, "projects.list", Err("bridge unavailable".into()));
        assert_eq!(s.projects.list.len(), 2);
        assert_eq!(s.projects.list_error.as_deref(), Some("bridge unavailable"));
    }

    #[test]
    fn empty_list_clears_detail_and_fences_old_reply() {
        let mut s = State::default();
        fixture(&mut s);
        s.projects.list_request = Some(7);
        s.projects.detail_request = Some(6);
        received(&mut s, 7, "projects.list", Ok(json!([])));
        received(
            &mut s,
            6,
            "projects.detail",
            Ok(json!({"tasks":[],"sessions":[]})),
        );
        assert!(s.projects.selected.is_none());
        assert!(s.projects.detail.is_none());
    }

    #[test]
    fn invalid_detail_keeps_last_snapshot_visible() {
        let mut s = State::default();
        fixture(&mut s);
        s.projects.detail_request = Some(9);
        received(&mut s, 9, "projects.detail", Ok(json!({"tasks": "bad"})));
        assert!(s.projects.detail_error.is_some());
        assert_eq!(s.projects.detail.as_ref().unwrap().tasks.len(), 4);
    }
}
