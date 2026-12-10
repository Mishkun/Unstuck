use super::*;
use crate::{
    backend::{Backend, Response},
    ui,
};
use rune::{Env, Runtime, Tx};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const A: &str = "projects/alpha";
const B: &str = "projects/beta";

fn detail(task: &str) -> Value {
    json!({
        "tasks": [{"id": task, "title": task, "status": "open", "deps": [], "owners": []}],
        "sessions": [{"id": "[\"local\",\"session\",\"ses_test\"]", "title": "Member", "status": "unknown"}]
    })
}

fn catalog() -> Value {
    json!([
        {"path": A, "name": "Alpha", "status": "open", "open": 1, "active": 0, "closed": 0,
         "outline": detail("alpha-outline")},
        {"path": B, "name": "Beta", "status": "open", "open": 1, "active": 0, "closed": 0,
         "outline": detail("beta-outline")}
    ])
}

fn reply(responses: &mpsc::Sender<Response>, id: u64, result: Result<Value, &str>) {
    responses
        .send(Response {
            id,
            partial: false,
            error: result.as_ref().err().map(|error| (*error).to_owned()),
            result: result.ok(),
            error_detail: None,
        })
        .unwrap();
}

fn next(requests: &mpsc::Receiver<(u64, Value)>, method: &str, path: Option<&str>) -> u64 {
    let (id, value) = requests.try_recv().unwrap();
    assert_eq!(value["method"], method);
    assert_eq!(value["params"]["path"].as_str(), path);
    id
}

fn render(rt: &mut Runtime<State>) {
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

#[test]
fn catalog_cursor_updates_header_and_work_target_before_delayed_details() {
    let mut s = State::default();
    let (backend, requests, responses) = Backend::test_channels();
    s.test_history_backend(backend);
    s.show_projects = true;
    let mut entries = catalog();
    entries[1].as_object_mut().unwrap().remove("outline");
    let list_id = 100;
    s.projects.list_request = Some(list_id);
    received(&mut s, list_id, "projects.list", Ok(entries));
    let alpha = next(&requests, "projects.detail", Some(A));
    let mut rt = Runtime::new(s, ui::view, (1080., 760.), Env::default());
    rt.frame(0.);
    let context = |rt: &Runtime<State>, path: &str, title: &str| {
        assert_eq!(rt.state.projects.selected.as_deref(), Some(path));
        assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("projects-title")
            && e.text.as_deref() == Some(title)));
    };

    super::tests::letter(&mut rt, "g");
    super::tests::letter(&mut rt, "j");
    assert_eq!(rt.presented_focus_key(), Some("project-projects/beta"));
    context(&rt, B, "Beta");
    assert!(rt.find("project-task-alpha-outline").is_none());
    let beta = next(&requests, "projects.detail", Some(B));

    reply(&responses, alpha, Ok(detail("late-alpha")));
    render(&mut rt);
    context(&rt, B, "Beta");
    assert_eq!(rt.state.projects.detail_request, Some(beta));
    assert!(rt.find("project-task-late-alpha").is_none());

    for shortcut in ["d", "z", "x"] {
        super::tests::letter(&mut rt, shortcut);
        assert!(rt.find("project-work-menu").is_some());
        assert!(rt.elements().iter().any(|e| {
            e.key.as_deref() == Some("project-work-subject")
                && e.text.as_deref() == Some("Beta")
        }));
        super::tests::press(&mut rt, rune::Key::Escape);
        assert_eq!(rt.presented_focus_key(), Some("project-projects/beta"));
    }
    super::tests::letter(&mut rt, "k");
    context(&rt, A, "Alpha");
    assert!(rt.find("project-task-late-alpha").is_some());
    let _alpha_refresh = next(&requests, "projects.detail", Some(A));
    super::tests::letter(&mut rt, "G");
    assert_eq!(rt.presented_focus_key(), Some("project-projects/beta"));
    context(&rt, B, "Beta");
    assert!(requests.try_recv().is_err(), "reuse Beta's pending detail read");
    reply(&responses, beta, Ok(detail("beta-live")));
    render(&mut rt);
    assert!(rt.find("project-task-beta-live").is_some());
    click(&mut rt, "project-projects/alpha");
    context(&rt, A, "Alpha");
    assert!(rt.state.projects.reader);
    assert!(rt.find("project-task-beta-live").is_none());
}

