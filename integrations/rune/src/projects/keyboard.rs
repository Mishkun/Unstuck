use super::*;
use rune::Tx;

pub(super) const CLOSED: &str = "project-tasks-closed";

pub(super) fn task_key(id: &str) -> String {
    format!("project-task-{id}")
}

pub(super) fn session_key(id: &str) -> String {
    format!("project-session-{id}")
}

pub(super) fn request_key(id: &str) -> String {
    format!("project-request-{id}")
}

pub(super) fn open_request(s: &mut State, id: &str, tx: &mut Tx) {
    if let Some(path) = s.projects.selected.as_deref()
        && s.project_attention(path)
            .any(|row| row["id"].as_str() == Some(id))
    {
        s.projects.reader = true;
        s.projects.cursor = Some(request_key(id));
        s.open_project_request(id.to_owned(), tx);
        tx.focus_when_shown("reader-pane", tx.by_keys());
    }
}

pub(super) fn closed_expanded(p: &Projects) -> bool {
    p.selected
        .as_ref()
        .is_some_and(|path| p.expanded_closed.contains(path))
}

pub(super) fn task_sessions<'a>(task: &Task, detail: &'a Detail) -> Vec<&'a Session> {
    if task_rank(task) == 2 {
        return vec![];
    }
    let mut owners: Vec<_> = task
        .owners
        .iter()
        .filter_map(|id| detail.sessions.iter().find(|session| &session.id == id))
        .collect();
    owners.sort_by_key(|session| match session.status.as_str() {
        "waiting" => 0,
        "working" => 1,
        "idle" => 2,
        _ => 3,
    });
    owners
}

pub(super) fn sessions(detail: &Detail) -> impl Iterator<Item = &Session> {
    let captain = detail.captain_id();
    let main = detail.main_session_id.as_deref();
    [captain, main.filter(|&id| Some(id) != captain)]
        .into_iter()
        .flatten()
        .filter_map(move |id| detail.sessions.iter().find(|session| session.id == id))
        .chain(
            detail
                .sessions
                .iter()
                .filter(move |s| Some(s.id.as_str()) != captain && Some(s.id.as_str()) != main),
        )
}

pub(super) fn ordered_sessions<'a>(s: &State, detail: &'a Detail) -> Vec<&'a Session> {
    let mut rows: Vec<_> = sessions(detail).collect();
    rows.sort_by_key(|session| s.session_settled(&session.id));
    rows
}

pub(super) fn default_session(detail: &Detail) -> Option<&Session> {
    if detail.local_only
        && let Some(local) = sessions(detail).find(|session| local_session(session))
    {
        return Some(local);
    }
    sessions(detail).next()
}

pub(super) fn recipient(p: &Projects) -> Option<&Session> {
    let detail = p.detail.as_ref()?;
    p.selected_session
        .as_ref()
        .and_then(|id| detail.sessions.iter().find(|s| &s.id == id))
        .or_else(|| default_session(detail))
}

fn items(s: &State) -> Vec<String> {
    let p = &s.projects;
    if !p.reader {
        return work::catalog_keys(s);
    }
    match p.tab {
        Tab::Tasks => {
            let mut keys = Vec::new();
            if p.detail
                .as_ref()
                .is_some_and(|detail| detail.work_context.is_some())
            {
                keys.extend([work::GOAL.into(), work::FEAR.into()]);
            }
            if let Some(path) = p.selected.as_deref() {
                keys.extend(
                    s.project_attention(path)
                        .filter_map(|row| row["id"].as_str())
                        .map(request_key),
                );
            }
            let Some(detail) = &p.detail else {
                return keys;
            };
            if session_creation::available(p) {
                keys.push(session_creation::BUTTON.into());
                return keys;
            }
            keys.extend(
                (0..2)
                    .flat_map(|rank| {
                        detail
                            .tasks
                            .iter()
                            .filter(move |task| task_rank(task) == rank)
                    })
                    .map(|task| task_key(&task.id)),
            );
            let closed = || detail.tasks.iter().filter(|task| task_rank(task) == 2);
            if closed().next().is_some() {
                keys.push(CLOSED.into());
                if closed_expanded(p) {
                    keys.extend(closed().map(|task| task_key(&task.id)));
                }
            }
            keys
        }
        Tab::Sessions => p
            .detail
            .iter()
            .flat_map(|detail| ordered_sessions(s, detail))
            .map(|s| session_key(&s.id))
            .collect(),
    }
}

