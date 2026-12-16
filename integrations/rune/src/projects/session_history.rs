use super::*;
use rune::{Tx, row};

#[derive(Default)]
pub(crate) struct History {
    opened: Option<Opened>,
    target: Option<(String, String)>,
}

struct Opened {
    session_id: String,
    items: Vec<Item>,
    cursor: Option<String>,
    request: Option<u64>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Item {
    id: String,
    role: Role,
    text: String,
    at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Role {
    User,
    Assistant,
    Inbox,
}

#[derive(Deserialize)]
struct Page {
    items: Vec<Item>,
    cursor: Option<String>,
}

impl History {
    pub(crate) fn awaiting_first(&self, rpc: u64) -> bool {
        self.opened
            .as_ref()
            .is_some_and(|o| o.request == Some(rpc) && o.items.is_empty())
    }

    pub(crate) fn preview(&mut self, id: &str, items: Value) {
        self.opened = Some(Opened {
            session_id: id.into(),
            items: serde_json::from_value(items).unwrap(),
            cursor: None,
            request: None,
            error: None,
        });
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn cancel_target(&mut self) {
        self.target = None;
    }

    pub(super) fn has_target(&self) -> bool {
        self.target.is_some()
    }

    pub(super) fn take_target_for(&mut self, path: &str) -> Option<(String, String)> {
        self.target.take().filter(|(target, _)| target == path)
    }

    pub(super) fn restore_target(&mut self, target: Option<(String, String)>) {
        self.target = target;
    }

    pub(super) fn retain_session(&mut self, detail: &Detail) {
        if self.opened.as_ref().is_some_and(|open| {
            !detail
                .sessions
                .iter()
                .any(|session| session.id == open.session_id)
        }) {
            self.opened = None;
        }
    }

    pub(crate) fn expanded(&self, id: &str) -> bool {
        self.opened
            .as_ref()
            .is_some_and(|open| open.session_id == id)
    }
}

pub(super) fn disclosure_key(id: &str) -> String {
    format!("project-history-toggle-{id}")
}

pub(super) fn toggle(s: &mut State, id: &str) {
    if !s.show_projects
        || !s.projects.reader
        || s.projects.tab != Tab::Sessions
        || !s
            .projects
            .detail
            .as_ref()
            .is_some_and(|detail| detail.sessions.iter().any(|session| session.id == id))
    {
        return;
    }
    keyboard::select_session(s, id);
    if s.projects.history.expanded(id) {
        s.projects.history.opened = None;
    } else {
        expand(s, id);
    }
}

fn expand(s: &mut State, id: &str) {
    open_history(s, id, false, false);
}

pub(crate) fn open_history(s: &mut State, id: &str, standalone: bool, reload: bool) {
    let history = if standalone {
        &mut s.sessions.history
    } else {
        &mut s.projects.history
    };
    if history.expanded(id) && !reload {
        return;
    }
    history.opened = Some(Opened {
        session_id: id.to_owned(),
        items: Vec::new(),
        cursor: None,
        request: None,
        error: None,
    });
    request(s, id, standalone);
}

fn request(s: &mut State, id: &str, standalone: bool) {
    let history = if standalone {
        &s.sessions.history
    } else {
        &s.projects.history
    };
    let Some(open) = history
        .opened
        .as_ref()
        .filter(|open| open.session_id == id && open.request.is_none())
    else {
        return;
    };
    let params = match &open.cursor {
        Some(cursor) => json!({"sessionID": id, "cursor": cursor}),
        None => json!({"sessionID": id}),
    };
    let request = s.request_quiet("session.history", params);
    let history = if standalone {
        &mut s.sessions.history
    } else {
        &mut s.projects.history
    };
    let open = history.opened.as_mut().unwrap();
    open.request = request;
    open.error = request
        .is_none()
        .then(|| "Offline. Connect the bridge to load history.".into());
}

pub(super) fn receive(s: &mut State, id: u64, result: Result<Value, String>) {
    let Some(open) = s
        .projects
        .history
        .opened
        .iter_mut()
        .chain(s.sessions.history.opened.iter_mut())
        .find(|open| open.request == Some(id))
    else {
        return;
    };
    open.request = None;
    match result.and_then(decode::<Page>) {
        Ok(page) => {
            let mut seen: HashSet<_> = open.items.iter().map(|item| item.id.clone()).collect();
            let mut older = page.items;
            older.retain(|item| seen.insert(item.id.clone()));
            older.append(&mut open.items);
            older.sort_by_cached_key(|item| DateTime::parse_from_rfc3339(&item.at).ok());
            open.items = older;
            open.cursor = page
                .cursor
                .filter(|cursor| Some(cursor) != open.cursor.as_ref());
            open.error = None;
        }
        Err(error) => {
            open.error = Some(format!(
                "Could not load history: {}",
                g::system_copy(&error)
            ))
        }
    }
}

/// Open the exact attributed session, deferring until the project/detail arrives.
pub(super) fn open_at(s: &mut State, path: &str, id: &str, tx: &mut Tx) {
    s.show_projects = true;
    open_path(s, path);
    if s.projects.selected.as_deref() != Some(path)
        && s.projects.pending_path.as_deref() != Some(path)
    {
        return;
    }
    s.projects.reader = true;
    s.projects.tab = Tab::Sessions;
    s.projects.history.target = Some((path.to_owned(), id.to_owned()));
    resolve_target(s, tx);
}

pub(super) fn resolve_target(s: &mut State, tx: &mut Tx) {
    let Some((path, id)) = s.projects.history.target.clone() else {
        return;
    };
    if s.projects.pending_path.as_deref() == Some(&path) {
        if s.projects.list_request.is_none()
            && let Some(error) = &s.projects.list_error
        {
            s.projects.history.target = None;
            s.notice = format!(
                "Could not find the source session: {}",
                g::system_copy(error)
            );
        }
        return;
    }
    if !s.show_projects
        || !s.projects.reader
        || s.projects.tab != Tab::Sessions
        || s.projects.selected.as_deref() != Some(&path)
    {
        s.projects.history.cancel_target();
        return;
    }
    if let Some(detail) = &s.projects.detail
        && detail.sessions.iter().any(|session| session.id == id)
    {
        s.projects.history.target = None;
        keyboard::focus(s, keyboard::session_key(&id), tx);
        expand(s, &id);
        crate::ui::sidekick::reconcile(s, tx);
    } else if s.projects.detail_request.is_none() {
        s.projects.history.target = None;
        s.notice = if let Some(error) = &s.projects.detail_error {
            format!(
                "Could not find the source session: {}",
                g::system_copy(error)
            )
        } else {
            "The source session is not listed in this project.".into()
        };
    }
}

pub(super) fn view(p: &Projects, id: &str) -> Option<El> {
    panel(&p.history, id, false)
}

pub(crate) fn panel(history: &History, id: &str, standalone: bool) -> Option<El> {
    let open = history
        .opened
        .as_ref()
        .filter(|open| open.session_id == id)?;
    let mut panel = col()
        .key(format!("project-history-{id}"))
        .min_w(0.)
        .gap(8.)
        .px(12.)
        .py(8.)
        .ml(if standalone { 0. } else { 36. })
        .mr(if standalone { 0. } else { 8. })
        .mb(4.)
        .radius(4.)
        .fill(paint(g::BASE))
        .border(1., paint(g::HAIR));
    let retry = open.error.is_some();
    if let Some(error) = &open.error {
        panel = panel.child(small(error).color(paint(g::DANGER)));
    }
    let loading = open.request.is_some();
    if retry || open.cursor.is_some() {
        let session_id = id.to_owned();
        panel = panel.child(
            button(
                format!("project-history-more-{id}"),
                if loading {
                    "Loading history…"
                } else if retry {
                    "Retry history"
                } else {
                    "Load older"
                },
                false,
            )
            .on_press(move |s: &mut State| request(s, &session_id, standalone)),
        );
    } else if loading {
        panel = panel.child(small("Loading history…"));
    } else if open.items.is_empty() {
        panel = panel.child(small("No messages in this session’s history."));
    }
    for item in &open.items {
        let role = match item.role {
            Role::User => "You",
            Role::Assistant => "Assistant",
            Role::Inbox => "Inbox",
        };
        let time = DateTime::parse_from_rfc3339(&item.at)
            .map(|at| at.with_timezone(&Local).format("%b %-d, %H:%M").to_string())
            .unwrap_or_else(|_| item.at.clone());
        panel = panel.child(
            col()
                .key(format!("project-history-item-{id}-{}", item.id))
                .min_w(0.)
                .gap(3.)
                .pb(8.)
                .child(
                    row()
                        .gap(8.)
                        .center_y()
                        .child(g::caption(role.to_uppercase(), g::SECONDARY))
                        .child(el().grow(1.).h(1.).fill(paint(g::HAIR)).a11y_hidden())
                        .child(g::mono(time, 11., g::META).truncate()),
                )
                .child(
                    text(&item.text)
                        .font(TextStyle::new(13., 400.).lh(20.))
                        .color(paint(BODY))
                        .selectable(true)
                        .wrap_anywhere(),
                ),
        );
    }
    Some(panel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        backend::{Backend, Response},
        ui,
    };
    use rune::{Env, Key, Runtime};
    use std::sync::mpsc::{Receiver, Sender};

    const PATH: &str = "projects/native-demo";
    const LOCAL: &str = r#"["local","session","ses_History"]"#;
    const REMOTE: &str = r#"["ssh:example-host","session","ses_History"]"#;

    fn start(s: State) -> Runtime<State> {
        let mut rt = Runtime::new(s, ui::view, (1080., 760.), Env::default());
        rt.frame(0.);
        rt
    }

    fn next(requests: &Receiver<(u64, Value)>, method: &str, params: Value) -> u64 {
        let (id, req) = requests.try_recv().unwrap();
        assert_eq!(req["method"], method);
        assert_eq!(req["params"], params);
        id
    }

    fn respond(
        rt: &mut Runtime<State>,
        responses: &Sender<Response>,
        id: u64,
        result: Result<Value, &str>,
    ) {
        responses
            .send(Response {
                id,
                partial: false,
                error: result.as_ref().err().map(|error| error.to_string()),
                result: result.ok(),
                error_detail: None,
            })
            .unwrap();
        rt.update(|s, tx| {
            ui::poll(s, false, tx);
        });
        rt.frame(0.);
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt
            .find(key)
            .unwrap_or_else(|| panic!("Missing control {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.);
    }

    fn item(id: &str, role: &str, minute: u8) -> Value {
        json!({"id": id, "role": role, "text": id, "at": format!("2026-12-11T12:{minute:02}:00Z")})
    }

    fn page(items: Vec<Value>, cursor: Option<&str>) -> Value {
        json!({"items":items, "cursor":cursor})
    }

    #[test]
    fn history_mouse_keyboard_paging_and_stale_responses() {
        let mut s = State::default();
        fixture_sidekick_sessions(&mut s, LOCAL);
        s.projects.detail.as_mut().unwrap().sessions[2].id = REMOTE.into();
        let (backend, requests, responses) = Backend::test_channels();
        s.test_history_backend(backend);
        let mut rt = start(s);
        let local_panel = format!("project-history-{LOCAL}");
        let remote_panel = format!("project-history-{REMOTE}");
        let more = format!("project-history-more-{REMOTE}");

        click(&mut rt, &disclosure_key(LOCAL));
        assert!(rt.find(&local_panel).is_some());
        let stale = next(&requests, "session.history", json!({"sessionID": LOCAL}));
        assert_eq!(rt.state.projects.selected_session.as_deref(), Some(LOCAL));

        super::super::tests::letter(&mut rt, "j");
        super::super::tests::letter(&mut rt, "l");
        let read = next(&requests, "session.history", json!({"sessionID": REMOTE}));
        assert!(rt.find(&local_panel).is_none());
        assert!(rt.find(&remote_panel).is_some());
        respond(
            &mut rt,
            &responses,
            stale,
            Ok(page(vec![item("wrong-host", "user", 1)], None)),
        );
        assert_eq!(
            rt.state.projects.history.opened.as_ref().unwrap().request,
            Some(read)
        );
        respond(
            &mut rt,
            &responses,
            read,
            Ok(page(vec![item("assistant", "assistant", 3)], Some("top"))),
        );

        rt.update(|_, tx| tx.focus_when_shown(more.clone(), true));
        rt.frame(0.);
        super::super::tests::press(&mut rt, Key::Enter);
        let older = next(
            &requests,
            "session.history",
            json!({"sessionID": REMOTE, "cursor":"top"}),
        );
        respond(&mut rt, &responses, older, Err("Bridge disconnected"));
        assert!(rt.find(&more).is_some());
        assert_eq!(
            rt.state
                .projects
                .history
                .opened
                .as_ref()
                .unwrap()
                .items
                .len(),
            1
        );
        click(&mut rt, &more);
        let retry = next(
            &requests,
            "session.history",
            json!({"sessionID": REMOTE, "cursor":"top"}),
        );
        respond(
            &mut rt,
            &responses,
            retry,
            Ok(page(
                vec![
                    item("inbox", "inbox", 2),
                    item("you", "user", 1),
                    item("assistant", "assistant", 3),
                ],
                None,
            )),
        );
        let opened = rt.state.projects.history.opened.as_ref().unwrap();
        assert_eq!(
            opened
                .items
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["you", "inbox", "assistant"]
        );
        assert!(rt.find(&more).is_none());

        click(&mut rt, &disclosure_key(REMOTE));
        assert!(rt.find(&remote_panel).is_none());
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn offline_history_does_not_change_return_or_followup() {
        let mut s = State::default();
        fixture_sidekick_sessions(&mut s, LOCAL);
        let mut rt = start(s);
        rt.update(|s, tx| keyboard::focus(s, keyboard::session_key(LOCAL), tx));
        rt.frame(0.);
        super::super::tests::press(&mut rt, Key::Tab);
        assert_eq!(
            rt.presented_focus_key(),
            Some(disclosure_key(LOCAL).as_str())
        );
        super::super::tests::press(&mut rt, Key::Enter);
        assert!(rt.state.notice.is_empty());
        assert!(
            rt.state
                .projects
                .history
                .opened
                .as_ref()
                .unwrap()
                .error
                .as_deref()
                .unwrap()
                .contains("Offline")
        );
        assert!(rt.find(&format!("project-history-more-{LOCAL}")).is_some());
        rt.update(|s, tx| keyboard::focus(s, keyboard::session_key(LOCAL), tx));
        rt.frame(0.);
        super::super::tests::press(&mut rt, Key::Enter);
        assert_eq!(
            rt.state.notice,
            "Offline. Connect the bridge to open this session."
        );
        super::super::tests::letter(&mut rt, "i");
        assert_eq!(
            rt.presented_focus_key(),
            Some(format!("project-followup-{LOCAL}").as_str())
        );
    }

    #[test]
    fn breadcrumb_waits_for_exact_session_in_catalog_and_detail() {
        let mut s = State::default();
        let (backend, requests, responses) = Backend::test_channels();
        s.test_history_backend(backend);
        let mut rt = start(s);
        rt.update(|s, tx| open_session_history(s, PATH, REMOTE, tx));
        let list = next(&requests, "projects.list", json!({}));
        next(&requests, "projects.preview", json!({}));

        respond(
            &mut rt,
            &responses,
            list,
            Ok(json!([
                {"path":PATH,"name":"Native demo","status":"open","open":0,"active":0,"closed":0}
            ])),
        );
        let detail = next(&requests, "projects.detail", json!({"path":PATH}));
        assert!(rt.state.projects.history.has_target());
        assert!(requests.try_recv().is_err());
        respond(
            &mut rt,
            &responses,
            detail,
            Ok(json!({
                "tasks": [],
                "sessions": [
                    {"id":LOCAL,"title":"Same raw ID, local","status":"idle"},
                    {"id":REMOTE,"title":"Exact source, remote","status":"idle"}
                ]
            })),
        );
        let read = next(&requests, "session.history", json!({"sessionID":REMOTE}));
        assert_eq!(
            rt.presented_focus_key(),
            Some(keyboard::session_key(REMOTE).as_str())
        );

        super::super::tests::letter(&mut rt, "t");
        respond(
            &mut rt,
            &responses,
            read,
            Ok(page(vec![item("late", "assistant", 1)], None)),
        );
        assert!(rt.state.projects.history.opened.is_none());
        assert!(requests.try_recv().is_err());
    }
}
