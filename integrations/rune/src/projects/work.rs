use super::*;
use crate::graphite::{DANGER, HAIR, META, PANEL, POPOVER_BORDER, TITLE, WELL};
use chrono::{Datelike, Days, NaiveDate, TimeZone};
use rune::{row, text_input, Align, Key, KeyEvent, Side, TextEdit, Tx};

pub(super) const STATE_CHIP: &str = "project-work-status";
pub(super) const SETTLED: &str = "project-work-finished";
pub(super) const GOAL: &str = "project-work-goal";
pub(super) const FEAR: &str = "project-work-fear";
const EDIT: &str = "project-work-edit";

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum WorkState {
    Active,
    Parked,
    Done,
    Dropped,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Group {
    Forgotten,
    Active,
    Parked,
    Done,
    Dropped,
}

impl Group {
    pub(super) const ALL: [Self; 5] = [
        Self::Forgotten,
        Self::Active,
        Self::Parked,
        Self::Done,
        Self::Dropped,
    ];
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Forgotten => "Forgotten",
            Self::Active => "Active",
            Self::Parked => "Parked",
            Self::Done => "Done",
            Self::Dropped => "Dropped",
        }
    }
    pub(super) fn finished(self) -> bool {
        matches!(self, Self::Done | Self::Dropped)
    }
}

impl Summary {
    pub(super) fn work_state(&self, now: i64) -> WorkState {
        match self.work_state {
            Some(WorkState::Parked) if self.parked_until.is_some_and(|until| until <= now) => {
                WorkState::Active
            }
            Some(state) => state,
            None if self.status == "done" => WorkState::Done,
            None => WorkState::Active,
        }
    }

    pub(super) fn group(&self, now: i64) -> Group {
        match self.work_state(now) {
            WorkState::Parked => Group::Parked,
            WorkState::Done => Group::Done,
            WorkState::Dropped => Group::Dropped,
            WorkState::Active
                if self.live.as_ref().is_none_or(|live| live.working == 0)
                    && self
                        .activity_at
                        .is_some_and(|at| now.saturating_sub(at) >= 7 * 86_400_000) =>
            {
                Group::Forgotten
            }
            WorkState::Active => Group::Active,
        }
    }
}

pub(super) fn catalog_rows(p: &Projects, now: i64, group: Group) -> impl Iterator<Item = &Summary> {
    p.list
        .iter()
        .filter(move |project| project.group(now) == group)
}

pub(super) fn catalog_keys(s: &State) -> Vec<String> {
    let now = s.now().timestamp_millis();
    let mut keys = Group::ALL
        .into_iter()
        .filter(|group| !group.finished() || s.projects.work.expanded)
        .flat_map(|group| catalog_rows(&s.projects, now, group))
        .map(|p| format!("project-{}", p.path))
        .collect::<Vec<_>>();
    if s.projects.list.iter().any(|p| p.group(now).finished()) {
        keys.push(SETTLED.into());
    }
    keys
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
pub(super) struct WorkLine {
    pub text: String,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkContext {
    pub goal: Option<WorkLine>,
    pub fear: Option<WorkLine>,
    pub done_when: Option<String>,
    pub goals: Vec<WorkLine>,
    pub fears: Vec<WorkLine>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct ParkedWork {
    pub path: String,
    pub until: Option<i64>,
    pub sessions: Vec<String>,
}

impl ParkedWork {
    pub(crate) fn current(&self, now: i64) -> bool {
        self.until.is_none_or(|until| until > now)
    }
}

#[derive(Default)]
pub(super) struct Controls {
    pub expanded: bool,
    menu: Option<Menu>,
    pending: Option<Pending>,
}

struct Pending {
    id: u64,
    path: String,
    until: Option<i64>,
}

#[derive(Clone, Copy)]
enum Action {
    Park,
    Settle,
    Drop,
    Resume,
}

impl Action {
    fn verb(self) -> &'static str {
        match self {
            Self::Park => "Park",
            Self::Settle => "Settle",
            Self::Drop => "Drop",
            Self::Resume => "Bring back",
        }
    }

    fn shortcut(self) -> &'static str {
        match self {
            Self::Park => "z",
            Self::Settle => "d",
            Self::Drop => "x",
            Self::Resume => "b",
        }
    }

    fn wire(self) -> &'static str {
        match self {
            Self::Park => "park",
            Self::Settle => "settle",
            Self::Drop => "drop",
            Self::Resume => "resume",
        }
    }
}

impl WorkState {
    fn actions(self) -> &'static [Action] {
        match self {
            Self::Active => &[Action::Park, Action::Settle, Action::Drop],
            Self::Parked => &[Action::Resume, Action::Settle, Action::Drop],
            Self::Done | Self::Dropped => &[Action::Resume],
        }
    }

    pub(super) fn key_hints(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        self.actions()
            .iter()
            .map(|action| (action.shortcut(), action.verb()))
    }
}

#[derive(Clone, Copy)]
pub(super) enum Field {
    Goal,
    Fear,
}

impl Field {
    fn name(self) -> &'static str {
        match self {
            Self::Goal => "goal",
            Self::Fear => "fear",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Goal => GOAL,
            Self::Fear => FEAR,
        }
    }
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Goal => "Closer to",
            Self::Fear => "If not",
        }
    }
    pub(super) fn current(self, context: &WorkContext) -> Option<&WorkLine> {
        match self {
            Self::Goal => context.goal.as_ref(),
            Self::Fear => context.fear.as_ref(),
        }
    }
    fn options(self, context: &WorkContext) -> &[WorkLine] {
        match self {
            Self::Goal => &context.goals,
            Self::Fear => &context.fears,
        }
    }
}

#[derive(Clone, Copy)]
enum MenuKind {
    Status,
    Park,
    Confirm(Action),
    Context(Field),
    Date,
    Custom(Field),
}

impl MenuKind {
    fn row_key(self, index: usize) -> String {
        match self {
            Self::Confirm(action) => format!("project-work-confirm-{}-{index}", action.wire()),
            _ => format!("project-work-option-{index}"),
        }
    }
}