pub(super) fn select_session(s: &mut State, id: &str) {
    if s.projects.tab != Tab::Sessions
        || recipient(&s.projects).is_some_and(|session| session.id != id)
    {
        session_actions::clear_editor_focus(&mut s.projects);
    }
    s.projects.reader = true;
    s.projects.history.cancel_target();
    s.projects.tab = Tab::Sessions;
    s.projects.captain_followup = None;
    s.projects.cursor = Some(session_key(id));
    s.projects.selected_session = Some(id.to_owned());
}

pub(super) fn browse_project(s: &mut State, path: &str) {
    if s.projects.selected.as_deref() != Some(path) {
        open_path(s, path);
    }
    s.projects.reader = false;
    s.projects.cursor = Some(format!("project-{path}"));
}

pub(super) fn focus(s: &mut State, key: String, tx: &mut Tx) {
    tx.instant();
    if !s.projects.reader
        && key != work::SETTLED
        && let Some(path) = key.strip_prefix("project-")
    {
        browse_project(s, path);
    } else if let Some(id) = key
        .strip_prefix("project-session-")
        .filter(|_| s.projects.reader && s.projects.tab == Tab::Sessions)
    {
        select_session(s, id);
    } else {
        s.projects.cursor = Some(key.clone());
    }
    tx.focus_when_shown(key.clone(), true);
    tx.scroll_into_view(key);
}

pub(super) fn focus_reader(s: &mut State, tx: &mut Tx) {
    let keys = items(s);
    let key = s
        .projects
        .cursor
        .as_ref()
        .filter(|k| keys.contains(k))
        .cloned()
        .or_else(|| {
            if s.projects.reader && s.projects.tab == Tab::Sessions {
                recipient(&s.projects).map(|session| session_key(&session.id))
            } else {
                None
            }
        })
        .or_else(|| keys.first().cloned())
        .unwrap_or_else(|| {
            if s.projects.detail_error.is_some() {
                "projects-detail-retry".into()
            } else if s.projects.tab == Tab::Tasks {
                "projects-tasks-tab".into()
            } else {
                "projects-sessions-tab".into()
            }
        });
    focus(s, key, tx);
}

pub(super) fn toggle_closed(s: &mut State, tx: &mut Tx) {
    if let Some(path) = s.projects.selected.clone()
        && !s.projects.expanded_closed.remove(&path)
    {
        s.projects.expanded_closed.insert(path);
    }
    s.projects.reader = true;
    focus(s, CLOSED.into(), tx);
}

fn selected_task<'a>(p: &'a Projects, key: &str) -> Option<(&'a Detail, &'a Task)> {
    let id = key.strip_prefix("project-task-")?;
    let detail = p.detail.as_ref()?;
    Some((detail, detail.tasks.iter().find(|task| task.id == id)?))
}

fn session_for_task<'a>(p: &'a Projects, key: &str) -> Option<&'a Session> {
    let (detail, task) = selected_task(p, key)?;
    task_sessions(task, detail).first().copied()
}

pub(super) fn local_session(session: &Session) -> bool {
    let Ok([source, kind, id]) = serde_json::from_str::<[String; 3]>(&session.id) else {
        return false;
    };
    source == "local"
        && kind == "session"
        && id.strip_prefix("ses_").is_some_and(|suffix| {
            !suffix.is_empty() && suffix.bytes().all(|c| c.is_ascii_alphanumeric())
        })
}

const NOT_ON_THIS_MAC: &str = "This session is not on this Mac.";

fn local_target(session: &Session) -> Result<&Session, &'static str> {
    if local_session(session) {
        return Ok(session);
    }
    if session.remote_host().is_some() {
        Err(NOT_ON_THIS_MAC)
    } else {
        Err("This session could not be verified on this Mac.")
    }
}

