use super::*;
use crate::graphite::TITLE;
use rune::Tx;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) const BUTTON: &str = "project-create-session";

#[derive(Default)]
pub(super) struct Creation {
    pending: Option<u64>,
    unconfirmed: bool,
    // The bridge confirmed the links. Keep them available until the detail read catches up.
    unlisted: Vec<Session>,
}

impl Creation {
    fn blocked(&self) -> bool {
        self.pending.is_some() || self.unconfirmed
    }
    fn status(&self) -> &str {
        if self.pending.is_some() {
            "Creating session…"
        } else {
            ""
        }
    }

    pub(super) fn reconcile(&mut self, detail: &mut Detail) {
        self.unlisted
            .retain(|known| !detail.sessions.iter().any(|session| session.id == known.id));
        detail.sessions.extend(self.unlisted.iter().cloned());
    }
}

fn request_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "rune:project-session:{}:{}:{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

pub(super) fn available(p: &Projects) -> bool {
    empty_tasks(p)
        && p.selected
            .as_ref()
            .and_then(|path| p.session_creation.get(path))
            .is_none_or(|creation| !creation.blocked())
}

pub(super) fn qualified_id(value: &Value) -> Option<&str> {
    let id = value["sessionID"].as_str()?;
    let [host, kind, sid] = serde_json::from_str::<[String; 3]>(id).ok()?;
    let raw = sid.strip_prefix("ses_")?;
    (host == "local"
        && kind == "session"
        && !raw.is_empty()
        && raw.bytes().all(|byte| byte.is_ascii_alphanumeric()))
    .then_some(id)
}

fn start(s: &mut State, path: &str, tx: &mut Tx) {
    if s.projects.selected.as_deref() != Some(path) || !available(&s.projects) {
        return;
    }
    tx.instant();
    if s.demo {
        s.notice = "Preview · no session created.".into();
        return;
    }
    let pending = s.request(
        "projects.session.create",
        json!({"path": path, "requestID": request_id()}),
    );
    let creation = s
        .projects
        .session_creation
        .entry(path.to_owned())
        .or_default();
    creation.pending = pending;
    if pending.is_none() {
        s.notice = "Offline. Connect the bridge to create a session.".into();
    }
}

pub fn receive_session_create(
    s: &mut State,
    id: u64,
    result: Result<Value, String>,
    unknown: bool,
    tx: &mut Tx,
) {
    let Some((path, creation)) = s
        .projects
        .session_creation
        .iter_mut()
        .find(|(_, creation)| creation.pending == Some(id))
    else {
        return;
    };
    creation.pending = None;
    let path = path.clone();
    match &result {
        Ok(value) if let Some(session_id) = qualified_id(value) => {
            select_created(s, &path, session_id, tx);
            s.notice.clear();
            open(s);
        }
        Err(error) if !unknown => {
            let message = format!("Could not create session. {}", g::system_copy(&error));
            if s.show_projects && s.projects.selected.as_ref() == Some(&path) {
                s.notice = message;
            }
        }
        _ => {
            let mut message =
                "Session creation unconfirmed. Refresh Projects and check Sessions.".to_owned();
            if let Err(error) = &result {
                message.push(' ');
                message.push_str(&g::system_copy(error));
            }
            creation.unconfirmed = true;
            if s.show_projects && s.projects.selected.as_ref() == Some(&path) {
                s.notice = message;
            }
            open(s);
        }
    }
}

