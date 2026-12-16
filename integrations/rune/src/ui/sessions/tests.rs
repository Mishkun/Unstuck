use super::*;
use crate::{
    backend::Backend,
    ui::{self, cache::PrivateCache, session_settlement::Settlements},
};
use rune::{Env, Mods, Runtime};

const LOCAL: &str = r#"["local","session","ses_Same"]"#;
const HOME: &str = r#"["ssh:home-server","session","ses_Same"]"#;

fn data() -> Value {
    json!({"sessions":[
        {"id":LOCAL,"title":"Review","updatedAt":10},
        {"id":HOME,"title":"Review","updatedAt":20},
        {"id":LOCAL,"title":"Review","updatedAt":10},
        {"id":"ses_Unsafe","title":"Review","updatedAt":30}
    ],"unavailable":[]})
}

#[test]
fn two_hosts_same_raw_id_never_share_history_or_pending_draft() {
    let (backend, requests, _) = Backend::test_channels();
    let mut s = State::default();
    s.test_history_backend(backend);
    s.show_sessions = true;
    s.load_sessions(false);
    let (rpc, req) = requests.try_recv().unwrap();
    assert_eq!(req["method"], "sessions.list");
    s.receive_sessions(rpc, Ok(data()));
    assert_eq!(s.sessions.rows.len(), 2);
    assert_eq!(s.sessions.selected.as_deref(), Some(HOME));
    let (stale, history) = requests.try_recv().unwrap();
    assert_eq!(history["params"]["sessionID"], HOME);
    s.sessions
        .drafts
        .entry(HOME.into())
        .or_default()
        .text
        .insert("remote draft");
    assert!(send(&mut s));
    assert!(send(&mut s));
    let (rpc, write) = requests.try_recv().unwrap();
    assert_eq!(write["method"], "sessions.send");
    assert_eq!(write["params"]["sessionID"], HOME);
    assert_eq!(write["params"]["text"], "remote draft");
    assert!(requests.try_recv().is_err());
    s.open_session_row(LOCAL, false, &mut Tx::default());
    let (_, read) = requests.try_recv().unwrap();
    assert_eq!(read["params"]["sessionID"], LOCAL);
    projects::received(&mut s, stale, "session.history", Ok(json!({"items":[]})));
    assert!(s.sessions.history.expanded(LOCAL));
    s.sessions
        .drafts
        .entry(LOCAL.into())
        .or_default()
        .text
        .insert("local draft");
    sent(&mut s, rpc, &write["params"], Err("unknown".into()), true);
    assert_eq!(s.sessions.drafts[LOCAL].text.text, "local draft");
    s.open_session_row(HOME, false, &mut Tx::default());
    requests.try_recv().unwrap();
    send(&mut s);
    assert!(requests.try_recv().is_err());
}

#[test]
fn settlement_filter_and_publications_are_host_specific() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = State::default();
    s.demo = true;
    s.show_sessions = true;
    s.settlements = Settlements::load(Some(PrivateCache::at(
        dir.path().join("prefs/sessions.json"),
    )));
    s.sessions.request = Some(1);
    s.receive_sessions(1, Ok(data()));
    let hosts = ["local", "ssh:home-server"];
    s.observe_publications(&json!({"completeMessageSources":hosts,"completePermissionSources":hosts,"completeFormSources":hosts}),false);
    let mut tx = Tx::default();
    s.settle_selected_session(HOME, &mut tx);
    assert_eq!(s.sessions.selected.as_deref(), Some(LOCAL));
    s.set_sessions_filter(true, &mut tx);
    assert_eq!(s.sessions.selected.as_deref(), Some(HOME));
    s.settle_selected_session(HOME, &mut tx);
    assert!(!s.session_settled(HOME));
    assert!(s.sessions.selected.is_none());
    s.set_sessions_filter(false, &mut tx);
    s.open_session_row(HOME, false, &mut tx);
    s.settle_selected_session(HOME, &mut tx);
    for (host, id) in [("local", LOCAL), ("ssh:home-server", HOME)] {
        s.observe_publications(&json!({"sourceID":host,"messages":[{"sessionID":id,"messageID":json!([host,"message","new"]).to_string()}]}),true);
        assert_eq!(s.session_settled(HOME), id == LOCAL);
    }
}