fn local_claimant(p: &Projects) -> Option<&Session> {
    let (detail, task) = selected_task(p, p.cursor.as_deref()?)?;
    task_sessions(task, detail)
        .into_iter()
        .find(|s| local_session(s))
}

pub(super) fn sidekick_target(s: &State) -> Result<(&Session, &'static str), &str> {
    let p = &s.projects;
    if !s.show_projects || !p.reader {
        return Err("Select a project to open a session.");
    }
    if showing_preview(s) || p.detail.is_none() && p.detail_request.is_some() {
        return Err("Checking live session details…");
    }
    if p.tab == Tab::Sessions {
        let selected = recipient(p).ok_or("This project has no linked sessions.")?;
        return local_target(selected).map(|session| (session, "Open sidekick"));
    }
    if let Some(claimant) = local_claimant(p) {
        return Ok((claimant, "Open claimant in sidekick"));
    }
    let captain =
        session_actions::captain_recipient(p).ok_or_else(|| session_actions::captain_notice(p))?;
    match local_target(captain) {
        Ok(session) => Ok((session, "Open Stream in sidekick")),
        Err(NOT_ON_THIS_MAC) => Err("The Stream session is not on this Mac."),
        Err(_) => Err("The Stream session could not be verified on this Mac."),
    }
}

pub(super) fn jump(s: &mut State, key: &str, tx: &mut Tx) {
    if let Some(id) = session_for_task(&s.projects, key).map(|session| session.id.clone()) {
        select_session(s, &id);
        focus(s, session_key(&id), tx);
    } else {
        s.notice = "This task has no session.".into();
    }
}

pub(super) fn open_target(s: &State) -> Option<&Session> {
    let p = &s.projects;
    if !p.reader || showing_preview(s) {
        return None;
    }
    let session = match p.tab {
        Tab::Tasks => local_claimant(p),
        Tab::Sessions => recipient(p).filter(|session| local_session(session)),
    };
    session.or_else(|| {
        // Older design scenes use synthetic IDs and cannot launch an app.
        if !s.demo {
            return None;
        }
        let session = match p.tab {
            Tab::Tasks => session_for_task(p, p.cursor.as_deref()?),
            Tab::Sessions => recipient(p),
        }?;
        session.id.starts_with("demo:").then_some(session)
    })
}

fn current(cursor: Option<&String>, keys: &[String], tx: &Tx) -> Option<String> {
    tx.focused()
        .and_then(|key| keys.iter().find(|v| *v == key))
        .or_else(|| cursor.filter(|key| keys.contains(key)))
        .cloned()
}