struct Menu {
    kind: MenuKind,
    path: String,
    state: WorkState,
    anchor: String,
    index: usize,
    edit: TextEdit,
    opening_click: Option<(rune::PointerEvent, f64)>,
    error: Option<String>,
}

#[derive(Clone)]
enum Choice {
    Action(Action),
    Commit(Action),
    Indefinite,
    After(u64),
    Date,
    Option(Field, WorkLine),
    None(Field),
    Custom(Field),
    Cancel,
}

fn options(s: &State, menu: &Menu) -> Vec<(String, Option<String>, Choice)> {
    let label = |title: &str, choice| (title.to_owned(), None, choice);
    match menu.kind {
        MenuKind::Status => menu
            .state
            .actions()
            .iter()
            .map(|&action| label(action.verb(), Choice::Action(action)))
            .collect(),
        MenuKind::Park => vec![
            label("Until I resume it", Choice::Indefinite),
            label("Until tomorrow", Choice::After(1)),
            label(
                "Until next week",
                Choice::After(7 - u64::from(s.now().date_naive().weekday().num_days_from_monday())),
            ),
            label("Pick a date…", Choice::Date),
        ],
        MenuKind::Confirm(action) => vec![
            label(action.verb(), Choice::Commit(action)),
            label("Cancel", Choice::Cancel),
        ],
        MenuKind::Context(field) => {
            let context = s
                .projects
                .detail
                .as_ref()
                .and_then(|d| d.work_context.as_ref());
            let mut rows = context
                .into_iter()
                .flat_map(|value| field.options(value))
                .cloned()
                .map(|option| {
                    (
                        option.text.clone(),
                        Some(option.source.clone()),
                        Choice::Option(field, option),
                    )
                })
                .collect::<Vec<_>>();
            rows.push(label("None", Choice::None(field)));
            rows.push(label("Write another…", Choice::Custom(field)));
            rows
        }
        MenuKind::Date | MenuKind::Custom(_) => Vec::new(),
    }
}

fn open_menu(s: &mut State, path: String, kind: MenuKind, anchor: String, tx: &mut Tx) {
    if s.projects.work.pending.is_some() {
        return;
    }
    let Some(project) = s.projects.list.iter().find(|p| p.path == path) else {
        return;
    };
    tx.instant();
    s.projects.work.menu = Some(Menu {
        kind,
        path,
        state: project.work_state(s.now().timestamp_millis()),
        anchor,
        index: 0,
        edit: TextEdit::default(),
        opening_click: None,
        error: None,
    });
    tx.focus_when_shown(kind.row_key(0), true);
}

fn switch_menu(s: &mut State, kind: MenuKind, tx: &mut Tx) {
    if let Some(menu) = &mut s.projects.work.menu {
        tx.instant();
        menu.kind = kind;
        menu.index = 0;
        menu.opening_click = tx.press_point().map(|point| (point, tx.clock()));
        menu.error = None;
        menu.edit = TextEdit::default();
        tx.focus_when_shown(
            if matches!(kind, MenuKind::Date | MenuKind::Custom(_)) {
                EDIT.to_owned()
            } else {
                kind.row_key(0)
            },
            true,
        );
    }
}

fn dismiss(s: &mut State) {
    s.projects.work.menu = None;
}

fn close(s: &mut State, tx: &mut Tx) {
    if let Some(menu) = s.projects.work.menu.take() {
        tx.instant();
        tx.focus_when_shown(menu.anchor, true);
    }
}

pub(super) fn open_status(s: &mut State, tx: &mut Tx) {
    if let Some(path) = s.projects.selected.clone() {
        open_menu(s, path, MenuKind::Status, STATE_CHIP.into(), tx);
    }
}

pub(super) fn open_context(s: &mut State, field: Field, tx: &mut Tx) {
    if let Some(path) = s.projects.selected.clone() {
        open_menu(s, path, MenuKind::Context(field), field.key().into(), tx);
    }
}

pub(super) fn shortcut(s: &mut State, key: &str, path: String, tx: &mut Tx) {
    if tx.key_repeat() || s.projects.work.pending.is_some() {
        return;
    }
    let Some(project) = s.projects.list.iter().find(|p| p.path == path) else {
        return;
    };
    let state = project.work_state(s.now().timestamp_millis());
    let Some(&action) = state
        .actions()
        .iter()
        .find(|action| action.shortcut() == key)
    else {
        return;
    };
    let anchor = if s.projects.reader {
        STATE_CHIP.into()
    } else {
        format!("project-{path}")
    };
    let kind = match action {
        Action::Park => MenuKind::Park,
        Action::Settle | Action::Drop => MenuKind::Confirm(action),
        Action::Resume => MenuKind::Status,
    };
    open_menu(s, path, kind, anchor, tx);
    if matches!(action, Action::Resume) {
        submit_work(s, action, None, tx);
    }
}

fn request(s: &mut State, method: &str, params: Value, until: Option<i64>, tx: &mut Tx) {
    let Some(menu) = s.projects.work.menu.as_ref() else {
        return;
    };
    let path = menu.path.clone();
    if s.demo {
        if method == "projects.work.change" {
            let state = match params["action"].as_str() {
                Some("park") => WorkState::Parked,
                Some("settle") => WorkState::Done,
                Some("drop") => WorkState::Dropped,
                _ => WorkState::Active,
            };
            apply_work(s, &path, state, until);
        } else if let Some(context) = s
            .projects
            .detail
            .as_mut()
            .and_then(|detail| detail.work_context.as_mut())
        {
            let value = &params["value"];
            let line = value
                .get("option")
                .and_then(|v| decode(v.clone()).ok())
                .or_else(|| {
                    value["custom"].as_str().map(|text| WorkLine {
                        text: text.to_owned(),
                        source: "owner".into(),
                        reason: None,
                    })
                });
            if params["field"] == "goal" {
                context.goal = line;
            } else {
                context.fear = line;
            }
        }
        close(s, tx);
        return;
    }
    s.projects.work.pending = s
        .request_quiet(method, params)
        .map(|id| Pending { id, path, until });
    if s.projects.work.pending.is_some() {
        s.notice.clear();
        close(s, tx);
    } else if let Some(menu) = &mut s.projects.work.menu {
        menu.error = Some("Offline. Connect the bridge to make changes.".into());
    }
}