fn digit(rt: &mut Runtime<State>, n: &str) {
    rt.key(KeyEvent {
        key: Key::Text(n.into()),
        mods: Mods {
            cmd: true,
            logo: true,
            ..Default::default()
        },
    });
    rt.frame(0.);
}

#[test]
fn workspace_round_trip_keeps_recipient_editor_focus_and_scrolled_list() {
    let mut s = State::default();
    fixture_all_sessions(&mut s);
    let id = s.sessions.selected.clone().unwrap();
    let edit = editor_key(&id);
    for i in 0..50 {
        let session = json!(["local", "session", format!("ses_{i}")]).to_string();
        s.sessions
            .rows
            .push(json!({"id":session,"title":"Test","updatedAt":0}));
    }
    let mut rt = Runtime::new(s, ui::view, (1080., 760.), Env::default());
    rt.frame(0.);
    rt.update(|_, tx| {
        tx.focus(edit.clone(), true);
        tx.scroll_to_instant("sessions-list", 0., 250.);
    });
    rt.frame(0.);
    rt.key(KeyEvent {
        key: Key::Text("draft".into()),
        mods: Mods::default(),
    });
    rt.frame(0.);
    let y = rt.scroll_offset_f64("sessions-list").unwrap().1;
    assert!(y > 100.);
    digit(&mut rt, "1");
    assert!(!rt.state.show_sessions);
    digit(&mut rt, "2");
    assert!(rt.state.show_projects);
    digit(&mut rt, "3");
    assert!(rt.state.show_sessions);
    assert_eq!(rt.presented_focus_key(), Some(edit.as_str()));
    assert_eq!(rt.state.sessions.drafts[&id].text.text, "draft");
    assert!((rt.scroll_offset_f64("sessions-list").unwrap().1 - y).abs() < 1.);
}

#[test]
fn empty_and_offline_have_no_stale_recipient() {
    let mut s = State::default();
    fixture_all_sessions(&mut s);
    s.sessions.request = Some(2);
    s.receive_sessions(2, Ok(json!({"sessions":[],"unavailable":["Home"]})));
    let mut rt = Runtime::new(s, ui::view, (1080., 760.), Env::default());
    rt.frame(0.);
    assert!(rt.find("sessions-status").is_some());
    assert!(rt.find("sessions-empty").is_some());
    assert!(rt.find("sessions-send").is_none());
    assert!(rt.state.sessions.selected.is_none());
}
#[test]
fn clicking_sessions_restores_each_editor_and_does_not_send_to_the_hidden_inbox() {
    let mut s = State::default();
    fixture_all_sessions(&mut s);
    let id = s.sessions.selected.clone().unwrap();
    let edit = editor_key(&id);
    s.show_sessions = false;
    let mut rt = Runtime::new(s, ui::view, (1080., 760.), Env::default());
    rt.frame(0.);
    let click = |rt: &mut Runtime<State>, key: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.);
    };
    rt.update(|_, tx| tx.focus("reply-release", true));
    rt.frame(0.);
    rt.key(KeyEvent {
        key: Key::Text("keep inbox".into()),
        mods: Mods::default(),
    });
    rt.frame(0.);
    click(&mut rt, "sessions-tab");
    assert!(rt.state.show_sessions);
    click(&mut rt, &edit);
    rt.key(KeyEvent {
        key: Key::Text("keep session".into()),
        mods: Mods::default(),
    });
    rt.frame(0.);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            cmd: true,
            ..Default::default()
        },
    });
    rt.frame(0.);
    assert_eq!(rt.state.notice, "Preview only — nothing sent.");
    click(&mut rt, "inbox-tab");
    assert_eq!(rt.presented_focus_key(), Some("reply-release"));
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("keep inbox"))
    );
    click(&mut rt, "sessions-tab");
    assert_eq!(rt.presented_focus_key(), Some(edit.as_str()));
    assert_eq!(rt.state.sessions.drafts[&id].text.text, "keep session");
}