/// Keep catalog selection in sync with focus without entering the reader.
pub fn keyboard(s: &mut State, input: &str, tx: &mut Tx) -> bool {
    if input == "toggle-session-settlement" {
        if !s.projects.reader || s.projects.tab != Tab::Sessions {
            return false;
        }
        let Some(id) = recipient(&s.projects).map(|row| row.id.clone()) else {
            return false;
        };
        if !tx.key_repeat() && s.session_action(&id).is_some() {
            s.toggle_session_settled(&id);
            focus(s, session_key(&id), tx);
        }
        return true;
    }
    if matches!(input, "z" | "b" | "d" | "x") {
        if let Some(path) = addressed_project(s, tx) {
            work::shortcut(s, input, path, tx);
        }
        return true;
    }
    if input == "open-external" {
        let Some(session) = open_target(s) else {
            return false;
        };
        if !tx.key_repeat() {
            open_session(s, session.id.clone());
        }
        return true;
    }
    if input == "send" {
        return send_followup(s);
    }
    if input == "i" {
        if s.projects.reader && s.projects.tab == Tab::Sessions {
            if session_actions::composer_available(s)
                && let Some(id) = recipient(&s.projects).map(|session| session.id.clone())
            {
                session_actions::compose(s, id, tx);
            }
        } else if let Some(path) = addressed_project(s, tx) {
            if !s.projects.reader {
                open_path(s, &path);
            }
            if s.projects.reader && s.projects.selected.as_deref() == Some(&path) {
                s.projects.captain_followup = Some(path);
                focus_requested_followup(s, tx);
            }
        }
        return true;
    }
    if input == "retry-load" {
        if s.projects.detail_request.is_some() || s.projects.detail_error.is_none() {
            return false;
        }
        if let Some(path) = s.projects.selected.clone() {
            if !s.demo {
                select(s, path);
            }
            focus_reader(s, tx);
        }
        return true;
    }
    if input == "h" {
        if s.return_from_session_history(tx) {
            return true;
        }
        if !s.projects.reader {
            return false;
        }
        s.projects.reader = false;
        s.projects.history.clear();
        s.projects.captain_followup = None;
        let keys = items(s);
        let key = s
            .projects
            .selected
            .as_ref()
            .map(|p| format!("project-{p}"))
            .filter(|k| keys.contains(k))
            .or_else(|| keys.first().cloned());
        if let Some(key) = key {
            focus(s, key, tx);
        }
        return true;
    }
    if matches!(input, "t" | "m") {
        if !s.projects.reader {
            return false;
        }
        let next = if input == "t" {
            Tab::Tasks
        } else {
            s.projects.captain_followup = None;
            if s.projects.tab != Tab::Sessions && crate::ui::sidekick::project_open(s) {
                s.projects.cursor = s.projects.selected_session.as_deref().map(session_key);
            }
            Tab::Sessions
        };
        if s.projects.tab != next {
            session_actions::clear_editor_focus(&mut s.projects);
            s.projects.history.clear();
            s.projects.tab = next;
        }
        focus_reader(s, tx);
        return true;
    }
    if !matches!(input, "j" | "k" | "g" | "G" | "l" | "o") {
        return false;
    }
    let keys = items(s);
    let at = current(s.projects.cursor.as_ref(), &keys, tx);
    if matches!(input, "j" | "k" | "g" | "G") {
        if keys.is_empty() {
            s.notice = if s.projects.detail_request.is_some() {
                "Project details are loading…"
            } else {
                "No items in this list."
            }
            .into();
            return true;
        }
        let at = at.and_then(|key| keys.iter().position(|v| *v == key));
        let index = match input {
            "g" => 0,
            "G" => keys.len() - 1,
            "j" => at.map_or(0, |i| (i + 1).min(keys.len() - 1)),
            _ => at.map_or(keys.len() - 1, |i| i.saturating_sub(1)),
        };
        focus(s, keys[index].clone(), tx);
        return true;
    }
    if !s.projects.reader {
        if input == "l" {
            enter_catalog(s, tx);
            return true;
        }
        return false;
    }
    if input == "o" {
        if !tx.key_repeat() {
            crate::ui::sidekick::open(s, tx);
        }
        return true;
    }
    if s.projects.tab == Tab::Sessions {
        if let Some(id) = recipient(&s.projects).map(|session| session.id.clone())
            && !tx.key_repeat()
        {
            session_history::toggle(s, &id);
            focus(s, session_key(&id), tx);
        }
        return true;
    }
    if let Some(key) = at.or_else(|| keys.first().cloned()) {
        match key.as_str() {
            work::GOAL => work::open_context(s, work::Field::Goal, tx),
            work::FEAR => work::open_context(s, work::Field::Fear, tx),
            CLOSED => toggle_closed(s, tx),
            session_creation::BUTTON => focus(s, key, tx),
            _ => {
                if let Some(id) = key.strip_prefix("project-request-") {
                    open_request(s, id, tx);
                } else {
                    jump(s, &key, tx);
                }
            }
        }
    }
    true
}

fn addressed_project(s: &State, tx: &Tx) -> Option<String> {
    let p = &s.projects;
    let on_disclosure = tx.focused().or(p.cursor.as_deref()) == Some(work::SETTLED);
    if p.reader || !on_disclosure {
        p.selected.clone()
    } else {
        None
    }
}