#[test]
fn delayed_transport_shows_local_outlines_before_catalog_and_live_details() {
    let mut s = State::default();
    let (backend, requests, responses) = Backend::test_channels();
    s.test_history_backend(backend);
    prewarm(&mut s);
    assert!(!s.show_projects);
    let list_id = next(&requests, "projects.list", None);
    let preview_id = next(&requests, "projects.preview", None);
    let mut rt = Runtime::new(s, ui::view, (1080., 760.), Env::default());
    rt.frame(0.);
    let delayed_preview = responses.clone();
    let cold_start = Instant::now();
    let preview = thread::spawn(move || {
        thread::sleep(Duration::from_millis(250));
        reply(&delayed_preview, preview_id, Ok(catalog()));
    });

    click(&mut rt, "projects-tab");
    assert!(!rt.state.projects.loaded);
    assert!(rt.find("projects-loading").is_some());
    assert!(rt.find("project-projects/alpha").is_none());
    assert!(rt.find(session_creation::BUTTON).is_none());
    assert!(
        requests.try_recv().is_err(),
        "prewarm already owns the catalog reads"
    );
    preview.join().unwrap();
    render(&mut rt);
    let cold = cold_start.elapsed();
    assert!(rt.find("project-task-alpha-outline").is_some());
    let alpha = next(&requests, "projects.detail", Some(A));

    let switch_start = Instant::now();
    click(&mut rt, "project-projects/beta");
    assert!(rt.find("project-task-beta-outline").is_some());
    assert!(rt.find("project-task-alpha-outline").is_none());
    let switching = switch_start.elapsed();
    let beta = next(&requests, "projects.detail", Some(B));

    click(&mut rt, "projects-sessions-tab");
    assert!(rt
        .find("project-session-[\"local\",\"session\",\"ses_test\"]")
        .is_some());
    assert!(rt.find("project-followup-shell").is_none());
    assert!(keyboard::open_target(&rt.state).is_none());
    rt.update(|s, _| {
        assert!(!keyboard(s, "i", &mut Tx::default()));
        assert!(!send_followup(s));
        open_session(s, "[\"local\",\"session\",\"ses_test\"]".into());
    });
    click(&mut rt, "project-projects/alpha");
    assert_eq!(rt.state.projects.selected.as_deref(), Some(A));
    click(&mut rt, "project-projects/beta");
    assert_eq!(rt.state.projects.selected.as_deref(), Some(B));
    click(&mut rt, "project-projects/alpha");
    assert_eq!(rt.state.projects.selected.as_deref(), Some(A));
    assert!(
        requests.try_recv().is_err(),
        "pending reads or previews must not emit side effects"
    );

    let delayed_detail = responses.clone();
    let hydration_start = Instant::now();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(350));
        reply(&delayed_detail, beta, Ok(detail("beta-live")));
    })
    .join()
    .unwrap();
    render(&mut rt);
    let hydration = hydration_start.elapsed();
    assert!(rt.find("project-task-alpha-outline").is_some());
    assert!(rt.find("project-task-beta-live").is_none());

    reply(&responses, alpha, Ok(detail("alpha-live")));
    render(&mut rt);
    assert!(rt.find("project-task-alpha-live").is_some());
    assert_eq!(rt.state.projects.selected.as_deref(), Some(A));
    assert!(rt.state.projects.reader, "hydrating an outline keeps focus in its reader");
    click(&mut rt, "project-projects/beta");
    assert!(rt.find("project-task-beta-live").is_some());
    let beta_refresh = next(&requests, "projects.detail", Some(B));

    let mut ordered = catalog();
    ordered[0]["activityAt"] = json!(100);
    reply(&responses, list_id, Ok(ordered));
    reply(&responses, beta_refresh, Err("offline"));
    render(&mut rt);
    assert_eq!(rt.state.projects.selected.as_deref(), Some(B));
    assert!(rt.find("project-task-beta-live").is_some());
    assert!(requests.try_recv().is_err());

    click(&mut rt, "refresh");
    let next_list = next(&requests, "projects.list", None);
    let beta_refresh = next(&requests, "projects.detail", Some(B));
    assert!(rt.find("project-task-beta-live").is_some());
    reply(&responses, next_list, Ok(json!([catalog()[0]])));
    reply(&responses, beta_refresh, Ok(detail("late-removed-beta")));
    render(&mut rt);
    assert!(rt.find("project-projects/alpha").is_some());
    assert!(rt.state.projects.selected.is_none());
    assert!(rt.state.projects.detail.is_none());
    assert!(requests.try_recv().is_err());

    eprintln!(
        "Rune first outline after delayed preview: {cold:?}; known project click→frame: {switching:?}; delayed detail→frame: {hydration:?}"
    );
}

