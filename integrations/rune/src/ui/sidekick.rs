use super::*;
use crate::{cards::annotation, sidekick_browser as browser, sidekick_terminal as terminal};
use rune::{Key, KeyEvent, PhysicalKeyCode, Tx};
use serde::{Deserialize, Serialize};

const DEFAULT_WIDTH: f32 = 600.;
pub(super) const MIN_PANE: f32 = 240.;
const MAX_SAVED_WIDTH: f32 = 2400.;
pub(super) const RAIL_WIDTH: f32 = 80.;
pub(super) const CARD_WIDTH: f32 = 400.;
pub(super) const FOCUS: &str = "sidekick-content";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) enum Stop {
    Browser,
    Terminal(String),
}

impl Stop {
    pub(super) fn key(&self) -> String {
        match self {
            Self::Browser => "sidekick-tab-browser".into(),
            Self::Terminal(id) => format!("sidekick-tab-terminal-{id}"),
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
struct SavedPreferences {
    width: Option<f32>,
    tabs: HashMap<String, Stop>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredPreferences {
    Window(SavedPreferences),
    PerSession(HashMap<String, LegacyPreferences>),
}

#[derive(Deserialize)]
struct LegacyPreferences {
    width: Option<f32>,
    tab: Option<Stop>,
}

#[derive(Default)]
pub(super) struct Sidekick {
    pub(super) open: bool,
    pub(super) expanded: bool,
    pub(super) focus: bool,
    pub(super) window_width: Option<f32>,
    return_focus: Option<String>,
    project_open: bool,
    project_expanded: bool,
    project_focus: Option<(String, bool)>,
    projects_visible: bool,
    inbox_focus: Option<InboxFocus>,
    preferences: SavedPreferences,
    live: HashSet<String>,
    browser_override: Option<(String, i64, browser::Target)>,
    dismissed_browser: HashSet<String>,
    handled_close_press: bool,
    mounted: Option<Mount>,
    cache: Option<cache::PrivateCache>,
    save_at: Option<Instant>,
}

struct InboxFocus {
    card: String,
    key: String,
    embedded: bool,
}

#[derive(Eq, PartialEq)]
struct Mount {
    owner: String,
    stop: Stop,
    // Changing the selected card must reevaluate browser eligibility and URL.
    // Terminal mounts only depend on the session and tab.
    browser_target: Option<browser::Target>,
}

pub(super) struct Layout {
    pub queue: f32,
    pub card: f32,
    pub pane: f32,
    pub expanded: bool,
}

impl Layout {
    pub(super) fn new(window: f32, preferred: f32, normal_queue: f32, expanded: bool) -> Self {
        if expanded || window < RAIL_WIDTH + CARD_WIDTH + MIN_PANE {
            return Self {
                queue: 0.,
                card: 0.,
                pane: window,
                expanded: true,
            };
        }
        let queue = if window >= normal_queue + CARD_WIDTH + preferred {
            normal_queue
        } else {
            RAIL_WIDTH
        };
        Self::split(window, preferred, queue)
    }

    fn split(window: f32, preferred: f32, queue: f32) -> Self {
        let pane = preferred.clamp(MIN_PANE, window - queue - CARD_WIDTH);
        Self {
            queue,
            card: window - queue - pane,
            pane,
            expanded: false,
        }
    }

    fn projects(window: f32, preferred: f32, normal_queue: f32, expanded: bool) -> Self {
        if expanded || window < CARD_WIDTH + MIN_PANE {
            return Self {
                queue: 0.,
                card: 0.,
                pane: window,
                expanded: true,
            };
        }
        let queue = if window >= normal_queue + CARD_WIDTH + preferred {
            normal_queue
        } else {
            0.
        };
        Self::split(window, preferred, queue)
    }
}

fn session_owner(source: &str, id: &str) -> String {
    json!(["session", source, id]).to_string()
}

fn owner(row: &Value) -> String {
    let sid = field(row, "sessionID");
    if sid.is_empty() {
        return json!(["card", row["id"]]).to_string();
    }
    if let Ok([source, kind, id]) = serde_json::from_str::<[String; 3]>(sid)
        && kind == "session"
    {
        return session_owner(&source, &id);
    }
    let source = match field(row, "sourceID") {
        "" => match field(row, "host") {
            "" => "local",
            host => host,
        },
        source => source,
    };
    session_owner(source, sid)
}

impl Sidekick {
    pub(super) fn load(&mut self) {
        if let Some(cache) = cache::PrivateCache::configured("sidekick-v1") {
            self.load_preferences(cache);
        }
    }

    fn load_preferences(&mut self, cache: cache::PrivateCache) {
        match cache.load() {
            Some(StoredPreferences::Window(preferences)) => self.preferences = preferences,
            Some(StoredPreferences::PerSession(legacy)) => {
                // Legacy records contain no recency information. Pick the first
                // valid width in owner-key order so migration is deterministic.
                let width = legacy
                    .iter()
                    .filter_map(|(owner, prefs)| {
                        let width = prefs.width.filter(|w| w.is_finite() && *w > 0.)?;
                        Some((owner, width))
                    })
                    .min_by_key(|(owner, _)| *owner)
                    .map(|(_, width)| width.clamp(MIN_PANE, MAX_SAVED_WIDTH));
                let tabs = legacy
                    .into_iter()
                    .filter_map(|(owner, prefs)| prefs.tab.map(|tab| (owner, tab)))
                    .collect();
                self.preferences = SavedPreferences { width, tabs };
                let _ = cache.save(&self.preferences);
            }
            None => {}
        }
        self.cache = Some(cache);
    }

    fn dirty(&mut self, tx: &mut Tx) {
        if self.cache.is_some() {
            let delay = Duration::from_millis(250);
            self.save_at = Some(Instant::now() + delay);
            tx.wake_after(delay);
        }
    }

    pub(super) fn flush(&mut self) {
        if self.save_at.take().is_some()
            && let Some(cache) = &self.cache
        {
            let _ = cache.save(&self.preferences);
        }
    }
}

pub(super) fn visible(s: &State) -> bool {
    if s.show_sessions { return false; }
    if s.show_projects {
        s.sidekick.project_open && projects::reader_open(s)
    } else {
        s.sidekick.open
            && (!selected_browser_closed(s)
                || s.selected_row()
                    .is_some_and(|row| terminal::has_tabs(s, row)))
    }
}

pub(crate) fn project_open(s: &State) -> bool {
    s.sidekick.project_open
}

fn expanded(s: &State) -> bool {
    if s.show_projects {
        s.sidekick.project_expanded
    } else {
        s.sidekick.expanded
    }
}

fn set_expanded(s: &mut State, value: bool) {
    if s.show_projects {
        s.sidekick.project_expanded = value;
    } else {
        s.sidekick.expanded = value;
    }
}

pub(super) fn min_split_width(projects: bool) -> f32 {
    CARD_WIDTH + MIN_PANE + if projects { 0. } else { RAIL_WIDTH }
}

fn current_owner(s: &State) -> Option<String> {
    if s.show_projects {
        Some(session_owner("local", &terminal::selected_session(s)?))
    } else {
        s.selected_row().map(owner)
    }
}

fn preferred_width(s: &State) -> f32 {
    s.sidekick
        .preferences
        .width
        .unwrap_or(DEFAULT_WIDTH)
        .clamp(MIN_PANE, MAX_SAVED_WIDTH)
}

pub(super) fn layout(s: &State, width: f32) -> Option<Layout> {
    if !visible(s) {
        return None;
    }
    let preferred = preferred_width(s);
    let normal_queue = sidebar_width(s, width);
    if s.show_projects {
        return Some(Layout::projects(
            width,
            preferred,
            normal_queue,
            expanded(s),
        ));
    }
    let next = Layout::new(width, preferred, normal_queue, expanded(s));
    let previous = s.sidekick.window_width.map(|width| {
        Layout::new(
            width,
            preferred,
            sidebar_width(s, width),
            s.sidekick.expanded,
        )
    });
    // Rune lays out physical window resizes instantly. Keep the previous
    // queue mode for that pass, then let the layout notification commit the
    // fold with the same motion used by the panel divider.
    if let Some(previous) = previous
        && !previous.expanded
        && !next.expanded
        && (previous.queue == RAIL_WIDTH) != (next.queue == RAIL_WIDTH)
    {
        let queue = if previous.queue == RAIL_WIDTH {
            RAIL_WIDTH
        } else {
            normal_queue
        };
        if width >= queue + CARD_WIDTH + MIN_PANE {
            return Some(Layout::split(width, preferred, queue));
        }
    }
    Some(next)
}

pub(crate) fn project_queue(s: &State, width: f32) -> Option<f32> {
    if !s.show_projects {
        return None;
    }
    layout(s, width).map(|layout| layout.queue)
}

pub(super) fn window_layout(s: &mut State, [_, _, width, _]: [f32; 4], tx: &mut Tx) {
    let before = layout(s, width).map(|layout| layout.queue);
    s.sidekick.window_width = Some(width);
    if before != layout(s, width).map(|layout| layout.queue) {
        motion(tx);
    } else {
        tx.live_only();
    }
}

pub(super) fn snap_curve() -> rune::Curve {
    rune::Curve::tween(0.16, crate::graphite::EASE_OUT)
}

pub(super) fn motion(tx: &mut Tx) {
    tx.animated();
    tx.motion_curve(snap_curve());
}

pub(super) fn expand(s: &mut State, tx: &mut Tx) {
    tx.instant();
    let current = tx.focused().map(str::to_owned);
    set_expanded(s, !expanded(s));
    if let Some(key) = current.filter(|_| embedded_focus(s, tx)) {
        tx.focus_when_shown(key, tx.by_keys());
    } else if expanded(s) && active(s).is_some() {
        capture_return(s, tx);
        mount(s, tx, true);
    }
}

pub(super) fn resize(s: &mut State, width: f32, points: Option<f32>, tx: &mut Tx) {
    let was = layout(s, width).map(|layout| layout.queue);
    s.sidekick.preferences.width = points.map(|points| points.clamp(MIN_PANE, MAX_SAVED_WIDTH));
    s.sidekick.dirty(tx);
    if layout(s, width).map(|layout| layout.queue) != was {
        motion(tx);
    } else {
        tx.instant();
    }
}

fn browser_target(s: &State) -> Option<browser::Target> {
    browser::target(s, s.selected_row()?)
}

fn selected_browser_target(s: &State) -> Option<browser::Target> {
    if s.show_projects {
        return None;
    }
    let row = s.selected_row()?;
    if let Some(target) = annotation::target(s, field(row, "id")) {
        return Some(target);
    }
    if let Some((id, revision, target)) = &s.sidekick.browser_override
        && field(row, "id") == id
        && row["revision"].as_i64().unwrap_or(1) == *revision
    {
        return Some(target.clone());
    }
    browser_target(s)
}

fn selected_browser_closed(s: &State) -> bool {
    selected_browser_target(s).is_some_and(|target| browser::engine_closed(s, &target))
}

pub(super) fn target(s: &State) -> Option<browser::Target> {
    let id = s.selected.as_ref()?;
    if s.sidekick.dismissed_browser.contains(id) && annotation::target(s, id).is_none() {
        return None;
    }
    selected_browser_target(s).filter(|target| !browser::engine_closed(s, target))
}

pub(super) fn can_open(s: &State) -> bool {
    if s.show_projects {
        projects::sidekick_open_hint(s).is_some()
    } else {
        terminal::selected_session(s).is_some() || selected_browser_target(s).is_some()
    }
}

fn is_live(s: &State) -> bool {
    current_owner(s).is_some_and(|key| s.sidekick.live.contains(&key))
}

/// Browser is a stop only on cards with a browser target. With no existing
/// terminal, show the first TUI as a stop without launching its process.
pub(super) fn stops(s: &State) -> Vec<(Stop, String)> {
    let mut result = Vec::new();
    if target(s).is_some() {
        let name = if selected_annotation(s).is_some() {
            "Plannotator"
        } else {
            "Browser"
        };
        result.push((Stop::Browser, name.into()));
    }
    if let Some(sid) = terminal::selected_session(s) {
        let tabs = terminal::tabs(s, &sid);
        if !selected_browser_closed(s) && !tabs.iter().any(|tab| tab.id == terminal::TUI_TAB) {
            result.push((Stop::Terminal(terminal::TUI_TAB.into()), "Terminal".into()));
        }
        result.extend(
            tabs.into_iter()
                .map(|tab| (Stop::Terminal(tab.id), tab.title)),
        );
    }
    result
}

pub(super) fn active(s: &State) -> Option<Stop> {
    if !visible(s) || !is_live(s) {
        return None;
    }
    let preferred = current_owner(s).and_then(|key| s.sidekick.preferences.tabs.get(&key));
    let stops = stops(s);
    preferred
        .and_then(|tab| stops.iter().find(|(candidate, _)| candidate == tab))
        .or(stops.first())
        .map(|(stop, _)| stop.clone())
}

fn desired_mount(s: &State) -> Option<Mount> {
    if s.show_sessions { return None; }
    let stop = active(s)?;
    let browser_target = if stop == Stop::Browser {
        target(s)
    } else {
        None
    };
    Some(Mount {
        owner: current_owner(s)?,
        stop,
        browser_target,
    })
}

pub(crate) fn reconcile(s: &mut State, tx: &mut Tx) -> bool {
    if s.sidekick.projects_visible == s.show_projects {
        return mount(s, tx, false);
    }

    s.sidekick.projects_visible = s.show_projects;
    let embedded = tx.focus_within(FOCUS);
    if !s.show_projects {
        s.sidekick.project_focus =
            if s.sidekick.project_open && (embedded || tx.focus_within("projects-panel")) {
                s.sidekick
                    .mounted
                    .as_ref()
                    .map(|mount| (mount.owner.clone(), embedded))
            } else {
                None
            };
    }
    // Both workspaces can point to the same mounted PTY. Release its guest
    // focus before restoring the destination workspace's own focus.
    if embedded || s.sidekick.focus {
        browser::hide(s);
        terminal::hide(s);
        s.sidekick.mounted = None;
    }
    s.sidekick.focus = false;
    if s.show_projects {
        s.sidekick.inbox_focus = if s.sidekick.open {
            s.selected.as_ref().and_then(|card| {
                let key = if embedded {
                    FOCUS
                } else if tx.focus_within("reader-pane") {
                    "reader-pane"
                } else {
                    tx.focused().filter(|key| key.starts_with("row-"))?
                };
                Some(InboxFocus {
                    card: card.clone(),
                    key: key.into(),
                    embedded,
                })
            })
        } else {
            None
        };
        let focus = s
            .sidekick
            .project_focus
            .take()
            .filter(|(owner, _)| visible(s) && current_owner(s).as_ref() == Some(owner));
        if matches!(focus, Some((_, false))) {
            projects::focus_sidekick_origin(s, tx);
        }
        return mount(
            s,
            tx,
            matches!(focus, Some((_, true))) && active(s).is_some(),
        );
    }

    let focus = s
        .sidekick
        .inbox_focus
        .take()
        .filter(|focus| s.sidekick.open && s.selected.as_ref() == Some(&focus.card));
    match focus {
        Some(focus) if focus.embedded && active(s).is_some() => mount(s, tx, true),
        Some(focus) if !focus.embedded => {
            tx.focus_when_shown(focus.key, tx.by_keys());
            mount(s, tx, false)
        }
        _ => mount(s, tx, false),
    }
}

pub(super) fn displayed(s: &State) -> Option<Stop> {
    let next = desired_mount(s)?;
    (s.sidekick.mounted.as_ref() == Some(&next)).then_some(next.stop)
}

fn mount(s: &mut State, tx: &mut Tx, focus: bool) -> bool {
    let next = desired_mount(s);
    let changed = next != s.sidekick.mounted;
    if !changed && !focus {
        return false;
    }
    tx.instant();
    let previous_owner = s.sidekick.mounted.as_ref().map(|mount| &mount.owner);
    let next_owner = next.as_ref().map(|mount| &mount.owner);
    if s.sidekick.focus && !focus && previous_owner != next_owner {
        // A refresh can change selection without a user focus transition.
        // Never let an embedded element key keep focus across session owners.
        restore_focus(s, tx);
    }
    if focus && (changed || !tx.focus_within(FOCUS)) {
        tx.focus_when_shown(FOCUS, tx.by_keys());
    }
    match next.as_ref().map(|mount| &mount.stop) {
        Some(Stop::Browser) => {
            terminal::hide(s);
            if let Some(target) = target(s) {
                browser::show(s, &target, focus, tx);
            }
        }
        Some(Stop::Terminal(id)) => {
            browser::hide(s);
            if let Some(sid) = terminal::selected_session(s) {
                terminal::show(s, &sid, Some(id), focus, tx);
            }
        }
        None => {
            browser::hide(s);
            terminal::hide(s);
        }
    }
    s.sidekick.mounted = next;
    changed
}

pub(super) fn poll(s: &mut State, tx: &mut Tx, now: Instant) -> bool {
    if let Some(deadline) = s.sidekick.save_at {
        if deadline <= now {
            s.sidekick.flush();
        } else {
            tx.wake_after(deadline - now);
        }
    }
    if finish_engine_close(s, tx) {
        return true;
    }
    reconcile(s, tx)
}

fn finish_engine_close(s: &mut State, tx: &mut Tx) -> bool {
    let Some(target) = s
        .sidekick
        .mounted
        .as_ref()
        .and_then(|mount| mount.browser_target.as_ref())
    else {
        return false;
    };
    if !browser::engine_closed(s, target) || selected_browser_target(s).as_ref() != Some(target) {
        return false;
    }
    if let Some((next, _)) = stops(s).into_iter().next() {
        if s.sidekick.focus || tx.focus_within(FOCUS) {
            choose(s, next, tx);
        } else {
            mount(s, tx, false);
        }
    } else {
        // A placeholder TUI is not an open tab. Return to the queue without
        // launching a terminal or leaving an empty sidekick.
        s.sidekick.return_focus = None;
        close_panel(s, tx);
    }
    true
}

fn capture_return(s: &mut State, tx: &Tx) {
    if s.show_projects || tx.focus_within(FOCUS) || s.sidekick.focus {
        return;
    }
    s.sidekick.return_focus = tx.focused().and_then(|key| {
        if key.starts_with("row-") {
            Some(key.to_owned())
        } else if tx.focus_within("reader-pane") || tx.focus_within("window-actions") {
            Some("reader-pane".into())
        } else {
            None
        }
    });
}

pub(super) fn focus_changed(s: &mut State, focused: bool, tx: &mut Tx) {
    tx.instant();
    s.sidekick.focus = focused;
    if !focused
        && let Some(Stop::Terminal(tab)) = displayed(s)
        && let Some(sid) = terminal::selected_session(s)
    {
        terminal::show(s, &sid, Some(&tab), false, tx);
    }
}

fn restore_focus(s: &mut State, tx: &mut Tx) {
    set_expanded(s, false);
    focus_changed(s, false, tx);
    if s.show_projects {
        projects::focus_sidekick_origin(s, tx);
        return;
    }
    let key = s.sidekick.return_focus.take();
    if key.as_deref() == Some("reader-pane") && s.selected.is_some() {
        s.compact_reader = true;
        tx.focus_when_shown("reader-pane", true);
    } else if let Some(id) = &s.selected {
        s.compact_reader = false;
        let key = format!("row-{id}");
        tx.focus_when_shown(&key, true);
        tx.scroll_into_view(key);
    } else {
        tx.focus_when_shown("inbox-tab", true);
    }
}

pub(super) fn choose(s: &mut State, stop: Stop, tx: &mut Tx) {
    let Some(key) = current_owner(s) else { return };
    capture_return(s, tx);
    s.leader = false;
    s.sidekick.live.insert(key.clone());
    tx.scroll_into_view_in("sidekick-tabs", stop.key());
    s.sidekick.preferences.tabs.insert(key, stop);
    s.sidekick.dirty(tx);
    mount(s, tx, true);
}

fn selected_annotation(s: &State) -> Option<String> {
    let id = s.selected.as_ref()?;
    (!s.show_projects && annotation::target(s, id).is_some()).then(|| id.clone())
}

pub(crate) fn show_annotation(s: &mut State, id: &str, tx: &mut Tx) {
    if s.show_projects || s.selected.as_deref() != Some(id) {
        return;
    }
    s.sidekick.open = true;
    s.compact_reader = true;
    choose(s, Stop::Browser, tx);
}

pub(crate) fn finish_annotation(
    s: &mut State,
    id: &str,
    target: Option<&browser::Target>,
    appended: bool,
    tx: &mut Tx,
) {
    let was_mounted = target.is_some()
        && s.sidekick
            .mounted
            .as_ref()
            .and_then(|mount| mount.browser_target.as_ref())
            == target;
    if let Some(target) = target {
        browser::close(s, target);
        browser::reopen(s, target); // Retire this one review's engine-close marker.
    }
    if s.show_projects || s.selected.as_deref() != Some(id) {
        return;
    }
    if was_mounted {
        let next = if self::target(s).is_some_and(|target| browser::has_target(s, &target)) {
            Some(Stop::Browser)
        } else {
            terminal::selected_session(s)
                .and_then(|sid| terminal::tabs(s, &sid).into_iter().next())
                .map(|tab| Stop::Terminal(tab.id))
        };
        if let Some((owner, next)) = current_owner(s).zip(next) {
            // The annotations' tab selection must not launch an unopened fallback.
            s.sidekick.preferences.tabs.insert(owner, next);
            if s.sidekick.focus || tx.focus_within(FOCUS) {
                restore_focus(s, tx);
            }
            mount(s, tx, false);
        } else {
            close_panel(s, tx);
        }
    }
    if appended {
        // Reveal the reader even if this review completed from its expanded tab.
        if layout(s, s.sidekick.window_width.unwrap_or(1080.)).is_some_and(|layout| layout.expanded)
        {
            close_panel(s, tx);
        }
        s.compact_reader = true;
        tx.focus_when_shown(format!("reply-{id}"), false);
    }
}

pub(crate) fn open_browser(s: &mut State, tx: &mut Tx) -> bool {
    let Some(target) = browser_target(s) else {
        return false;
    };
    open_target(s, target, tx)
}

pub(crate) fn open_evidence(s: &mut State, index: usize, tx: &mut Tx) -> bool {
    let Some(row) = s.selected_row() else {
        return false;
    };
    let Some(evidence) = row["card"]["evidence"].get(index) else {
        return false;
    };
    let mut entry = row.clone();
    entry["card"] = json!({"evidence":[evidence]});
    entry["body"] = Value::Null;
    let Some(target) = browser::target(s, &entry) else {
        return false;
    };
    open_target(s, target, tx)
}

fn open_target(s: &mut State, target: browser::Target, tx: &mut Tx) -> bool {
    let Some(row) = s.selected_row().filter(|_| !s.show_projects) else {
        return false;
    };
    let id = field(row, "id").to_owned();
    let revision = row["revision"].as_i64().unwrap_or(1);
    s.sidekick.dismissed_browser.remove(&id);
    browser::reopen(s, &target);
    s.sidekick.browser_override = Some((id, revision, target));
    s.sidekick.open = true;
    s.compact_reader = true;
    choose(s, Stop::Browser, tx);
    true
}

fn sync_queue_focus(s: &mut State, tx: &Tx) {
    if let Some(id) = tx.focused().and_then(|key| key.strip_prefix("row-"))
        && s.selected.as_deref() != Some(id)
        && s.approvals.receipt(id).is_none()
        && s.queue().iter().any(|row| field(row, "id") == id)
    {
        s.select(id.to_owned());
    }
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) -> bool {
    if s.show_projects && (s.editing || projects::work::menu_open(s) || projects::creation_open(s))
    {
        return false;
    }
    if !s.show_projects {
        sync_queue_focus(s, tx);
        if s.selected.is_none()
            && let Some(id) = s.queue().first().map(|r| field(r, "id").to_owned())
        {
            s.select(id);
        }
    }
    if s.show_projects {
        if !projects::select_sidekick_target(s) {
            return false;
        }
    } else if !can_open(s) {
        return false;
    }
    if let Some(target) =
        selected_browser_target(s).filter(|target| browser::engine_closed(s, target))
    {
        // A self-closed annotation is waiting on the CLI result, never reopened.
        return selected_annotation(s).is_none() && open_target(s, target, tx);
    }
    if !s.show_projects
        && let Some(id) = &s.selected
    {
        s.sidekick.dismissed_browser.remove(id);
    }
    let Some(key) = current_owner(s) else {
        return false;
    };
    let stops = stops(s);
    let previously_open = s.sidekick.open;
    let remembered = (s.show_projects || !previously_open)
        .then(|| s.sidekick.preferences.tabs.get(&key))
        .flatten();
    let Some((stop, _)) = remembered
        .and_then(|tab| stops.iter().find(|(candidate, _)| candidate == tab))
        .or(stops.first())
    else {
        return false;
    };
    if s.show_projects {
        s.sidekick.project_open = true;
    } else {
        s.sidekick.open = true;
        s.compact_reader = true;
    }
    choose(s, stop.clone(), tx);
    true
}

pub(super) fn close(s: &mut State, tx: &mut Tx) {
    if let Some(id) = selected_annotation(s) {
        annotation::cancel(s, &id, tx);
    }
    close_panel(s, tx);
}

fn close_panel(s: &mut State, tx: &mut Tx) {
    let had_focus = s.sidekick.focus || tx.focus_within(FOCUS) || expanded(s);
    if s.show_projects {
        s.sidekick.project_open = false;
    } else {
        s.sidekick.open = false;
    }
    set_expanded(s, false);
    if had_focus {
        restore_focus(s, tx);
    } else if let Some(key) = tx.focused().map(str::to_owned) {
        if key.starts_with("row-") {
            s.compact_reader = false;
        }
        tx.focus_when_shown(&key, tx.by_keys());
    }
    mount(s, tx, false);
    s.sidekick.flush();
    tx.instant();
}

pub(super) fn add_terminal(s: &mut State, tx: &mut Tx) {
    if let Some(sid) = terminal::selected_session(s)
        && let Some(id) = terminal::add(s, &sid)
    {
        choose(s, Stop::Terminal(id), tx);
    }
}

pub(super) fn close_tab(s: &mut State, stop: &Stop, tx: &mut Tx) {
    if *stop == Stop::Browser
        && let Some(id) = selected_annotation(s)
    {
        annotation::cancel(s, &id, tx);
        return;
    }
    tx.instant();
    let before = stops(s);
    let was_active = active(s).as_ref() == Some(stop);
    match stop {
        Stop::Browser => {
            if let Some(target) = target(s) {
                browser::close(s, &target);
            }
            if let Some(id) = &s.selected {
                s.sidekick.dismissed_browser.insert(id.clone());
            }
        }
        Stop::Terminal(id) => {
            if let Some(sid) = terminal::selected_session(s) {
                terminal::close(s, &sid, id, tx);
            }
        }
    }
    if was_active {
        s.sidekick.mounted = None;
        let pos = before.iter().position(|(tab, _)| tab == stop).unwrap_or(0);
        let after: Vec<_> = stops(s)
            .into_iter()
            .filter(|(tab, _)| tab != stop)
            .collect();
        if let Some((next, _)) = after.get(pos.min(after.len().saturating_sub(1))) {
            choose(s, next.clone(), tx);
        } else if let Some(key) = current_owner(s) {
            s.sidekick.live.remove(&key);
            restore_focus(s, tx);
            browser::hide(s);
            terminal::hide(s);
        }
    }
}

pub(super) fn embedded_focus(s: &State, tx: &Tx) -> bool {
    visible(s) && tx.focus_within(FOCUS)
}

pub(super) fn chord(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !event.mods.cmd || event.mods.alt || event.mods.ctrl || event.mods.shift {
        return false;
    }
    let symbol = match (tx.physical_key(), &event.key) {
        (Some(PhysicalKeyCode::BracketLeft), _) | (_, Key::Command('[')) => '[',
        (Some(PhysicalKeyCode::BracketRight), _) | (_, Key::Command(']')) => ']',
        (Some(PhysicalKeyCode::KeyW), _) | (_, Key::Command('w' | 'W')) => 'w',
        (_, Key::Text(text)) if matches!(text.as_str(), "[" | "]" | "w" | "W") => {
            text.as_bytes()[0].to_ascii_lowercase() as char
        }
        _ => return false,
    };
    if symbol == 'w' {
        if tx.key_repeat() {
            return s.sidekick.handled_close_press;
        }
        s.sidekick.handled_close_press = visible(s);
        if s.sidekick.handled_close_press {
            close(s, tx);
            return true;
        }
    }
    let inside = embedded_focus(s, tx);
    if !inside {
        return symbol == ']' && !s.help && !s.close_prompt && s.snooze.is_none() && open(s, tx);
    }
    if symbol == 'w' {
        return false;
    }
    let stops = stops(s);
    let index = active(s).and_then(|stop| stops.iter().position(|(tab, _)| *tab == stop));
    let forced = s
        .sidekick
        .window_width
        .is_some_and(|width| width < min_split_width(s.show_projects));
    let next = match (symbol, index) {
        ('[', Some(index)) if index > 0 && !expanded(s) && !forced => stops.get(index - 1),
        ('[', _) => {
            if forced {
                close_panel(s, tx);
            } else {
                restore_focus(s, tx);
            }
            return true;
        }
        (']', Some(index)) => stops.get(index + 1),
        _ => None,
    };
    if let Some((stop, _)) = next {
        choose(s, stop.clone(), tx);
    }
    true
}

pub(super) fn focused_hints(s: &State) -> Vec<keyboard::Hint> {
    let stops = stops(s);
    let Some(active) = active(s) else {
        return vec![("⌘W", "Close sidekick")];
    };
    let Some(index) = stops.iter().position(|(tab, _)| *tab == active) else {
        return vec![("⌘W", "Close sidekick")];
    };
    let title = |tab: &Stop| match tab {
        Stop::Browser => "Browser",
        Stop::Terminal(_) => "Terminal",
    };
    let back = if s
        .sidekick
        .window_width
        .is_some_and(|width| width < min_split_width(s.show_projects))
    {
        "Close sidekick"
    } else if index == 0 || expanded(s) {
        if s.show_projects {
            "Back to session"
        } else if s.sidekick.return_focus.as_deref() == Some("reader-pane") {
            "Back to card"
        } else {
            "Back to queue"
        }
    } else {
        title(&stops[index - 1].0)
    };
    let mut hints = vec![("⌘[", back)];
    if let Some((next, _)) = stops.get(index + 1) {
        hints.push(("⌘]", title(next)));
    }
    hints.push(("⌘W", "Close sidekick"));
    hints
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Mods, Runtime};

    #[test]
    fn layout_keeps_the_card_at_least_400_points_when_split() {
        let rail = Layout::new(1080., 600., 340., false);
        assert_eq!((rail.queue, rail.card, rail.pane), (80., 400., 600.));
        let fold = Layout::new(1339., 600., 340., false);
        assert_eq!((fold.queue, fold.card, fold.pane), (80., 659., 600.));
        let split = Layout::new(1340., 600., 340., false);
        assert_eq!((split.queue, split.card, split.pane), (340., 400., 600.));
        let wide = Layout::new(1440., 600., 370., false);
        assert_eq!((wide.queue, wide.card, wide.pane), (370., 470., 600.));
        let resized = Layout::new(1080., 520., 340., false);
        assert_eq!(
            (resized.queue, resized.card, resized.pane),
            (80., 480., 520.)
        );
        assert!(Layout::new(700., 600., 320., false).expanded);
        assert!(Layout::new(1440., 600., 370., true).expanded);
    }

    #[test]
    fn saved_width_is_shared_and_can_be_reset_from_an_empty_panel() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("private/sidekick.json");
        let mut state = State::default();
        fixture(&mut state);
        state.select("review".into());
        state.sidekick.cache = Some(cache::PrivateCache::at(path.clone()));
        let mut tx = Tx::default();
        assert!(open(&mut state, &mut tx));
        assert_eq!(active(&state), Some(Stop::Browser));
        resize(&mut state, 1080., Some(520.), &mut tx);
        close(&mut state, &mut tx);

        let cache = cache::PrivateCache::at(path);
        let mut restarted = State::default();
        fixture(&mut restarted);
        restarted.sidekick.load_preferences(cache);
        restarted.select("review".into());
        assert!(!visible(&restarted));
        assert!(open(&mut restarted, &mut tx));
        assert_eq!(layout(&restarted, 1080.).unwrap().pane, 520.);
        assert_eq!(active(&restarted), Some(Stop::Browser));
        restarted.select("verify".into());
        assert_eq!(layout(&restarted, 1080.).unwrap().pane, 520.);
        assert!(active(&restarted).is_none());
        resize(&mut restarted, 1080., None, &mut tx);
        assert!(open(&mut restarted, &mut tx));
        assert_eq!(layout(&restarted, 1080.).unwrap().pane, 600.);
        restarted.sidekick.flush();
        let saved: SavedPreferences = restarted.sidekick.cache.as_ref().unwrap().load().unwrap();
        assert_eq!(saved.width, None);
    }

    fn key(ui: &mut Runtime<State>, key: Key, mods: Mods) {
        ui.key(KeyEvent { key, mods });
        ui.frame(0.3);
    }

    fn press(ui: &mut Runtime<State>, input: &str) {
        key(ui, Key::Text(input.into()), Mods::default());
    }

    fn command(ui: &mut Runtime<State>, command: char) {
        key(
            ui,
            Key::Command(command),
            Mods {
                cmd: true,
                logo: true,
                ..Mods::default()
            },
        );
    }

    fn tap(ui: &mut Runtime<State>, key: &str) {
        click(ui, key);
        ui.frame(0.3);
    }

    fn click(ui: &mut Runtime<State>, key: &str) {
        let (x, y) = ui.find(key).unwrap_or_else(|| panic!("Missing {key}"));
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
    }

    #[test]
    fn minimum_split_keeps_both_tabs_and_close_reachable_without_scrolling() {
        let mut state = State::default();
        fixture_sidekick(&mut state, "browser");
        let mut ui = Runtime::new(state, view, (720., 710.), Env::default());
        ui.frame(0.);
        for (active_key, next, browser) in [
            ("sidekick-tab-browser", "sidekick-tab-terminal-tui", true),
            ("sidekick-tab-terminal-tui", "sidekick-tab-browser", false),
        ] {
            assert_eq!(displayed(&ui.state) == Some(Stop::Browser), browser);
            let elements = ui.elements();
            let rect = |key: &str| {
                elements
                    .iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("Missing {key}"))
                    .rect
            };
            let [x, _, w, _] = rect("sidekick-tabs");
            for key in [active_key, next] {
                let [left, _, width, _] = rect(key);
                assert!(
                    left >= x && left + width <= x + w + 0.5,
                    "{key} outside tab strip"
                );
            }
            let [left, _, width, height] = rect(&format!("{active_key}-close"));
            assert!(
                width >= 28. && height >= 28. && left + width <= rect("sidekick-add-terminal")[0]
            );
            tap(&mut ui, next);
        }
        assert_eq!(displayed(&ui.state), Some(Stop::Browser));
    }

    fn browser_close_runtime() -> Runtime<State> {
        let mut state = State::default();
        fixture(&mut state);
        let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
        ui.poll = Some(|s, _, tx| poll(s, tx, Instant::now()));
        ui.frame(0.);
        tap(&mut ui, "row-review");
        ui
    }

    #[test]
    fn engine_close_returns_to_queue_without_starting_a_terminal_and_can_reopen() {
        let mut ui = browser_close_runtime();
        tap(&mut ui, "card-review");
        tap(&mut ui, "sidekick-expand");
        assert_eq!(ui.presented_focus_key(), Some(browser::SURFACE_KEY));
        let closed = selected_browser_target(&ui.state).unwrap();
        browser::fixture_engine_close(&mut ui.state, &closed);
        assert_first_frame(&mut ui, 1080., "page closes", Some("row-review"));
        assert!(ui.find("sidekick-content").is_none());
        assert!(ui.find("sidekick-browser-body").is_none());
        assert!(ui.find("sidekick-empty").is_none());
        assert!(terminal::tabs(&ui.state, "session-review").is_empty());

        press(&mut ui, "o");
        assert_eq!(displayed(&ui.state), Some(Stop::Browser));
        assert_eq!(ui.presented_focus_key(), Some(browser::SURFACE_KEY));
        assert!(!browser::engine_closed(&ui.state, &closed));
    }

    #[test]
    fn engine_close_transfers_focus_to_surviving_terminal() {
        let mut ui = browser_close_runtime();
        press(&mut ui, "o");
        command(&mut ui, ']');
        let terminal = displayed(&ui.state).unwrap();
        assert!(matches!(terminal, Stop::Terminal(_)));
        command(&mut ui, '[');
        let closed = selected_browser_target(&ui.state).unwrap();
        browser::fixture_engine_close(&mut ui.state, &closed);
        assert_first_frame(&mut ui, 1080., "page closes", Some(terminal::SCREEN_KEY));
        assert_eq!(displayed(&ui.state), Some(terminal));
        assert!(ui.find("sidekick-tab-browser").is_none());
        assert!(ui.find("sidekick-browser-body").is_none());

        tap(&mut ui, "card-review");
        assert_eq!(displayed(&ui.state), Some(Stop::Browser));
        assert!(!browser::engine_closed(&ui.state, &closed));
        assert_eq!(terminal::tabs(&ui.state, "session-review").len(), 1);
    }

    #[test]
    fn background_engine_close_leaves_current_focus_and_cannot_remount_automatically() {
        let mut ui = browser_close_runtime();
        press(&mut ui, "o");
        let closed = selected_browser_target(&ui.state).unwrap();
        command(&mut ui, '[');
        tap(&mut ui, "row-verify");
        press(&mut ui, "o");
        assert!(matches!(displayed(&ui.state), Some(Stop::Terminal(_))));

        browser::fixture_engine_close(&mut ui.state, &closed);
        assert_first_frame(
            &mut ui,
            1080.,
            "background page closes",
            Some(terminal::SCREEN_KEY),
        );
        assert_eq!(ui.state.selected.as_deref(), Some("verify"));

        command(&mut ui, '[');
        tap(&mut ui, "row-review");
        assert!(displayed(&ui.state).is_none());
        assert!(ui.find("sidekick-content").is_none());
        assert!(terminal::tabs(&ui.state, "session-review").is_empty());
        tap(&mut ui, "card-review");
        assert_eq!(displayed(&ui.state), Some(Stop::Browser));
        assert!(!browser::engine_closed(&ui.state, &closed));
    }

    #[test]
    fn projects_trip_restores_terminal_and_queue_focus() {
        let mut state = State::default();
        fixture(&mut state);
        let mut ui = Runtime::new(state, view, (1440., 760.), Env::default());
        ui.frame(0.);
        tap(&mut ui, "row-verify");
        press(&mut ui, "o");
        let terminal = Some(Stop::Terminal(terminal::TUI_TAB.into()));
        assert_eq!(displayed(&ui.state), terminal);
        let terminal_focus = ui.presented_focus_key().unwrap().to_owned();

        // The guest owns digit keys. Switch from the terminal with the tab
        // controls, then check the keyboard round-trip from the native queue.
        tap(&mut ui, "projects-tab");
        assert!(ui.state.show_projects);
        assert!(ui.find(FOCUS).is_none());
        tap(&mut ui, "inbox-tab");
        assert_eq!(displayed(&ui.state), terminal);
        assert_eq!(ui.presented_focus_key(), Some(terminal_focus.as_str()));
        command(&mut ui, '[');
        assert_eq!(ui.presented_focus_key(), Some("row-verify"));
        let width = layout(&ui.state, 1440.).unwrap().pane;
        press(&mut ui, "2");
        assert!(ui.state.show_projects);
        assert!(ui.state.sidekick.open);
        assert!(ui.find(FOCUS).is_none());
        press(&mut ui, "1");
        assert!(visible(&ui.state));
        assert_eq!(displayed(&ui.state), terminal);
        assert_eq!(layout(&ui.state, 1440.).unwrap().pane, width);
        assert_eq!(ui.presented_focus_key(), Some("row-verify"));
        command(&mut ui, ']');
        assert_eq!(ui.presented_focus_key(), Some(terminal_focus.as_str()));
    }

    #[test]
    fn projects_terminal_opens_the_selected_row_on_the_first_frame() {
        for width in [1440., 1080., 600.] {
            let mut state = State::default();
            fixture(&mut state);
            if width == 1080. {
                state.selected = None;
            }
            let inbox = state.selected.clone();
            let session_id = json!(["local", "session", "ses_Reviewer"]).to_string();
            let captain = projects::fixture_sidekick_sessions(&mut state, &session_id);
            let row = format!("project-session-{session_id}");
            let mut ui = Runtime::new(state, view, (width, 760.), Env::default());
            ui.frame(0.);
            tap(&mut ui, &row);
            assert_eq!(ui.presented_focus_key(), Some(row.as_str()));

            for key in [Key::Text("o".into()), Key::Command(']')] {
                let cmd = key == Key::Command(']');
                ui.key(KeyEvent {
                    key,
                    mods: Mods {
                        cmd,
                        logo: cmd,
                        ..Mods::default()
                    },
                });
                assert_first_frame(
                    &mut ui,
                    width,
                    "open selected Projects session",
                    Some(terminal::SCREEN_KEY),
                );
                assert_eq!(
                    current_owner(&ui.state).as_deref(),
                    Some(session_owner("local", "ses_Reviewer").as_str()),
                );
                assert_eq!(ui.state.selected, inbox);
                assert!(ui.find(browser::SURFACE_KEY).is_none());
                assert!(displayed(&ui.state).is_some());
                assert!(terminal::has_tabs(
                    &ui.state,
                    &json!({"sessionID": session_id})
                ));
                assert!(!terminal::has_tabs(
                    &ui.state,
                    &json!({"sessionID": captain})
                ));
                press(&mut ui, "1");
                assert!(ui.state.show_projects, "digits stay in the guest");
                assert_eq!(ui.presented_focus_key(), Some(terminal::SCREEN_KEY));

                ui.key(KeyEvent {
                    key: Key::Command('['),
                    mods: Mods {
                        cmd: true,
                        logo: true,
                        ..Mods::default()
                    },
                });
                assert_first_frame(
                    &mut ui,
                    width,
                    "return to selected Projects session",
                    Some(&row),
                );
                assert_eq!(visible(&ui.state), width >= min_split_width(true));
            }

            let previous = layout(&ui.state, width).map(|layout| layout.pane);
            for (host, id, reason) in [
                (
                    "ssh:example-host",
                    "ses_Remote",
                    "This session is not on this Mac.",
                ),
                (
                    "unknown",
                    "ses_Unknown",
                    "This session could not be verified on this Mac.",
                ),
            ] {
                let identity = json!([host, "session", id]).to_string();
                let row = format!("project-session-{identity}");
                tap(&mut ui, &row);
                command(&mut ui, ']');
                press(&mut ui, "o");
                assert_eq!(ui.presented_focus_key(), Some(row.as_str()));
                assert_eq!(projects::sidekick_reason(&ui.state), Some(reason));
                assert_eq!(layout(&ui.state, width).map(|layout| layout.pane), previous);
                assert!(displayed(&ui.state).is_none());
                assert!(current_owner(&ui.state).is_none());
                assert!(ui.elements().iter().any(|e| {
                    e.key.as_deref() == Some("footer-notice") && e.text.as_deref() == Some(reason)
                }));
                assert!(ui.find("footer-warning").is_none());
                assert!(!terminal::has_tabs(
                    &ui.state,
                    &json!({"sessionID": identity})
                ));
                assert_eq!(ui.state.selected, inbox);
            }
        }
    }

    #[test]
    fn tasks_sidekick_opens_captain_or_local_claimant_and_keeps_split_on_empty_rows() {
        for width in [560., 1080., 1440.] {
            let mut state = State::default();
            fixture(&mut state);
            let reviewer = json!(["local", "session", "ses_Reviewer"]).to_string();
            projects::fixture_sidekick_sessions(&mut state, &reviewer);
            let mut ui = Runtime::new(state, view, (width, 760.), Env::default());
            ui.frame(0.);
            press(&mut ui, "t");
            assert_eq!(ui.presented_focus_key(), Some("project-work-goal"));
            ui.key(KeyEvent {
                key: Key::Text("o".into()),
                mods: Mods::default(),
            });
            assert_first_frame(
                &mut ui,
                width,
                "open task overview captain",
                Some(terminal::SCREEN_KEY),
            );
            assert_eq!(
                current_owner(&ui.state),
                Some(session_owner("local", "ses_Captain"))
            );
            let split = ui.presented(FOCUS).unwrap().0;
            for key in ["t", "m", "1", "i", "o"] {
                press(&mut ui, key);
                assert_eq!(ui.presented_focus_key(), Some(terminal::SCREEN_KEY));
                assert_eq!(
                    current_owner(&ui.state),
                    Some(session_owner("local", "ses_Captain"))
                );
            }
            command(&mut ui, '[');
            if width < min_split_width(true) {
                assert!(!visible(&ui.state));
                assert_eq!(
                    ui.presented_focus_key(),
                    Some("project-session-[\"local\",\"session\",\"ses_Captain\"]")
                );
                continue;
            }
            press(&mut ui, "t");
            assert_eq!(ui.presented(FOCUS).unwrap().0, split);
            assert!(displayed(&ui.state).is_none());
            press(&mut ui, "G");
            for _ in 0..3 {
                press(&mut ui, "k");
            }
            assert_eq!(ui.presented_focus_key(), Some("project-task-demo-2"));
            assert_eq!(
                projects::sidekick_open_hint(&ui.state),
                Some("Open claimant in sidekick")
            );
            assert_eq!(
                projects::sidekick_open_name(&ui.state),
                Some("Review interaction details")
            );
            ui.key(KeyEvent {
                key: Key::Text("o".into()),
                mods: Mods::default(),
            });
            assert_first_frame(
                &mut ui,
                width,
                "open task claimant",
                Some(terminal::SCREEN_KEY),
            );
            assert_eq!(
                current_owner(&ui.state),
                Some(session_owner("local", "ses_Reviewer"))
            );
            assert_eq!(ui.presented(FOCUS).unwrap().0, split);
            command(&mut ui, '[');
            let row = format!("project-session-{reviewer}");
            assert_eq!(ui.presented_focus_key(), Some(row.as_str()));
            press(&mut ui, "t");
            press(&mut ui, "G");
            press(&mut ui, "k");
            press(&mut ui, "k");
            for (task, key) in [("project-task-demo-3", "o"), ("project-task-demo-4", "]")] {
                if task == "project-task-demo-4" {
                    press(&mut ui, "t");
                    press(&mut ui, "G");
                    press(&mut ui, "k");
                }
                assert_eq!(ui.presented_focus_key(), Some(task));
                assert_eq!(
                    projects::sidekick_open_hint(&ui.state),
                    Some("Open Stream in sidekick")
                );
                assert!(displayed(&ui.state).is_none());
                assert_eq!(ui.presented(FOCUS).unwrap().0, split);
                if key == "]" {
                    command(&mut ui, ']');
                } else {
                    press(&mut ui, key);
                }
                assert_eq!(ui.presented_focus_key(), Some(terminal::SCREEN_KEY));
                assert_eq!(
                    current_owner(&ui.state),
                    Some(session_owner("local", "ses_Captain"))
                );
                assert_eq!(ui.presented(FOCUS).unwrap().0, split);
                command(&mut ui, '[');
            }
        }
    }

    #[test]
    fn projects_and_inbox_share_the_selected_sessions_terminal() {
        let mut state = State::default();
        fixture(&mut state);
        state.select("verify".into());
        let session_id = json!(["local", "session", "ses_Verify"]).to_string();
        state
            .rows
            .iter_mut()
            .find(|row| row["id"] == "verify")
            .unwrap()["sessionID"] = json!(session_id);
        projects::fixture_sidekick_sessions(&mut state, &session_id);
        let row = format!("project-session-{session_id}");
        let mut ui = Runtime::new(state, view, (1440., 760.), Env::default());
        ui.frame(0.);
        tap(&mut ui, &row);
        press(&mut ui, "o");
        tap(&mut ui, "sidekick-add-terminal");
        let tab = active(&ui.state).unwrap();
        let (x, y) = ui.find("sidekick-divider").unwrap();
        ui.pointer_down(x, y);
        ui.pointer_move(x + 75., y);
        ui.pointer_up(x + 75., y);
        ui.frame(0.3);
        let width = layout(&ui.state, 1440.).unwrap().pane;
        assert!((width - 525.).abs() < 0.1);
        if ui.presented_focus_key() != Some(terminal::SCREEN_KEY) {
            command(&mut ui, ']');
        }
        assert_eq!(ui.presented_focus_key(), Some(terminal::SCREEN_KEY));

        tap(&mut ui, "inbox-tab");
        assert!(!ui.state.show_projects);
        assert!(!visible(&ui.state));
        tap(&mut ui, "row-verify");
        press(&mut ui, "o");
        let owner_before = current_owner(&ui.state).unwrap();
        assert_eq!(active(&ui.state), Some(tab.clone()));
        assert_eq!(layout(&ui.state, 1440.).unwrap().pane, width);

        click(&mut ui, "projects-tab");
        assert_first_frame(
            &mut ui,
            1440.,
            "restore Projects sidekick",
            Some(terminal::SCREEN_KEY),
        );
        assert!(ui.state.show_projects);
        assert_eq!(current_owner(&ui.state), Some(owner_before));
        assert_eq!(active(&ui.state), Some(tab.clone()));
        assert_eq!(layout(&ui.state, 1440.).unwrap().pane, width);

        click(&mut ui, "projects-tasks-tab");
        assert_first_frame(
            &mut ui,
            1440.,
            "show the quiet Tasks sidekick",
            Some("project-work-goal"),
        );
        assert!(visible(&ui.state));
        assert!(displayed(&ui.state).is_none());
        assert_eq!(layout(&ui.state, 1440.).unwrap().pane, width);
        click(&mut ui, "projects-sessions-tab");
        assert_first_frame(&mut ui, 1440., "restore selected Sessions row", Some(&row));
        assert_eq!(displayed(&ui.state), Some(tab));
        assert_eq!(layout(&ui.state, 1440.).unwrap().pane, width);
        command(&mut ui, ']');
        command(&mut ui, 'w');
        assert_eq!(ui.presented_focus_key(), Some(row.as_str()));
        assert!(!visible(&ui.state));

        tap(&mut ui, "inbox-tab");
        assert!(visible(&ui.state));
    }

    #[test]
    fn project_legend_keeps_terminal_shortcuts_at_three_widths_in_both_themes() {
        for width in [560., 1080., 1440.] {
            for dark in [false, true] {
                let mut state = State::default();
                fixture(&mut state);
                let id = json!(["local", "session", "ses_Reviewer"]).to_string();
                projects::fixture_sidekick_sessions(&mut state, &id);
                let mut ui = Runtime::new(state, view, (width, 760.), Env::new(dark, 1.));
                ui.frame(0.);
                tap(&mut ui, &format!("project-session-{id}"));
                let in_legend = |ui: &Runtime<State>, key: &str| {
                    ui.elements().iter().any(|e| {
                        e.path.contains("keyboard-legend") && e.text.as_deref() == Some(key)
                    })
                };
                assert!(in_legend(&ui, "o / ⌘]"), "Sessions at {width}, dark={dark}");
                press(&mut ui, "o");
                assert!(in_legend(&ui, "⌘W"), "terminal at {width}, dark={dark}");
                command(&mut ui, '[');
                assert_eq!(in_legend(&ui, "⌘W"), visible(&ui.state));
                press(&mut ui, "t");
                if visible(&ui.state) {
                    assert!(ui
                        .elements()
                        .iter()
                        .any(|e| e.path.contains("sidekick-empty")
                            && e.text.as_deref() == Some("No terminal open")));
                }
                press(&mut ui, "G");
                for _ in 0..3 {
                    press(&mut ui, "k");
                }
                assert_eq!(ui.presented_focus_key(), Some("project-task-demo-2"));
                assert!(in_legend(&ui, "o / ⌘]"), "Tasks at {width}, dark={dark}");
                assert_eq!(in_legend(&ui, "⌘W"), visible(&ui.state));
            }
        }
    }

    #[test]
    fn legacy_widths_migrate_once_and_queue_navigation_keeps_the_divider() {
        let directory = tempfile::tempdir().unwrap();
        let cache = cache::PrivateCache::at(directory.path().join("private/sidekick.json"));
        let mut state = State::default();
        fixture(&mut state);
        state
            .rows
            .retain(|row| matches!(field(row, "id"), "review" | "verify"));
        let owner_of = |id| owner(state.rows.iter().find(|row| row["id"] == id).unwrap());
        let review = owner_of("review");
        let verify = owner_of("verify");
        cache
            .save(&json!({
                (review.clone()): {"width": 520., "tab": "Browser"},
                (verify.clone()): {"width": 600., "tab": Stop::Terminal(terminal::TUI_TAB.into())},
            }))
            .unwrap();
        state.sidekick.load_preferences(cache);
        let migrated: SavedPreferences = state.sidekick.cache.as_ref().unwrap().load().unwrap();
        assert_eq!(migrated.width, Some(520.));
        assert_eq!(migrated.tabs[&review], Stop::Browser);
        assert_eq!(
            migrated.tabs[&verify],
            Stop::Terminal(terminal::TUI_TAB.into())
        );

        state.select("verify".into());
        let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
        ui.frame(0.);
        tap(&mut ui, "row-verify");
        press(&mut ui, "o");
        command(&mut ui, '[');
        press(&mut ui, "j");
        assert_eq!(ui.state.selected.as_deref(), Some("review"));
        let empty: Vec<_> = ui
            .elements()
            .into_iter()
            .filter(|element| element.path.contains("sidekick-empty") && element.text.is_some())
            .collect();
        assert_eq!(empty.len(), 1);
        assert_eq!(
            empty[0].text.as_deref(),
            Some("Nothing open for this session")
        );
        assert_eq!(
            empty[0].text_color,
            Some(crate::graphite::paint(crate::graphite::META))
        );
        press(&mut ui, "o");
        command(&mut ui, '[');
        for (key, selected) in [("k", "verify"), ("j", "review")] {
            press(&mut ui, key);
            assert_eq!(ui.state.selected.as_deref(), Some(selected));
            let layout = layout(&ui.state, 1080.).unwrap();
            assert_eq!((layout.card, layout.pane), (480., 520.));
        }
    }

    #[test]
    fn wide_sidekick_keeps_the_normal_queue_edge() {
        for (saved, expected) in [(None, 370.), (Some(410.), 410.)] {
            let mut state = State::default();
            fixture(&mut state);
            state.sidebar_width = saved;
            let mut ui = Runtime::new(state, view, (1440., 760.), Env::default());
            ui.frame(0.);
            tap(&mut ui, "row-verify");
            let edge = |ui: &Runtime<State>| {
                let [x, _, width, _] = ui.presented("queue-scroll").unwrap().0;
                x + width
            };
            let before = edge(&ui);
            assert!((before - expected).abs() < 0.1);
            press(&mut ui, "o");
            assert!((before - edge(&ui)).abs() < 0.1);
            command(&mut ui, 'w');
            assert!((before - edge(&ui)).abs() < 0.1);
        }
    }

    fn assert_first_frame(ui: &mut Runtime<State>, width: f32, action: &str, focus: Option<&str>) {
        ui.frame(0.01);
        if let Some(focus) = focus {
            assert_eq!(
                ui.presented_focus_key(),
                Some(focus),
                "{width} pt, {action}"
            );
        }
        assert_no_fade(ui, width, action);
        ui.frame(0.16);
        let moving: Vec<_> = ui
            .elements()
            .into_iter()
            .filter(|el| el.moving)
            .map(|el| el.path)
            .collect();
        assert!(
            moving.is_empty(),
            "{width} pt, {action}: still moving at 170 ms: {moving:?}"
        );
    }

    fn assert_no_fade(ui: &Runtime<State>, width: f32, action: &str) {
        let mut keys = HashSet::new();
        for el in ui.elements() {
            if el.key.is_some() {
                // Rune keys identify siblings, so compare fully scoped keys.
                assert!(
                    keys.insert(el.path.clone()),
                    "{width} pt, {action}: duplicate key {}",
                    el.path
                );
            }
            assert!(!el.exiting, "{width} pt, {action}: exit at {}", el.path);
            // The composer premeasures invisible button faces.
            assert!(
                el.opacity == 1. || el.opacity == 0. && el.path.contains("/card-primary/"),
                "{width} pt, {action}: opacity {} at {}",
                el.opacity,
                el.path
            );
        }
    }

    #[test]
    fn sidekick_actions_do_not_fade() {
        for width in [1440., 1080.] {
            let mut state = State::default();
            fixture(&mut state);
            let mut ui = Runtime::new(
                state,
                view,
                (width, 760.),
                Env {
                    system_dark: false,
                    scale: 1.,
                },
            );
            ui.frame(0.);
            tap(&mut ui, "row-review");
            let native_path = |ui: &Runtime<State>, key| {
                ui.elements()
                    .into_iter()
                    .find(|el| el.key.as_deref() == Some(key))
                    .unwrap()
                    .path
            };
            let queue = native_path(&ui, "queue-scroll");
            let reader = native_path(&ui, "reader-pane");
            let keyboard = |ui: &mut Runtime<State>, ch: char, cmd, action, focus| {
                let key = if cmd {
                    Key::Command(ch)
                } else {
                    Key::Text(ch.to_string())
                };
                ui.key(KeyEvent {
                    key,
                    mods: Mods {
                        cmd,
                        logo: cmd,
                        ..Mods::default()
                    },
                });
                assert_first_frame(ui, width, action, Some(focus));
            };
            let pointer = |ui: &mut Runtime<State>, key: &str, focus| {
                click(ui, key);
                assert_first_frame(ui, width, key, focus);
            };
            let terminal_key = Stop::Terminal(terminal::TUI_TAB.into()).key();
            let browser_key = Stop::Browser.key();
            let browser = Some(browser::SURFACE_KEY);
            let terminal = Some(terminal::SCREEN_KEY);
            keyboard(&mut ui, 'o', false, "open with o", browser::SURFACE_KEY);
            assert_eq!(native_path(&ui, "queue-scroll"), queue);
            assert_eq!(native_path(&ui, "reader-pane"), reader);

            for (key, cmd, action, focus) in [
                (']', true, "move to terminal", terminal::SCREEN_KEY),
                ('[', true, "move to browser", browser::SURFACE_KEY),
                ('[', true, "return to queue", "row-review"),
                ('l', false, "focus card", "reader-pane"),
                (']', true, "enter browser from card", browser::SURFACE_KEY),
                ('[', true, "return to card", "reader-pane"),
            ] {
                keyboard(&mut ui, key, cmd, action, focus);
            }
            pointer(&mut ui, &terminal_key, terminal);
            pointer(&mut ui, &terminal_key, terminal);
            pointer(&mut ui, &browser_key, browser);
            pointer(&mut ui, "sidekick-expand", browser);
            assert!(ui.state.sidekick.expanded);
            pointer(&mut ui, "sidekick-expand", browser);
            assert!(!ui.state.sidekick.expanded);
            keyboard(&mut ui, 'w', true, "close with Cmd-W", "reader-pane");
            assert!(!visible(&ui.state));
            assert_eq!(native_path(&ui, "queue-scroll"), queue);
            assert_eq!(native_path(&ui, "reader-pane"), reader);
            pointer(&mut ui, "open-session", browser);
            pointer(&mut ui, "open-session", None);
            assert!(!visible(&ui.state));
            pointer(&mut ui, "card-review", browser);
            pointer(&mut ui, "sidekick-expand", browser);
            pointer(&mut ui, "sidekick-close", None);
            assert!(!visible(&ui.state));
            pointer(&mut ui, "open-session", browser);
            pointer(&mut ui, &format!("{browser_key}-close"), terminal);
            pointer(&mut ui, "sidekick-add-terminal", terminal);
            let Some(Stop::Terminal(added)) = active(&ui.state) else {
                panic!("{width} pt: adding a terminal did not select its tab");
            };
            assert_ne!(added, terminal::TUI_TAB);
            pointer(
                &mut ui,
                &format!("{}-close", Stop::Terminal(added).key()),
                terminal,
            );
            assert_eq!(
                active(&ui.state),
                Some(Stop::Terminal(terminal::TUI_TAB.into()))
            );
            let (x, y) = ui.find("sidekick-divider").unwrap();
            ui.pointer_down(x, y);
            ui.pointer_move(x + 40., y);
            ui.frame(0.);
            ui.pointer_up(x + 40., y);
            assert_first_frame(&mut ui, width, "resize sidekick", None);
            let resized = ui.find("sidekick-divider").unwrap().0;
            assert!(
                (x + 40. - resized).abs() < 1.,
                "{width} pt: {x} → {resized}"
            );
        }
    }

    #[test]
    fn viewport_fold_slides_the_queue_without_fading() {
        let mut state = State::default();
        fixture(&mut state);
        let mut ui = Runtime::new(state, view, (1440., 760.), Env::default());
        ui.frame(0.);
        tap(&mut ui, "row-review");
        press(&mut ui, "o");
        let queue_width = |ui: &Runtime<State>| ui.presented("sidekick-queue").unwrap().0[2];
        for (window, target) in [(1080., RAIL_WIDTH), (1440., 370.)] {
            let before = queue_width(&ui);
            ui.set_viewport((window, 760.), 1.);
            ui.frame(0.);
            let mut saw_slide = false;
            for _ in 0..17 {
                ui.frame(0.01);
                assert_no_fade(&ui, window, "resize fold");
                let width = queue_width(&ui);
                saw_slide |= before.min(target) < width && width < before.max(target);
            }
            assert_eq!(queue_width(&ui), target);
            assert!(
                saw_slide,
                "{window} pt: queue did not pass through intermediate widths"
            );
            assert_eq!(ui.presented_focus_key(), Some(browser::SURFACE_KEY));
        }
    }

    #[test]
    fn rail_keeps_selection_and_browser_only_follows_its_session() {
        let mut state = State::default();
        fixture(&mut state);
        let same_session = state.rows[3]["sessionID"].clone();
        let card = state
            .rows
            .iter_mut()
            .find(|row| row["id"] == "docs")
            .unwrap();
        card["sessionID"] = same_session;
        card["card"] = json!({"kind":"review","url":"https://example.org/review"});
        let mut ui = Runtime::new(
            state,
            view,
            (1080., 760.),
            Env {
                system_dark: false,
                scale: 1.,
            },
        );
        ui.frame(0.);
        tap(&mut ui, "row-review");
        press(&mut ui, "o");
        assert_eq!(ui.state.selected.as_deref(), Some("review"));
        assert_eq!(ui.presented_focus_key(), Some(browser::SURFACE_KEY));
        assert_eq!(
            ui.state.sidekick.mounted.as_ref().map(|m| &m.stop),
            Some(&Stop::Browser)
        );
        let rail = ui
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("sidekick-queue"))
            .unwrap();
        assert_eq!(rail.rect[2], 80.);
        ui.set_viewport((1440., 760.), 1.);
        ui.frame(0.3);
        ui.frame(0.3);
        let full = ui
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("sidekick-queue"))
            .unwrap();
        assert_eq!(full.rect[2], 370.);
        assert_eq!(ui.state.selected.as_deref(), Some("review"));
        assert_eq!(ui.presented_focus_key(), Some(browser::SURFACE_KEY));
        ui.set_viewport((1080., 760.), 1.);
        ui.frame(0.3);
        ui.frame(0.3);
        tap(&mut ui, "sidekick-expand");
        assert!(ui.find("sidekick-queue").is_none());
        assert_eq!(ui.presented_focus_key(), Some(browser::SURFACE_KEY));
        press(&mut ui, "2");
        assert!(!ui.state.show_projects);
        command(&mut ui, '[');
        assert_eq!(ui.presented_focus_key(), Some("row-review"));
        tap(&mut ui, "row-verify");
        assert_eq!(ui.state.selected.as_deref(), Some("verify"));
        assert!(active(&ui.state).is_none());
        assert!(ui.find(browser::SURFACE_KEY).is_none());
        tap(&mut ui, "row-docs");
        assert_eq!(ui.state.selected.as_deref(), Some("docs"));
        assert_eq!(active(&ui.state), Some(Stop::Browser));
        command(&mut ui, 'w');
        assert!(!visible(&ui.state));
        assert_eq!(ui.state.selected.as_deref(), Some("docs"));
        assert!(ui.find(FOCUS).is_none());
    }
}