pub(super) fn focus_requested_followup(s: &mut State, tx: &mut Tx) {
    if !s.show_projects || !s.projects.reader || s.projects.tab != Tab::Tasks {
        s.projects.captain_followup = None;
    }
    if s.projects.captain_followup.is_none() || s.projects.captain_followup != s.projects.selected {
        return;
    }
    if session_actions::captain_check_pending(&s.projects) {
        s.notice = session_actions::stream_notice(&s.projects);
        return;
    }
    s.projects.captain_followup = None;
    if let Some(id) =
        session_actions::captain_recipient(&s.projects).map(|session| session.id.clone())
    {
        if session_actions::composer_available(s) {
            session_actions::compose(s, id, tx);
            s.notice.clear();
        } else {
            s.notice = "Bring back this work before following up.".into();
        }
    } else {
        s.notice = session_actions::stream_notice(&s.projects);
    }
}

pub(super) fn toggle_finished(s: &mut State, tx: &mut Tx) {
    s.projects.reader = false;
    s.projects.work.expanded = !s.projects.work.expanded;
    focus(s, work::SETTLED.into(), tx);
}

fn enter_catalog(s: &mut State, tx: &mut Tx) {
    let keys = items(s);
    let key = current(s.projects.cursor.as_ref(), &keys, tx)
        .or_else(|| {
            s.projects
                .selected
                .as_ref()
                .map(|p| format!("project-{p}"))
                .filter(|key| keys.contains(key))
        })
        .or_else(|| keys.first().cloned());
    if key.as_deref() == Some(work::SETTLED) {
        toggle_finished(s, tx);
        return;
    }
    if let Some(path) = key.as_deref().and_then(|k| k.strip_prefix("project-")) {
        open_path(s, path);
        if s.projects.reader {
            focus_reader(s, tx);
        }
    } else {
        s.notice = "No project available. Refresh Projects to retry.".into();
    }
}

pub fn key_hints(s: &State) -> Vec<(&'static str, &'static str)> {
    if let Some(hints) = work::menu_hints(s) {
        return hints;
    }
    let mut hints = vec![("j/k", "Move"), ("g/G", "First/last")];
    if !s.projects.reader {
        hints.push(("l / Enter", "Project details"));
    } else {
        hints.extend([("h / Esc", "Back"), ("t", "Tasks"), ("m", "Sessions")]);
        if s.projects.tab == Tab::Sessions {
            if recipient(&s.projects).is_some() {
                hints.push(("l", "Toggle session history"));
                if let Some(action) = recipient(&s.projects).and_then(|row| s.session_action(&row.id)) {
                    hints.push(("⇧⌘S", if action == "Settle" { "Settle session" } else { "Restore session" }));
                }
            }
            if session_actions::composer_available(s) {
                hints.extend([("i", "Write to selected session"), ("⌘↩", "Send follow-up")]);
            }
        } else if s
            .projects
            .cursor
            .as_deref()
            .is_some_and(|key| key.starts_with("project-request-"))
        {
            hints.push(("l / Enter", "Open Inbox card"));
        } else if session_creation::available(&s.projects) {
            hints.push(("Enter", "Create session"));
        } else if s
            .projects
            .cursor
            .as_deref()
            .and_then(|key| session_for_task(&s.projects, key))
            .is_some()
        {
            hints.push(("l", "Go to session"));
        }
        if open_target(s).is_some()
            && (s.projects.tab == Tab::Sessions
                || s.projects
                    .cursor
                    .as_deref()
                    .is_some_and(|key| key.starts_with("project-task-")))
        {
            hints.push(("Enter", "Open session externally"));
        }
        if s.projects.detail_error.is_some() {
            hints.push(("Ctrl-X r", "Retry details"));
        }
    }
    if s.projects.tab == Tab::Tasks && session_actions::composer_available(s) {
        hints.push(("i", "Follow up to Stream"));
        if s.projects.reader {
            hints.push(("⌘↩", "Send to Stream"));
        }
    }
    if let Some(selected) = s
        .projects
        .list
        .iter()
        .find(|p| Some(&p.path) == s.projects.selected.as_ref())
    {
        hints.extend(selected.work_state(s.now().timestamp_millis()).key_hints());
    }
    hints
}