#[test]
fn restart_restores_outlines_and_recent_details_before_transport_replies() {
    let dir = tempfile::tempdir().unwrap();
    let snapshot = dir.path().join("private/projects.json");
    let mut s = State::default();
    s.test_project_cache(snapshot.clone());
    let (backend, requests, responses) = Backend::test_channels();
    s.test_history_backend(backend);
    prewarm(&mut s);
    let _list = next(&requests, "projects.list", None);
    let preview = next(&requests, "projects.preview", None);
    reply(&responses, preview, Ok(catalog()));
    ui::poll(&mut s, false, &mut Tx::default());
    let alpha = next(&requests, "projects.detail", Some(A));
    reply(&responses, alpha, Ok(detail("alpha-known")));
    ui::poll(&mut s, false, &mut Tx::default());
    drop(s);

    let (backend, requests, responses) = Backend::test_channels();
    let mut restarted = State::default();
    restarted.test_history_backend(backend);
    restarted.test_project_cache(snapshot);
    prewarm(&mut restarted);
    let list = next(&requests, "projects.list", None);
    let alpha = next(&requests, "projects.detail", Some(A));
    let mut rt = Runtime::new(restarted, ui::view, (1080., 760.), Env::default());
    rt.frame(0.);
    let restart_start = Instant::now();
    click(&mut rt, "projects-tab");
    assert!(rt.find("project-task-alpha-known").is_some());
    let restart = restart_start.elapsed();

    click(&mut rt, "project-projects/beta");
    let beta = next(&requests, "projects.detail", Some(B));
    assert!(rt.find("project-task-beta-outline").is_some());
    assert!(rt.find("project-task-alpha-known").is_none());
    click(&mut rt, "project-projects/alpha");
    assert!(
        requests.try_recv().is_err(),
        "reopened project reused the startup request"
    );

    reply(&responses, list, Err("offline"));
    reply(&responses, alpha, Err("offline"));
    reply(&responses, beta, Ok(detail("beta-known")));
    render(&mut rt);
    assert!(rt.find("project-task-alpha-known").is_some());
    assert!(rt.find("project-task-beta-known").is_none());
    assert!(refresh_error(&rt.state)
        .unwrap()
        .contains("Showing saved project list"));
    eprintln!(
        "Rune reopened cache click→first detail frame, with both reads outstanding: {restart:?}"
    );
}