fn submit_work(s: &mut State, action: Action, until: Option<i64>, tx: &mut Tx) {
    let Some(menu) = &s.projects.work.menu else {
        return;
    };
    let mut params = json!({"path": menu.path, "expected": menu.state, "action": action.wire(), "confirmed": true});
    if let Some(until) = until {
        params["until"] = json!(until);
    }
    request(s, "projects.work.change", params, until, tx);
}

fn submit_context(s: &mut State, field: Field, value: Value, tx: &mut Tx) {
    let Some(menu) = &s.projects.work.menu else {
        return;
    };
    let params = json!({"path": menu.path, "field":field.name(), "value":value});
    request(s, "projects.context.change", params, None, tx);
}

fn local_date(date: NaiveDate) -> Option<i64> {
    // Some zones change offset at midnight. Use the first valid hour that day.
    (0..24).find_map(|hour| {
        Local
            .from_local_datetime(&date.and_hms_opt(hour, 0, 0)?)
            .earliest()
            .map(|at| at.timestamp_millis())
    })
}

fn choose_option(s: &mut State, index: usize, tx: &mut Tx) {
    let Some(menu) = &s.projects.work.menu else {
        return;
    };
    let Some((_, _, choice)) = options(s, menu).into_iter().nth(index) else {
        return;
    };
    match choice {
        Choice::Action(Action::Park) => switch_menu(s, MenuKind::Park, tx),
        Choice::Action(Action::Resume) => submit_work(s, Action::Resume, None, tx),
        Choice::Action(action) => switch_menu(s, MenuKind::Confirm(action), tx),
        Choice::Commit(action) => {
            // A second click at the opening point may land on the newly drawn confirm row.
            if let Some(((opening, at), click)) = menu.opening_click.zip(tx.press_point())
                && tx.clock() - at <= 0.5
                && (opening.window_x - click.window_x).hypot(opening.window_y - click.window_y)
                    <= 4.
            {
                return;
            }
            submit_work(s, action, None, tx);
        }
        Choice::Indefinite => submit_work(s, Action::Park, None, tx),
        Choice::After(days) => {
            if let Some(until) = s
                .now()
                .date_naive()
                .checked_add_days(Days::new(days))
                .and_then(local_date)
            {
                submit_work(s, Action::Park, Some(until), tx);
            }
        }
        Choice::Date => switch_menu(s, MenuKind::Date, tx),
        Choice::Option(field, option) => submit_context(s, field, json!({"option":option}), tx),
        Choice::None(field) => submit_context(s, field, Value::Null, tx),
        Choice::Custom(field) => switch_menu(s, MenuKind::Custom(field), tx),
        Choice::Cancel => close(s, tx),
    }
}

fn submit_edit(s: &mut State, tx: &mut Tx) {
    let Some(menu) = &s.projects.work.menu else {
        return;
    };
    let value = menu.edit.text.trim();
    match menu.kind {
        MenuKind::Date => {
            let until = NaiveDate::parse_from_str(value, "%Y-%m-%d")
                .ok()
                .and_then(local_date)
                .filter(|at| *at > s.now().timestamp_millis());
            if let Some(until) = until {
                submit_work(s, Action::Park, Some(until), tx);
            } else if let Some(menu) = &mut s.projects.work.menu {
                menu.error = Some("Enter a future date as YYYY-MM-DD.".into());
            }
        }
        MenuKind::Custom(field) if !value.is_empty() && value.encode_utf16().count() <= 4000 => {
            submit_context(s, field, json!({"custom":value}), tx);
        }
        MenuKind::Custom(_) => {
            if let Some(menu) = &mut s.projects.work.menu {
                menu.error = Some("Enter some text (up to 4,000 characters).".into());
            }
        }
        _ => {}
    }
}

pub(crate) fn menu_open(s: &State) -> bool {
    s.projects.work.menu.is_some()
}

pub(crate) fn menu_mode(s: &State) -> Option<&'static str> {
    Some(match s.projects.work.menu.as_ref()?.kind {
        MenuKind::Status => "WORK STATE",
        MenuKind::Park => "PARK",
        MenuKind::Confirm(Action::Settle) => "SETTLE",
        MenuKind::Confirm(_) => "DROP",
        MenuKind::Context(Field::Goal) => "CLOSER TO",
        MenuKind::Context(Field::Fear) => "IF NOT",
        MenuKind::Date | MenuKind::Custom(_) => "INSERT",
    })
}

pub(super) fn menu_hints(s: &State) -> Option<Vec<(&'static str, &'static str)>> {
    let menu = s.projects.work.menu.as_ref()?;
    let mut hints = match menu.kind {
        MenuKind::Date => vec![("↩", "Park")],
        MenuKind::Custom(_) => vec![("↩", "Save")],
        MenuKind::Confirm(action) if menu.index != 0 => {
            vec![(action.shortcut(), action.verb()), ("↩", "Cancel")]
        }
        MenuKind::Confirm(Action::Settle) => vec![("d / ↩", "Settle")],
        MenuKind::Confirm(_) => vec![("x / ↩", "Drop")],
        _ => vec![("j/k", "Move"), ("↩", "Choose")],
    };
    hints.push(("Esc", "Cancel"));
    Some(hints)
}