pub(super) fn select_created(s: &mut State, path: &str, id: &str, tx: &mut Tx) {
    let p = &mut s.projects;
    let active = p.selected.as_deref() == Some(path);
    if !active
        || !p
            .detail
            .as_ref()
            .is_some_and(|d| d.sessions.iter().any(|v| v.id == id))
    {
        let session = Session {
            id: id.into(),
            title: "New session".into(),
            status: "unknown".into(),
            goal: None,
        };
        p.session_creation
            .entry(path.to_owned())
            .or_default()
            .unlisted
            .push(session.clone());
        if active {
            p.detail
                .get_or_insert_with(|| Detail {
                    provisional: true,
                    ..Default::default()
                })
                .sessions
                .push(session);
        }
    }
    if active {
        // A detail read that started before creation cannot replace the confirmed recipient.
        p.detail_request = None;
        p.tab = Tab::Sessions;
        p.selected_session = Some(id.into());
        let key = keyboard::session_key(id);
        p.cursor = Some(key.clone());
        if s.show_projects && p.reader {
            tx.focus_when_shown(key.clone(), true);
            tx.scroll_into_view(key);
        }
    }
}

pub(super) fn partial_project(s: &mut State, path: &str, warning: &str, not_started: bool) {
    let warning = g::system_copy(warning);
    let message = if not_started {
        format!("Project created. Session creation did not start. {warning}")
    } else {
        format!("Project created. Linked session could not be confirmed. {warning}")
    };
    s.projects
        .session_creation
        .entry(path.to_owned())
        .or_default()
        .unconfirmed = !not_started;
    s.notice = message;
}