#[test]
fn sessions_use_local_detail_before_remote_and_ignore_superseded_enrichment() {
    const LOCAL: &str = r#"["local","session","ses_test"]"#;
    const UNKNOWN: &str = r#"["unknown","session","ses_captain"]"#;
    const REMOTE: &str = r#"["ssh:home","session","ses_captain"]"#;

    let mut s = State::default();
    let (backend, requests, responses) = Backend::test_channels();
    s.test_history_backend(backend);
    s.show_projects = true;
    s.projects.list_request = Some(100);
    let mut list = catalog();
    list[0]["outline"]["mainSessionID"] = json!(UNKNOWN);
    list[0]["outline"]["sessions"] = json!([
        {"id": UNKNOWN, "title": "Saved captain", "status": "unknown"},
        {"id": r#"["unknown","session","ses_test"]"#, "title":"Saved member", "status":"unknown"},
    ]);
    received(&mut s, 100, "projects.list", Ok(list));
    select(&mut s, A.to_owned());
    let first = next(&requests, "projects.detail", Some(A));
    let mut rt = Runtime::new(s, ui::view, (1080., 760.), Env::default());
    rt.frame(0.);
    super::tests::letter(&mut rt, "m");
    assert_eq!(sidekick_session(&rt.state), None);
    assert_eq!(rt.state.projects.selected_session.as_deref(), Some(UNKNOWN));

    let send_partial = |id, task| {
        let mut local = detail(task);
        local["mainSessionID"] = json!(UNKNOWN);
        local["sessions"].as_array_mut().unwrap().insert(
            0,
            json!({"id": UNKNOWN, "title": "Saved captain", "status": "unknown"}),
        );
        responses
            .send(Response {
                id,
                partial: true,
                error: None,
                result: Some(local),
                error_detail: None,
            })
            .unwrap();
    };

    let started = Instant::now();
    send_partial(first, "old-local");
    render(&mut rt);
    let local_frame = started.elapsed();
    assert!(rt.find(&keyboard::session_key(LOCAL)).is_some());
    assert_eq!(sidekick_session(&rt.state), Some((LOCAL, "Member")));
    assert_eq!(rt.state.projects.detail_request, Some(first));
    assert!(session_actions::captain_check_pending(&rt.state.projects));
    assert!(session_actions::captain_recipient(&rt.state.projects).is_none());
    assert!(rt.state.projects.confirmed_details.is_empty());
    assert_eq!(rt.presented_focus_key(), Some(keyboard::session_key(LOCAL).as_str()));
    rt.update(|s, tx| {
        assert!(keyboard(s, "open-external", tx));
    });
    let (_, open) = requests.try_recv().unwrap();
    assert_eq!(open["method"], "session.open");
    assert_eq!(open["params"]["sessionID"], LOCAL);

    rt.update(|s, _| refresh(s));
    let _list = next(&requests, "projects.list", None);
    let second = next(&requests, "projects.detail", Some(A));
    send_partial(second, "new-local");
    send_partial(first, "stale-local");
    reply(&responses, first, Ok(detail("stale-final")));
    render(&mut rt);
    assert_eq!(rt.state.projects.detail_request, Some(second));
    assert_eq!(rt.state.projects.detail.as_ref().unwrap().tasks[0].id, "new-local");
    assert_eq!(sidekick_session(&rt.state), Some((LOCAL, "Member")));

    let mut full = detail("enriched");
    full["mainSessionID"] = json!(REMOTE);
    full["captain"] = json!({"status":"resolved","sessionID":REMOTE});
    full["sessions"].as_array_mut().unwrap().insert(
        0,
        json!({"id": REMOTE, "title": "Remote captain", "status": "working"}),
    );
    let started = Instant::now();
    reply(&responses, second, Ok(full));
    render(&mut rt);
    let remote_frame = started.elapsed();
    assert!(rt.find(&keyboard::session_key(REMOTE)).is_some());
    assert_eq!(sidekick_session(&rt.state), Some((LOCAL, "Member")));
    assert_eq!(rt.state.projects.detail_request, None);
    assert_eq!(session_actions::captain_recipient(&rt.state.projects).unwrap().id, REMOTE);
    assert_eq!(rt.state.projects.confirmed_details[0].1.tasks[0].id, "enriched");

    // If enrichment fails after a local frame, the row is still verified and
    // actionable, and the previous confirmed cache hasn't been overwritten.
    rt.update(|s, _| refresh(s));
    let _list = next(&requests, "projects.list", None);
    let third = next(&requests, "projects.detail", Some(A));
    send_partial(third, "new-local-with-outage");
    reply(&responses, third, Err("offline"));
    render(&mut rt);
    assert_eq!(sidekick_session(&rt.state), Some((LOCAL, "Member")));
    assert!(session_actions::captain_recipient(&rt.state.projects).is_none());
    assert_eq!(rt.state.projects.confirmed_details[0].1.tasks[0].id, "enriched");
    eprintln!("Rune Projects: partial response to usable Sessions frame {local_frame:?}; enrichment to rendered frame {remote_frame:?}");
}