pub(crate) fn key(s: &mut State, event: &KeyEvent, input: &str, tx: &mut Tx) -> bool {
    let Some(menu) = &s.projects.work.menu else {
        return false;
    };
    if event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.logo {
        return false;
    }
    if event.key == Key::Escape {
        close(s, tx);
        return true;
    }
    if matches!(menu.kind, MenuKind::Date | MenuKind::Custom(_)) {
        if event.key == Key::Enter && !event.mods.shift && tx.focused() == Some(EDIT) {
            if !tx.key_repeat() {
                submit_edit(s, tx);
            }
            return true;
        }
        return false;
    }
    if !event.mods.shift {
        let choice = match menu.kind {
            MenuKind::Status => menu
                .state
                .actions()
                .iter()
                .position(|a| a.shortcut() == input),
            MenuKind::Confirm(action) if action.shortcut() == input => Some(0),
            _ => None,
        };
        if let Some(index) = choice.or_else(|| (event.key == Key::Enter).then_some(menu.index)) {
            if !tx.key_repeat() {
                choose_option(s, index, tx);
            }
            return true;
        }
    }
    let len = options(s, menu).len();
    if matches!(input, "j" | "k") && len > 0 {
        let i = if input == "j" {
            (menu.index + 1).min(len - 1)
        } else {
            menu.index.saturating_sub(1)
        };
        let key = menu.kind.row_key(i);
        if let Some(menu) = &mut s.projects.work.menu {
            menu.index = i;
        }
        tx.focus_when_shown(key.clone(), true);
        tx.scroll_into_view(key);
        return true;
    }
    false
}

pub(crate) fn menu(s: &State, width: f32, compact: bool) -> Option<El> {
    let menu = s.projects.work.menu.as_ref()?;
    let title = match menu.kind {
        MenuKind::Status => "Work state",
        MenuKind::Park => "Park this work",
        MenuKind::Confirm(Action::Settle) => "Settle this work?",
        MenuKind::Confirm(_) => "Drop this work?",
        MenuKind::Context(Field::Goal) => "Choose its goal",
        MenuKind::Context(Field::Fear) => "Choose what could go wrong",
        MenuKind::Date => "Park until a date",
        MenuKind::Custom(_) => "Write another",
    };
    let mut popover = col()
        .key("project-work-menu")
        .role("dialog")
        .label(title)
        .w((width - 24.).clamp(0., 330.))
        .anchored_fit(&menu.anchor, Side::Bottom, Align::Start, 6.)
        .padding(8.)
        .gap(4.)
        .radius(5.)
        .fill(paint(PANEL))
        .border(1., paint(POPOVER_BORDER))
        .shadow(8., 20., Color::BLACK.alpha(0.24))
        .frame_motion(rune::Anim::INSTANT)
        .modal(true, dismiss)
        .on_escape(close)
        .key_layer(move |s, e, tx| crate::ui::project_work_key(s, e, tx, compact))
        .child(
            row()
                .px(6.)
                .h(24.)
                .gap(8.)
                .center_y()
                .child(
                    text(title)
                        .font(TextStyle::new(14., 600.).lh(20.))
                        .color(paint(TITLE))
                        .truncate(),
                )
                .child(el().grow(1.).h(1.).fill(paint(HAIR)).a11y_hidden()),
        );
    if matches!(
        menu.kind,
        MenuKind::Confirm(_) | MenuKind::Park | MenuKind::Date
    ) && let Some(project) = s.projects.list.iter().find(|p| p.path == menu.path)
    {
        popover = popover.child(
            text(&project.name)
                .key("project-work-subject")
                .font(TextStyle::new(15., 560.).lh(20.))
                .color(paint(TITLE))
                .px(6.)
                .max_lines(2)
                .help_when_truncated(&project.name),
        );
    }
    if matches!(menu.kind, MenuKind::Date | MenuKind::Custom(_)) {
        let date = matches!(menu.kind, MenuKind::Date);
        popover = popover
            .child(
                text_input(&menu.edit, TextStyle::new(14., 450.).lh(20.))
                    .key(EDIT)
                    .label(if date { "Date" } else { "Project context" })
                    .placeholder(
                        if date { "YYYY-MM-DD" } else { "Write your own" },
                        paint(META),
                    )
                    .w_full()
                    .h(36.)
                    .single_line()
                    .align_y(Align::Center)
                    .px(8.)
                    .color(paint(TITLE))
                    .caret_color(paint(ACCENT))
                    .fill(paint(WELL))
                    .border(1., paint(LINE))
                    .radius(4.)
                    .focus_ring(g::FOCUS_WIDTH, 0., g::paint(g::FOCUS))
                    .on_edit(|s: &mut State| &mut s.projects.work.menu.as_mut().unwrap().edit),
            )
            .child(
                button(
                    "project-work-save",
                    if date { "Park" } else { "Save" },
                    true,
                )
                .on_press(submit_edit),
            );
    } else {
        let mut rows = col().padding(2.).gap(2.);
        let mut previous_source = None;
        for (i, (name, source, choice)) in options(s, menu).into_iter().enumerate() {
            if source.is_some() && source != previous_source {
                rows = rows.child(
                    g::caption(
                        format!("FROM · {}", source.as_deref().unwrap_or_default()),
                        META,
                    )
                    .px(6.)
                    .pt(4.)
                    .max_lines(2),
                );
            }
            previous_source = source;
            let current = |field: Field| {
                s.projects
                    .detail
                    .as_ref()
                    .and_then(|detail| detail.work_context.as_ref())
                    .and_then(|context| field.current(context))
            };
            let checked = match &choice {
                Choice::Option(field, option) => Some(current(*field) == Some(option)),
                Choice::None(field) => Some(current(*field).is_none()),
                _ => None,
            };
            let binding = match choice {
                Choice::Action(action) => Some(action.shortcut()),
                Choice::Commit(Action::Settle) => Some("d or ↩"),
                Choice::Commit(_) => Some("x or ↩"),
                Choice::Cancel => Some("Esc"),
                _ => None,
            };
            let key = menu.kind.row_key(i);
            let confirm = matches!(choice, Choice::Commit(_));
            let tone = match &choice {
                Choice::Commit(Action::Drop) => DANGER,
                Choice::Commit(_) => ACCENT,
                _ => TITLE,
            };
            let mut control = row()
                .key(&key)
                .role("button")
                .label(&name)
                .min_h(32.)
                .px(8.)
                .py(6.)
                .gap(8.)
                .center_y()
                .radius(4.)
                .fill(paint(if menu.index == i { SEGMENT } else { g::CLEAR }))
                .hover_fill(paint(SELECTED))
                .frame_motion(rune::Anim::INSTANT)
                .focusable(true)
                .focus_ring(g::FOCUS_WIDTH, 0., g::paint(g::FOCUS))
                .on_focus_change(move |s: &mut State, focused, _| {
                    if focused && let Some(menu) = &mut s.projects.work.menu {
                        menu.index = i;
                    }
                })
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    // Only the advertised keyboard paths can commit. Ignore old row
                    // events queued while a different menu was still presented.
                    if (!confirm || !tx.by_keys())
                        && s.projects
                            .work
                            .menu
                            .as_ref()
                            .is_some_and(|menu| menu.kind.row_key(i) == key)
                    {
                        choose_option(s, i, tx);
                    }
                });
            if let Some(selected) = checked {
                control = control.role("radio").checked(selected).child(
                    row()
                        .size(12., 12.)
                        .center()
                        .radius(3.)
                        .border(1., paint(if selected { ACCENT } else { META }))
                        .child(el().size(6., 6.).radius(1.).fill(paint(if selected {
                            ACCENT
                        } else {
                            g::CLEAR
                        }))),
                );
            }
            control = control.child(
                text(name)
                    .font(TextStyle::new(13., 500.).lh(18.))
                    .color(paint(tone))
                    .wrap_anywhere()
                    .grow(1.)
                    .min_w(0.),
            );
            if let Some(binding) = binding {
                control = control.child(
                    text(binding)
                        .font(TextStyle::new(13., 500.).lh(18.))
                        .color(paint(META)),
                );
            }
            rows = rows.child(control);
        }
        popover = popover.child(
            col()
                .max_h(310.)
                .scroll(rune::ScrollSpec::default())
                .child(rows),
        );
    }
    if let Some(error) = &menu.error {
        popover = popover.child(
            small(g::system_copy(error))
                .color(paint(DANGER))
                .px(6.)
                .max_lines(3)
                .help_when_truncated(error),
        );
    }
    Some(popover)
}