pub(super) fn empty_state(p: &Projects, path: &str) -> El {
    let status = p.session_creation.get(path).map_or("", Creation::status);
    let path = path.to_owned();
    let enabled = available(p);
    let mut create = button(BUTTON, "Create session", enabled)
        .mt(4.)
        .min_h(32.)
        .center_y()
        .aria_disabled(!enabled)
        .opacity(if enabled { 1. } else { 0.65 })
        .on_focus_change(|s: &mut State, focused, _| {
            if focused {
                s.projects.reader = true;
                s.projects.cursor = Some(BUTTON.into());
            }
        });
    if enabled {
        create = create.on_press(move |s: &mut State, tx: &mut rune::Tx| start(s, &path, tx));
    }
    col()
        .key("project-tasks-empty")
        .w_full()
        .padding(16.)
        .gap(8.)
        .radius(4.)
        .fill(paint(g::BASE))
        .border(1., paint(g::HAIR))
        .child(
            text("No tasks yet")
                .key("project-tasks-empty-heading")
                .role("heading")
                .font(TextStyle::new(19., 600.).lh(24.))
                .color(paint(TITLE))
                .wrap(),
        )
        .child(
            text("Start a session for this project. Tasks will appear here as they’re added.")
                .font(TextStyle::new(14., 400.).lh(22.))
                .color(paint(SECONDARY))
                .wrap()
                .w_full(),
        )
        .child(create)
        .child(
            text(status)
                .key("project-create-session-status")
                .role("status")
                .font(TextStyle::new(12.5, 400.).lh(17.))
                .color(paint(SECONDARY))
                .wrap()
                .w_full()
                .h(51.)
                .max_lines(3)
                .help_when_truncated(status),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Backend, Response};
    use crate::ui;
    use rune::{Env, Key, KeyEvent, Runtime};

    fn key(rt: &mut Runtime<State>, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Default::default(),
        });
        rt.frame(0.);
    }

    fn click(rt: &mut Runtime<State>) {
        let (x, y) = rt.find(BUTTON).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.);
    }

    #[test]
    fn empty_action_handles_keyboard_mouse_and_selects_the_confirmed_recipient() {
        let mut s = State::default();
        ui::fixture_projects_empty_tasks(&mut s);
        let (backend, requests, responses) = Backend::test_channels();
        s.test_history_backend(backend);
        s.demo = false;
        let mut rt = Runtime::new(s, ui::view, (1080., 760.), Env::default());
        rt.frame(0.);
        key(&mut rt, Key::Text("t".into()));
        assert_eq!(rt.presented_focus_key(), Some(BUTTON));
        key(&mut rt, Key::Enter);

        let (id, request) = requests.try_recv().unwrap();
        assert_eq!(request["method"], "projects.session.create");
        assert_eq!(request["params"]["path"], "projects/native-demo");
        let request_id = request["params"]["requestID"].as_str().unwrap();
        assert!(!request_id.is_empty());
        click(&mut rt);
        key(&mut rt, Key::Enter);
        assert!(requests.try_recv().is_err());

        let session_id = "[\"local\",\"session\",\"ses_created\"]";
        responses
            .send(Response {
                id,
                partial: false,
                result: Some(json!({"sessionID":session_id})),
                error: None,
                error_detail: None,
            })
            .unwrap();
        rt.update(|s, tx| {
            ui::poll(s, false, tx);
        });
        rt.frame(0.);
        let session_key = keyboard::session_key(session_id);
        assert_eq!(
            rt.presented_focus_key(),
            Some(session_key.as_str()),
            "reader={:?}, cursor={:?}, row={:?}, notice={:?}",
            rt.state.projects.reader,
            rt.state.projects.cursor,
            rt.find(&session_key),
            rt.state.notice
        );
        assert!(rt.find(&format!("project-followup-{session_id}")).is_some());
        assert_eq!(requests.try_recv().unwrap().1["method"], "projects.list");

        rt.update(|s, _| {
            // A detail refresh may return before the new membership is visible.
            s.projects.detail_request = Some(99);
            received(
                s,
                99,
                "projects.detail",
                Ok(json!({
                    "tasks": [],
                    "sessions": [{"id":"other","title":"Other session","status":"idle"}]
                })),
            );
        });
        rt.frame(0.);
        assert_eq!(
            rt.state.projects.selected_session.as_deref(),
            Some(session_id)
        );
        assert!(rt.find(&format!("project-followup-{session_id}")).is_some());

        key(&mut rt, Key::Text("t".into()));
        click(&mut rt);
        let (id, second) = requests.try_recv().unwrap();
        assert_ne!(second["params"]["requestID"], request_id);
        receive_session_create(
            &mut rt.state,
            id,
            Err("Disconnected".into()),
            true,
            &mut Tx::default(),
        );
        assert_eq!(requests.try_recv().unwrap().1["method"], "projects.list");
        rt.frame(0.);
        click(&mut rt);
        assert!(requests.try_recv().is_err());
        assert!(rt.state.notice.starts_with("Session creation unconfirmed."));
    }

    #[test]
    fn empty_state_requires_loaded_tasks_and_does_not_move_during_feedback() {
        for width in [390., 1080.] {
            let mut s = State::default();
            ui::fixture_projects_empty_tasks(&mut s);
            let mut rt = Runtime::new(s, ui::view, (width, 600.), Env::default());
            rt.frame(0.);
            let controls = |rt: &Runtime<State>| {
                [
                    "project-tasks-empty-heading",
                    BUTTON,
                    "project-create-session-status",
                ]
                .map(|key| rt.presented(key).unwrap().0)
            };
            let initial = controls(&rt);
            let tree = rt.accessibility_tree();
            assert!(tree
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Create session")));
            rt.update(|s, _| {
                s.projects
                    .session_creation
                    .entry("projects/native-demo".into())
                    .or_default()
                    .pending = Some(42);
            });
            rt.frame(0.);
            assert_eq!(controls(&rt), initial);
            rt.update(|s, tx| {
                receive_session_create(s, 42, Err("Long bridge error. ".repeat(100)), false, tx)
            });
            rt.frame(0.);
            assert_eq!(controls(&rt), initial);
            rt.update(|s, _| {
                s.projects.detail = None;
                s.projects.detail_request = Some(43);
            });
            rt.frame(0.);
            assert!(rt.find(BUTTON).is_none());
            rt.update(|s, _| {
                received(
                    s,
                    43,
                    "projects.detail",
                    Err("Could not read tasks.".into()),
                )
            });
            rt.frame(0.);
            assert!(rt.find(BUTTON).is_none());
            assert!(rt.find("projects-detail-retry").is_some());
            rt.update(|s, _| fixture(s));
            rt.update(|s, _| s.projects.reader = true);
            rt.frame(0.);
            assert!(rt.find(BUTTON).is_none());
            assert!(rt.find("project-task-demo-2").is_some());
        }
    }
}