#[test]
fn narrow_list_drills_into_exact_qualified_session_and_goes_back() {
    let mut s = State::default();
    fixture_all_sessions(&mut s);
    let mut rt = Runtime::new(s, ui::view, (390., 760.), Env::default());
    rt.frame(0.);
    let id = field(&rt.state.sessions.rows[2], "id").to_owned();
    for key in [format!("sessions-row-{id}"), "sessions-back".into()] {
        let (x, y) = rt.find(&key).unwrap_or_else(|| panic!("missing {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.);
        assert_eq!(rt.state.sessions.selected.as_ref(), Some(&id));
    }
    assert!(rt.find("sessions-list").is_some());
}
#[test]
fn narrow_sidebar_virtualizes_and_keeps_host_when_title_is_long() {
    let mut s = State::default();
    fixture_all_sessions(&mut s);
    s.sidebar_width = Some(220.);
    for n in 0..850 {
        let session = json!(["local", "session", format!("ses_{n}")]).to_string();
        s.sessions
            .rows
            .push(json!({"id":session,"title":"A very long title ".repeat(20),"updatedAt":0}));
    }
    let mut rt = Runtime::new(s, ui::view, (1080., 760.), Env::default());
    rt.frame(0.);
    let list = rt.presented("sessions-list").unwrap().0;
    assert!((list[2] - 220.).abs() < 1.);
    let count = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .filter(|e| {
                e.key
                    .as_deref()
                    .is_some_and(|k| k.starts_with("sessions-row-"))
            })
            .count()
    };
    assert!(count(&rt) > 3 && count(&rt) < 100);
    rt.update(|_, tx| tx.scroll_to_bottom_instant("sessions-list"));
    rt.frame(0.);
    rt.frame(0.1);
    let last = field(rt.state.sessions.rows.last().unwrap(), "id");
    let key = format!("sessions-row-{last}");
    let target = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(&key))
        .unwrap();
    assert!(
        target
            .label
            .as_deref()
            .unwrap()
            .contains(&session_host::label(last))
    );
    assert!(
        target.rect[0] >= list[0] && target.rect[0] + target.rect[2] <= list[0] + list[2] + 0.5
    );
}
#[test]
fn disconnected_host_never_falls_through_to_identically_named_local_session() {
    let mut s = State::default();
    s.demo = true;
    s.show_sessions = true;
    s.sessions.request = Some(1);
    s.receive_sessions(1, Ok(data()));
    assert_eq!(s.sessions.selected.as_deref(), Some(HOME));
    s.sessions.request = Some(2);
    s.receive_sessions(
        2,
        Ok(json!({"sessions":[data()["sessions"][0]],"unavailable":["Home"]})),
    );
    assert!(s.sessions.selected.is_none());
    s.sessions.request = Some(3);
    s.receive_sessions(3, Ok(data()));
    assert_eq!(s.sessions.selected.as_deref(), Some(HOME));
}

#[test]
fn sessions_group_order_matches_navigation_and_archive_footer() {
    let mut s = State::default();
    fixture_all_sessions(&mut s);
    let mut rt = Runtime::new(s, ui::view, (1080., 760.), Env::default());
    rt.frame(0.);
    assert!(rt.find("sessions-filters").is_none());
    let rect = |rt: &Runtime<State>, key: &str| rt.presented(key).unwrap().0;
    let first = rect(&rt, "sessions-agent-Project");
    let second = rect(&rt, "sessions-agent-Fleeting");
    assert!(first[1] < second[1]);
    let list = rect(&rt, "sessions-list");
    let [x,y,w,h] = rect(&rt, "sessions-archive");
    assert!(y >= list[1]+list[3]-1.);
    rt.key(KeyEvent { key: Key::Text("j".into()), mods: Mods::default() });
    rt.frame(0.);
    assert_eq!(rt.state.sessions.selected.as_deref(), Some(field(&rt.state.sessions.rows[2], "id")));
    rt.pointer_down(x+w/2.,y+h/2.);
    rt.pointer_up(x+w/2.,y+h/2.);
    rt.frame(0.);
    assert!(rt.state.sessions.settled);
    assert!(rt.find("sessions-archive-heading").is_some());
    rt.key(KeyEvent { key: Key::Text("X".into()), mods: Mods { shift: true, ..Default::default() } });
    rt.frame(0.);
    assert!(!rt.state.sessions.settled);
    assert_eq!(rt.state.sessions.selected.as_deref(), Some(field(&rt.state.sessions.rows[2], "id")));
}