fn apply_work(s: &mut State, path: &str, state: WorkState, until: Option<i64>) {
    if let Some(project) = s.projects.list.iter_mut().find(|p| p.path == path) {
        project.work_state = Some(state);
        project.parked_until = until;
    }
    if matches!(state, WorkState::Done | WorkState::Dropped)
        && s.projects.selected.as_deref() == Some(path)
    {
        // Keep the selected row visible for the owner to inspect or bring back.
        s.projects.work.expanded = true;
    }
}

pub(super) fn receive(s: &mut State, id: u64, method: &str, result: Result<Value, String>) {
    if s.projects
        .work
        .pending
        .as_ref()
        .is_none_or(|pending| pending.id != id)
    {
        return;
    }
    let pending = s.projects.work.pending.take().unwrap();
    let notice = match result {
        Err(error) => {
            open(s);
            s.refresh_project_queue();
            Some(error)
        }
        Ok(value) if method == "projects.work.change" => {
            if let Ok(state) = decode::<WorkState>(value["state"].clone()) {
                apply_work(s, &pending.path, state, pending.until);
                s.apply_project_park(&pending.path, decode(value["parked"].clone()).ok());
            }
            open(s);
            s.refresh_project_queue();
            value["warning"].as_str().map(str::to_owned)
        }
        Ok(value) => {
            if s.projects.selected.as_deref() == Some(&pending.path)
                && let Some(detail) = &mut s.projects.detail
                && let Ok(context) = decode::<WorkContext>(value)
            {
                detail.work_context = Some(context);
            }
            open(s);
            None
        }
    };
    if s.show_projects && s.projects.selected.as_deref() == Some(&pending.path) {
        s.notice = notice.as_deref().map(g::system_copy).unwrap_or_default();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn fixture_ui() -> Runtime<State> {
        let mut s = State::default();
        fixture(&mut s);
        s.demo = true;
        s.show_projects = true;
        s.projects.reader = true;
        let old = s.now().timestamp_millis() - 8 * 86_400_000;
        s.projects.list[1].activity_at = Some(old);
        s.projects.detail.as_mut().unwrap().work_context = Some(
            decode(json!({
                "goal": {"text":"One place for agent work", "source":"project"},
                "fear": {"text":"Work remains scattered", "source":"area · Plugins", "reason":"The current workflow has five steps."},
                "doneWhen":"The reviewed memo is available.",
                "goals": [{"text":"One place for agent work", "source":"project"}],
                "fears": [
                    {"text":"Work remains scattered", "source":"area · Plugins", "reason":"The current workflow has five steps."},
                    {"text":"The memo remains unreviewed", "source":"project"}
                ]
            })).unwrap(),
        );
        let mut rt = Runtime::new(s, crate::ui::view, (1080., 820.), Env::default());
        rt.frame(0.);
        rt
    }

    fn key(rt: &mut Runtime<State>, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Default::default(),
        });
        rt.frame(0.);
    }

    fn letter(rt: &mut Runtime<State>, letter: &str) {
        key(rt, Key::Text(letter.into()));
    }

    fn click(rt: &mut Runtime<State>, target: &str) {
        let (x, y) = rt
            .find(target)
            .unwrap_or_else(|| panic!("missing {target}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.);
    }

    #[test]
    fn state_chip_and_shortcuts_share_confirmed_work_transitions() {
        let mut rt = fixture_ui();
        assert!(rt.find("projects-group-Forgotten").is_some());
        assert!(rt.find("projects-group-Active").is_some());
        click(&mut rt, STATE_CHIP);
        assert!(rt.find("project-work-menu").is_some());
        click(&mut rt, "project-work-option-0"); // Park
        key(&mut rt, Key::Enter); // Until I resume it.
        assert!(rt.find("projects-group-Parked").is_some());
        assert!(rt.state.projects.list[0].parked_until.is_none());
        letter(&mut rt, "b");
        assert!(rt.find("projects-group-Parked").is_none());
        letter(&mut rt, "d");
        key(&mut rt, Key::Escape);
        assert!(!rt.state.projects.list[0].group(i64::MAX).finished());
        letter(&mut rt, "d");
        key(&mut rt, Key::Enter);
        assert!(rt.find("projects-group-Done").is_some());
        click(&mut rt, SETTLED);
        assert!(rt.find("projects-group-Done").is_none());
        click(&mut rt, SETTLED);
        assert!(rt.find("projects-group-Done").is_some());
        click(&mut rt, "project-projects/native-demo");
        letter(&mut rt, "b");
        letter(&mut rt, "x");
        letter(&mut rt, "x");
        assert!(rt.find("projects-group-Dropped").is_some());
    }

    fn labels_in(rt: &Runtime<State>, key: &str) -> Vec<String> {
        let elements = rt.elements();
        let root = elements
            .iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap();
        let prefix = format!("{}/", root.path);
        elements
            .into_iter()
            .filter(|e| e.path.starts_with(&prefix) && !e.exiting)
            .filter_map(|e| e.text)
            .collect()
    }

    fn assert_in(rt: &Runtime<State>, key: &str, labels: &[&str]) {
        let actual = labels_in(rt, key);
        for label in labels {
            assert!(
                actual.iter().any(|text| text == label),
                "missing {label} in {actual:?}"
            );
        }
    }

    fn physical(
        rt: &mut Runtime<State>,
        key: Key,
        code: rune::PhysicalKeyCode,
        pressed: bool,
        repeat: bool,
    ) {
        let mods = rune::Mods::default();
        rt.physical_key_input(
            rune::PhysicalInput::Key {
                key: code,
                mods,
                pressed,
                repeat,
                text: None,
                consumed_mods: Default::default(),
            },
            KeyEvent { key, mods },
            None,
        );
        rt.frame(1. / 60.);
    }

    #[test]
    fn settle_and_drop_require_a_fresh_confirm_key_and_escape_cancels() {
        use rune::PhysicalKeyCode::{Enter, KeyD, KeyX};
        for (binding, code, action, title, state) in [
            (
                "d",
                KeyD,
                Action::Settle,
                "Settle this work?",
                WorkState::Done,
            ),
            (
                "x",
                KeyX,
                Action::Drop,
                "Drop this work?",
                WorkState::Dropped,
            ),
        ] {
            for alternate in [false, true] {
                let mut rt = fixture_ui();
                let action_key = Key::Text(binding.into());
                letter(&mut rt, binding);
                key(&mut rt, Key::Escape);
                assert!(!menu_open(&rt.state));
                assert!(rt.state.projects.list[0].work_state.is_none());

                physical(&mut rt, action_key.clone(), code, true, false);
                let focused = MenuKind::Confirm(action).row_key(0);
                assert_eq!(rt.presented_focus_key(), Some(focused.as_str()));
                assert_in(
                    &rt,
                    "project-work-menu",
                    &[title, rt.state.projects.list[0].name.as_str()],
                );
                physical(&mut rt, action_key.clone(), code, true, true);
                physical(&mut rt, action_key.clone(), code, false, false);
                letter(&mut rt, if binding == "d" { "x" } else { "d" });
                letter(&mut rt, " ");
                assert!(menu_open(&rt.state));
                assert!(rt.state.projects.list[0].work_state.is_none());
                if alternate {
                    physical(&mut rt, Key::Enter, Enter, true, false);
                } else {
                    physical(&mut rt, action_key, code, true, false);
                }
                assert!(!menu_open(&rt.state));
                assert!(rt.state.projects.list[0].work_state == Some(state));
            }
        }
    }

    #[test]
    fn work_state_and_confirmation_render_keyed_commands_for_each_state() {
        for (state, expected) in [
            (
                WorkState::Active,
                &["Park", "z", "Settle", "d", "Drop", "x"][..],
            ),
            (
                WorkState::Parked,
                &["Bring back", "b", "Settle", "d", "Drop", "x"][..],
            ),
            (WorkState::Done, &["Bring back", "b"][..]),
            (WorkState::Dropped, &["Bring back", "b"][..]),
        ] {
            let mut rt = fixture_ui();
            rt.state.projects.list[0].work_state = Some(state);
            rt.frame(0.);
            click(&mut rt, STATE_CHIP);
            assert_in(&rt, "keyboard-legend", &["WORK STATE", "↩", "Choose"]);
            assert_in(&rt, "project-work-menu", expected);
            let elements = rt.elements();
            assert_eq!(
                elements
                    .iter()
                    .filter(|e| !e.exiting
                        && e.path.contains("project-work-menu")
                        && e.role == "button")
                    .count(),
                expected.len() / 2
            );
            assert!(!elements
                .iter()
                .any(|e| e.path.contains("project-work-menu") && e.role == "radio"));

            if matches!(state, WorkState::Active | WorkState::Parked) {
                for (binding, keycap, mode, action, result) in [
                    ("d", "d or ↩", "SETTLE", Action::Settle, WorkState::Done),
                    ("x", "x or ↩", "DROP", Action::Drop, WorkState::Dropped),
                ] {
                    let before = rt.state.projects.list[0].work_state;
                    letter(&mut rt, binding);
                    let confirm_key = MenuKind::Confirm(action).row_key(0);
                    assert_eq!(rt.presented_focus_key(), Some(confirm_key.as_str()));
                    assert_in(&rt, "keyboard-legend", &[mode, "Esc"]);
                    assert_in(
                        &rt,
                        "project-work-menu",
                        &[action.verb(), keycap, "Cancel", "Esc"],
                    );
                    assert!(!rt
                        .elements()
                        .iter()
                        .any(|e| e.path.contains("project-work-menu") && e.role == "radio"));
                    assert!(rt.state.projects.list[0].work_state == before);
                    click(&mut rt, &confirm_key);
                    assert!(rt.state.projects.list[0].work_state == Some(result));
                    letter(&mut rt, "b");
                    click(&mut rt, STATE_CHIP);
                }
            } else {
                assert!(!labels_in(&rt, "project-work-menu")
                    .iter()
                    .any(|text| text == "Settle" || text == "Drop"));
            }
        }
    }

    #[test]
    fn returning_from_status_requires_a_second_non_repeating_return() {
        let mut rt = fixture_ui();
        click(&mut rt, STATE_CHIP);
        letter(&mut rt, "j"); // Settle.
        use rune::PhysicalKeyCode::Enter;
        physical(&mut rt, Key::Enter, Enter, true, false);
        assert_in(&rt, "project-work-menu", &["Settle this work?"]);
        physical(&mut rt, Key::Enter, Enter, true, true);
        assert!(rt.state.projects.list[0].work_state.is_none());
        physical(&mut rt, Key::Enter, Enter, false, false);
        physical(&mut rt, Key::Enter, Enter, true, false);
        assert!(rt.state.projects.list[0].work_state == Some(WorkState::Done));
    }

    #[test]
    fn pointer_release_opens_confirmation_and_clicking_confirm_commits() {
        let mut rt = fixture_ui();
        for (row, action, target) in [
            ("project-work-option-1", Action::Settle, WorkState::Done),
            ("project-work-option-2", Action::Drop, WorkState::Dropped),
        ] {
            click(&mut rt, STATE_CHIP);
            let cancel = MenuKind::Confirm(action).row_key(1);
            let confirm = MenuKind::Confirm(action).row_key(0);
            let point = rt.find(row).unwrap();
            rt.pointer_down(point.0, point.1);
            rt.frame(0.5);
            assert!(rt.find(&confirm).is_none());
            rt.pointer_up(point.0, point.1);
            rt.frame(0.);
            assert_eq!(rt.presented_focus_key(), Some(confirm.as_str()));
            assert!(
                rt.state.projects.list[0].work_state(rt.state.now().timestamp_millis())
                    == WorkState::Active
            );
            click(&mut rt, &cancel);
            assert!(!menu_open(&rt.state));
            assert!(
                rt.state.projects.list[0].work_state(rt.state.now().timestamp_millis())
                    == WorkState::Active
            );

            click(&mut rt, STATE_CHIP);
            click(&mut rt, row);
            click(&mut rt, &confirm);
            assert!(rt.state.projects.list[0].work_state == Some(target));
            letter(&mut rt, "b");
        }
    }

    #[test]
    fn double_click_cannot_confirm_a_row_that_appears_under_the_pointer() {
        let mut rt = fixture_ui();
        let confirm = MenuKind::Confirm(Action::Settle).row_key(0);
        let command = "project-work-option-1";
        click(&mut rt, STATE_CHIP);
        let before = rt.presented(command).unwrap().0;
        letter(&mut rt, "d");
        let after = rt.presented(&confirm).unwrap().0;
        let overlap = (
            before[1].max(after[1]),
            (before[1] + before[3]).min(after[1] + after[3]),
        );
        assert!(
            overlap.0 < overlap.1,
            "the mouse repeat must reach the confirmation row"
        );
        let point = (before[0] + before[2] / 2., (overlap.0 + overlap.1) / 2.);
        key(&mut rt, Key::Escape);
        click(&mut rt, STATE_CHIP);
        for _ in 0..2 {
            rt.pointer_down(point.0, point.1);
            rt.pointer_up(point.0, point.1);
            rt.frame(0.1);
        }
        assert!(rt.find(&confirm).is_some());
        assert!(rt.state.projects.list[0].work_state.is_none());
        let next = (point.0 + 16., point.1);
        rt.pointer_down(next.0, next.1);
        rt.pointer_up(next.0, next.1);
        rt.frame(0.);
        assert!(rt.state.projects.list[0].work_state == Some(WorkState::Done));
    }

    #[test]
    fn project_help_always_lists_bring_back_and_narrow_footer_keeps_work_actions() {
        let mut rt = fixture_ui();
        letter(&mut rt, "?");
        assert_in(&rt, "keys", &["b", "Bring back"]);
        key(&mut rt, Key::Escape);
        let mut narrow = Runtime::new(rt.state, crate::ui::view, (560., 820.), Env::default());
        narrow.frame(0.);
        assert_in(
            &narrow,
            "keyboard-legend",
            &["d", "Settle", "z", "Park", "x", "Drop"],
        );
        letter(&mut narrow, "z");
        assert_in(&narrow, "keyboard-legend", &["PARK", "j/k", "↩", "Choose"]);
        key(&mut narrow, Key::Enter);
        assert_in(
            &narrow,
            "keyboard-legend",
            &["b", "Bring back", "d", "Settle", "x", "Drop"],
        );
        letter(&mut narrow, "?");
        assert_in(&narrow, "keys", &["b", "Bring back"]);
    }

    #[test]
    fn project_context_precedes_done_when_and_chooser_changes_the_source() {
        let mut rt = fixture_ui();
        let top = |rt: &Runtime<State>, key| rt.presented(key).unwrap().0[1];
        assert!(top(&rt, GOAL) < top(&rt, FEAR));
        assert!(top(&rt, FEAR) < top(&rt, "project-work-done-when"));
        assert!(top(&rt, "project-work-done-when") < top(&rt, "project-task-demo-2"));
        letter(&mut rt, "g");
        letter(&mut rt, "j");
        assert_eq!(rt.presented_focus_key(), Some(FEAR));
        key(&mut rt, Key::Enter);
        assert_in(&rt, "keyboard-legend", &["IF NOT", "j/k", "↩", "Choose"]);
        assert!(rt
            .elements()
            .iter()
            .any(|e| e.path.contains("project-work-menu") && e.role == "radio"));
        letter(&mut rt, "j");
        key(&mut rt, Key::Enter);
        let context = rt
            .state
            .projects
            .detail
            .as_ref()
            .unwrap()
            .work_context
            .as_ref()
            .unwrap();
        assert_eq!(context.fear.as_ref().unwrap().source, "project");
        assert_eq!(
            context.fear.as_ref().unwrap().text,
            "The memo remains unreviewed"
        );
        click(&mut rt, GOAL);
        assert_in(&rt, "keyboard-legend", &["CLOSER TO"]);
        click(&mut rt, "project-work-option-2"); // Write another.
        assert_eq!(rt.presented_focus_key(), Some(EDIT));
        assert_in(
            &rt,
            "keyboard-legend",
            &["INSERT", "↩", "Save", "Esc", "Cancel"],
        );
        assert!(!labels_in(&rt, "keyboard-legend")
            .iter()
            .any(|text| text == "j/k"));
        letter(&mut rt, "j");
        letter(&mut rt, "k");
        letter(&mut rt, " Corrected goal");
        key(&mut rt, Key::Enter);
        let context = rt
            .state
            .projects
            .detail
            .as_ref()
            .unwrap()
            .work_context
            .as_ref()
            .unwrap();
        assert_eq!(context.goal.as_ref().unwrap().source, "owner");
        assert_eq!(context.goal.as_ref().unwrap().text, "jk Corrected goal");
    }

    #[test]
    fn overview_followup_addresses_the_designated_captain() {
        let mut rt = fixture_ui();
        rt.update(|s, _| {
            s.projects.detail.as_mut().unwrap().captain = Captain::Resolved {
                session_id: "demo:ses_notes".into(),
            };
            s.projects.selected_session = Some("demo:ses_review".into());
        });
        rt.frame(0.);
        assert_in(
            &rt,
            "project-followup-shell",
            &["Stream · Capture implementation notes"],
        );
        letter(&mut rt, "i");
        assert!(rt.state.projects.tab == Tab::Tasks);
        assert_eq!(
            rt.presented_focus_key(),
            Some("project-captain-followup-demo:ses_notes")
        );
        key(&mut rt, Key::Escape);
        letter(&mut rt, "m");
        assert_eq!(
            rt.presented_focus_key(),
            Some("project-session-demo:ses_review")
        );
        letter(&mut rt, "t");
        assert_in(
            &rt,
            "project-followup-shell",
            &["Stream · Capture implementation notes"],
        );
    }

    #[test]
    fn tasks_hides_the_composer_for_unverified_captains() {
        let mut rt = fixture_ui();
        for (captain, pending, error, expected) in [
            (Captain::None, false, false, "no linked Stream"),
            (
                Captain::Ambiguous,
                false,
                false,
                "More than one Stream is linked",
            ),
            (
                Captain::Unavailable { reason: None },
                false,
                false,
                "Couldn’t verify Stream",
            ),
            (
                Captain::Resolved {
                    session_id: "demo:missing".into(),
                },
                false,
                false,
                "Couldn’t verify Stream",
            ),
            (
                Captain::Resolved {
                    session_id: "demo:ses_builder".into(),
                },
                false,
                true,
                "Couldn’t verify Stream",
            ),
            (
                Captain::Resolved {
                    session_id: "demo:ses_builder".into(),
                },
                true,
                false,
                "Checking the project’s Stream",
            ),
        ] {
            rt.update(|s, _| {
                s.projects.detail.as_mut().unwrap().captain = captain;
                s.projects.detail_request = pending.then_some(42);
                s.projects.detail_error = error.then(|| "Disconnected".into());
            });
            rt.frame(0.);
            assert!(rt.find("project-followup-shell").is_none());
            assert!(!keyboard::key_hints(&rt.state)
                .iter()
                .any(|(_, hint)| *hint == "Follow up to Stream"));
            letter(&mut rt, "i");
            assert!(rt.state.notice.contains(expected), "{}", rt.state.notice);
            assert!(rt.state.projects.tab == Tab::Tasks);
        }
    }

    #[test]
    fn captain_change_does_not_move_the_draft_to_the_new_recipient() {
        let mut rt = fixture_ui();
        letter(&mut rt, "i");
        letter(&mut rt, "Draft for the former captain");
        rt.update(|s, tx| {
            tx.instant();
            s.projects.detail_request = Some(42);
        });
        rt.frame(0.);
        assert!(rt.find("project-followup-shell").is_none());
        rt.update(|s, tx| {
            tx.instant();
            let mut refreshed = s.projects.detail.clone().unwrap();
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
        assert_in(
            &rt,
            "project-followup-shell",
            &["Stream · Review interaction details"],
        );
        assert!(!labels_in(&rt, "project-followup-shell")
            .iter()
            .any(|value| value == "Draft for the former captain"));
        letter(&mut rt, "m");
        assert_eq!(
            rt.presented_focus_key(),
            Some("project-session-demo:ses_review"),
            "Tasks → Sessions should leave the former editor"
        );
        letter(&mut rt, "j");
        assert_eq!(
            rt.presented_focus_key(),
            Some("project-session-demo:ses_builder")
        );
        assert_in(
            &rt,
            "project-followup-shell",
            &["Draft for the former captain"],
        );
    }

    #[test]
    fn park_date_validation_and_expiration_do_not_require_a_second_action() {
        let mut rt = fixture_ui();
        letter(&mut rt, "z");
        click(&mut rt, "project-work-option-3");
        assert_in(
            &rt,
            "keyboard-legend",
            &["INSERT", "↩", "Park", "Esc", "Cancel"],
        );
        assert!(!labels_in(&rt, "keyboard-legend")
            .iter()
            .any(|text| text == "j/k"));
        key(&mut rt, Key::Enter);
        assert!(rt
            .state
            .projects
            .work
            .menu
            .as_ref()
            .unwrap()
            .error
            .is_some());
        let next = rt
            .state
            .now()
            .date_naive()
            .checked_add_days(Days::new(1))
            .unwrap();
        letter(&mut rt, &next.format("%Y-%m-%d").to_string());
        key(&mut rt, Key::Enter);
        let summary = &rt.state.projects.list[0];
        let until = summary.parked_until.unwrap();
        assert_eq!(summary.group(until - 1).title(), "Parked");
        assert_eq!(summary.group(until).title(), "Active");
    }
}
