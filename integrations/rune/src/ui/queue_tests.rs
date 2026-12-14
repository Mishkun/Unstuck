use super::*;
use rune::{Env, Key, KeyEvent, Runtime};

#[test]
fn parking_hides_only_its_local_cards_and_never_mutates_triage() {
    let path = "projects/parked";
    let session = |host, sid| json!([host, "session", sid]).to_string();
    let row = |id, session_id, paths: &[&str]| {
        json!({
            "messageID":id, "sessionID":session_id, "disposition":"open",
            "priority":"async", "revision":1, "projects":paths.iter().map(|path|json!({"path":path})).collect::<Vec<_>>(),
        })
    };
    let solo = session("local", "ses_solo");
    let mut s = State::default();
    let until = s.now().timestamp_millis() + 1000;
    s.snapshot(json!({
        "parkedWork":[{"path":path,"until":until,"sessions":[solo]}],
        "messages":[
            row("solo", solo.clone(), &[path]),
            row("missing-attribution", solo, &[]),
            row("shared", session("local", "ses_shared"), &[path,"projects/active"]),
            row("remote", session("remote", "ses_solo"), &[path]),
        ],
        "forms":[], "triage":[],
    }));
    assert_eq!(s.rows.len(), 4);
    let ids = |s: &State| {
        s.queue()
            .into_iter()
            .map(|row| field(row, "id").to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&s), ["shared", "remote"]);
    assert!(s.triage.is_empty());
    assert!(s.queue_for(true).is_empty());
    s.scene_now = DateTime::from_timestamp_millis(until).map(|at| at.with_timezone(&Local));
    assert_eq!(ids(&s).len(), 4);
}

#[test]
fn read_appearance_follows_the_displayed_revision_across_refresh() {
    let mut s = State::default();
    fixture(&mut s);
    let mut ui = Runtime::new(s, view, (1080., 760.), Env::default());
    ui.frame(0.);
    let label = |ui: &Runtime<State>| {
        ui.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("row-docs"))
            .unwrap()
            .label
            .unwrap()
    };
    assert!(label(&ui).ends_with(" · Read"));
    ui.update(|s, _| s.receipts_known = false);
    ui.frame(0.);
    assert!(label(&ui).ends_with(" · Read"));
    ui.update(|s, _| s.rows.iter_mut().find(|r| r["id"] == "docs").unwrap()["revision"] = json!(2));
    ui.frame(0.);
    assert!(!label(&ui).ends_with(" · Read"));
}

#[test]
fn rendered_rows_keep_geometry_across_receipts_focus_and_refresh() {
    let mut state = State::default();
    fixture(&mut state);
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    let row = ui.presented("row-verify").unwrap().0;
    let body = ui.presented("row-body-verify").unwrap().0;
    for known in [false, true, false] {
        ui.update(|s, tx| {
            s.receipts_known = known;
            s.read.insert(("verify".into(), 1));
            s.selected = Some("verify".into());
            s.rows.reverse();
            tx.focus("row-verify", true);
        });
        for dt in [0., 0.08, 0.3] {
            ui.frame(dt);
            assert_eq!(ui.presented("row-verify").unwrap().0, row);
            assert_eq!(ui.presented("row-body-verify").unwrap().0, body);
        }
    }
}

#[test]
fn keyboard_visits_the_same_project_grouped_order_as_sidebar() {
    let mut state = State::default();
    fixture(&mut state);
    let expected: Vec<_> = state
        .queue()
        .iter()
        .map(|r| field(r, "id").to_owned())
        .collect();
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    for (i, id) in expected.iter().enumerate() {
        ui.key(KeyEvent {
            key: Key::Text(if i == 0 { "g" } else { "j" }.into()),
            mods: Default::default(),
        });
        ui.frame(0.);
        assert_eq!(ui.state.selected.as_ref(), Some(id));
        assert_eq!(ui.presented_focus_key(), Some(format!("row-{id}").as_str()));
    }
    for id in expected.iter().rev().skip(1) {
        ui.key(KeyEvent {
            key: Key::Text("k".into()),
            mods: Default::default(),
        });
        ui.frame(0.);
        assert_eq!(ui.state.selected.as_ref(), Some(id));
    }
}

#[test]
fn queue_preview_uses_plain_leading_sentence_without_link_markup() {
    assert_eq!(
        queue_preview("**Review [the change](https://example.com/a).** More details follow."),
        "Review the change."
    );
    assert_eq!(queue_preview("Ready. Details follow."), "Ready.");
    assert_eq!(
        queue_preview("- [Review](https://example.com)\n- Later"),
        "Review"
    );
}

fn message(id: &str, name: &str, priority: &str, at: i64) -> Value {
    json!({
        "id": id, "projectLabel": name, "priority": priority,
        "createdAt": at, "revision": 1, "disposition": "open"
    })
}

fn ids(s: &State) -> Vec<&str> {
    s.queue().into_iter().map(|r| field(r, "id")).collect()
}

#[test]
fn groups_by_urgency_then_orders_projects_and_their_items_by_recency() {
    let s = State {
        rows: vec![
            message("b-block", "Beta", "blocking", 1),
            message("a-info", "Alpha", "info", 5),
            message("none", "", "blocking", 6),
            message("a-block", "Alpha", "blocking", 2),
            message("b-info", "Beta", "info", 3),
            message("b-new", "Beta", "blocking", 4),
        ],
        ..State::default()
    };
    assert_eq!(
        ids(&s),
        ["none", "b-new", "b-block", "a-block", "a-info", "b-info"]
    );
}

#[test]
fn snapshot_order_does_not_change_equal_priority_and_time_rows() {
    let mut s = State {
        rows: vec![
            message("b", "Alpha", "info", 1),
            message("a", "Alpha", "info", 1),
        ],
        ..State::default()
    };
    assert_eq!(ids(&s), ["a", "b"]);
    s.rows.reverse();
    assert_eq!(ids(&s), ["a", "b"]);
}

#[test]
fn grouping_preserves_hidden_triage_and_settled_filter() {
    let mut s = State {
        rows: vec![
            message("hidden", "Alpha", "blocking", 1),
            message("open", "Beta", "async", 2),
            message("closed", "Alpha", "info", 3),
        ],
        ..State::default()
    };
    s.rows[2]["disposition"] = json!("resolved");
    s.triage
        .insert("hidden".into(), json!({"revision": 1, "until": null}));
    assert_eq!(ids(&s), ["open"]);
    s.hidden = true;
    assert_eq!(ids(&s), ["hidden"]);
    s.hidden = false;
    s.include_settled = true;
    assert_eq!(ids(&s), ["open", "closed"]);
}

#[test]
fn identity_separates_same_named_projects_and_missing_project_ignores_title() {
    let mut a = message("a", "Same", "info", 1);
    let mut b = message("b", "Same", "info", 1);
    a["projects"] = json!([{"name":"Same", "path":"projects/a"}]);
    b["projects"] = json!([{"name":"Same", "path":"projects/b"}]);
    assert_ne!(queue_project(&a), queue_project(&b));
    let mut none = message("none", "", "info", 1);
    none["title"] = json!("A session is not a project");
    assert_eq!(queue_project_label(&none), "No project");
    assert!(queue_project(&none).0);
}

#[test]
fn same_project_path_stays_host_scoped_and_remote_project_is_display_only() {
    let a = json!({"title":"[local] Session", "sessionID":"[\"local\",\"session\",\"s\"]",
        "projects":[{"name":"Inbox", "path":"projects/inbox", "id":"local-1"}]});
    let b = json!({"title":"[example-host] Session", "sessionID":"[\"ssh:example-host\",\"session\",\"s\"]",
        "projects":[{"name":"Inbox", "path":"projects/inbox", "id":"server-9"}]});
    let mut renamed = b.clone();
    renamed["projects"][0]["name"] = json!("Renamed project");
    assert_ne!(queue_project(&a), queue_project(&b));
    assert_eq!(queue_project(&b), queue_project(&renamed));
    assert_eq!(queue_project_label(&b), "Inbox · example-host");
    assert_eq!(local_project_path(&a), Some("projects/inbox"));
    assert_eq!(local_project_path(&b), None);
    let mut s = State {
        rows: vec![json!({"id":"remote", "sessionID":b["sessionID"], "projects":b["projects"]})],
        selected: Some("remote".into()),
        ..Default::default()
    };
    s.visit_linked_project(&mut rune::Tx::default());
    assert!(!s.show_projects);
}

#[test]
fn progressive_form_keeps_messages_and_final_snapshot_applies_attribution() {
    let form = json!({"id":"[\"ssh:server\",\"native\",\"f\"]","sessionID":"[\"ssh:server\",\"session\",\"s\"]",
        "sessionTitle":"[Server] Form session", "fields":[{"description":"Form prompt"}]});
    let message = json!({"messageID":"[\"ssh:server\",\"message\",\"m\"]",
        "sessionID":form["sessionID"],"title":"[Server] Message","disposition":"open"});
    let mut s = State::default();
    s.apply_live(
        json!({"sourceID":"ssh:server","messages":[message],"triage":[]}),
        true,
    );
    s.apply_live(json!({"sourceID":"ssh:server","forms":[form]}), true);
    assert_eq!(s.rows.len(), 2);
    assert_eq!(s.rows[1]["title"], "[Server] Form session");
    assert_eq!(s.rows[1]["body"], "Form prompt");
    let mut hydrated = form;
    hydrated["projectStatus"] = json!("ok");
    hydrated["projects"] = json!([{"path":"projects/shared","name":"Real project title"}]);
    s.apply_live(
        json!({"messages":[message], "forms":[hydrated], "triage":[],
        "completeMessageSources":["ssh:server"],"completeFormSources":["ssh:server"]}),
        false,
    );
    assert_eq!(s.rows.len(), 2);
    assert_eq!(
        queue_project_label(&s.rows[1]),
        "Real project title · Server"
    );
    assert_eq!(local_project_path(&s.rows[1]), None);
}

#[test]
fn receipts_and_selection_do_not_reorder_or_fabricate_receipts() {
    let mut s = State {
        rows: vec![
            message("b", "Beta", "blocking", 1),
            message("a", "Alpha", "info", 1),
        ],
        ..State::default()
    };
    assert_eq!(ids(&s), ["b", "a"]);
    assert!(s.read.is_empty());
    s.selected = Some("b".into());
    s.receipts_known = true;
    s.read.insert(("b".into(), 1));
    assert_eq!(ids(&s), ["b", "a"]);
    s.receipts_known = false;
    assert_eq!(ids(&s), ["b", "a"]);
    assert_eq!(s.read, HashSet::from([("b".into(), 1)]));
}

fn fyi(id: &str, thread: &str, at: i64) -> Value {
    let mut row = message(id, "Alpha", "info", at);
    row["source"] = json!("message");
    row["messageID"] = json!(id);
    row["threadID"] = json!(thread);
    row["body"] = json!(id);
    row["card"] = json!({"kind":"fyi","brief":id});
    row
}

#[test]
fn latest_fyi_is_the_queue_row_and_older_posts_remain_chronological_history() {
    let mut s = State {
        demo: true,
        rows: vec![
            fyi("new", "one", 3),
            fyi("old", "one", 1),
            fyi("middle", "one", 2),
        ],
        ..Default::default()
    };
    assert_eq!(ids(&s), ["new"]);
    s.select("new".into());
    assert_eq!(
        s.history
            .iter()
            .map(|r| field(r, "messageID"))
            .collect::<Vec<_>>(),
        ["old", "middle", "new"]
    );
    assert!(
        s.read.is_empty(),
        "aggregation/history must not manufacture receipts"
    );
    s.archive_selected();
    assert!(
        ids(&s).is_empty(),
        "every known status update archives together"
    );
    s.hidden = true;
    assert_eq!(ids(&s), ["new", "middle", "old"]);
    s.rows.push(fyi("next", "one", 4));
    assert_eq!(
        ids(&s),
        ["new", "middle", "old"],
        "archived updates stay accessible"
    );
    s.hidden = false;
    assert_eq!(ids(&s), ["next"]);
    s.select("next".into());
    assert_eq!(s.history.len(), 4);
    s.archive_selected();
    s.rows.last_mut().unwrap()["revision"] = json!(2);
    assert_eq!(ids(&s), ["next"], "a revised head invalidates its archive");
}

#[test]
fn archiving_a_status_previews_known_thread_peers_but_sends_only_the_selected_item() {
    let (backend, requests, _responses) = Backend::test_channels();
    let mut actionable = fyi("decision", "one", 2);
    actionable["priority"] = json!("blocking");
    actionable["card"] = json!({"kind":"decision","choices":[{"label":"Ship"}]});
    let rows = vec![
        fyi("new", "one", 4),
        fyi("old", "one", 1),
        actionable,
        fyi("other", "two", 3),
    ];
    let mut s = State {
        backend: Some(backend),
        rows: rows.clone(),
        ..Default::default()
    };
    s.select("new".into());
    assert_eq!(
        archive_scope(s.selected_row().unwrap()).0,
        "Archive all status updates in this thread",
        "the toolbar and AX name state the archive scope"
    );
    s.archive_selected();
    let writes: Vec<_> = requests
        .try_iter()
        .filter(|(_, req)| req["method"] == "triage")
        .collect();
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0].1["params"]["items"],
        json!([{"id":"new","source":"message","revision":1}]),
        "the bridge expands archive scope from authoritative records"
    );
    assert_eq!(ids(&s), ["decision", "other"]);
    assert_eq!(s.pending_triage.len(), 2);
    assert!(s.pending_triage.contains_key("new") && s.pending_triage.contains_key("old"));
    s.rows.push(fyi("future", "one", 5));
    assert_eq!(
        ids(&s),
        ["decision", "future", "other"],
        "a new status update stays visible"
    );
}

#[test]
fn archiving_an_actionable_or_native_message_keeps_single_target_scope() {
    for id in ["decision", "form"] {
        let mut status = fyi("status", "one", 3);
        status["projectLabel"] = json!("Alpha");
        let mut item = fyi(id, "one", 2);
        if id == "decision" {
            item["priority"] = json!("blocking");
            item["card"] = json!({"kind":"decision","choices":[{"label":"Ship"}]});
        } else {
            item["source"] = json!("native");
        }
        let (backend, requests, _responses) = Backend::test_channels();
        let mut s = State {
            backend: Some(backend),
            rows: vec![status, item],
            ..Default::default()
        };
        s.select(id.into());
        s.archive_selected();
        let writes: Vec<_> = requests
            .try_iter()
            .filter(|(_, req)| req["method"] == "triage")
            .collect();
        assert_eq!(writes.len(), 1);
        assert_eq!(
            writes[0].1["params"]["items"],
            json!([{"id":id,"source":if id == "decision" { "message" } else { "native" },"revision":1}])
        );
        assert_eq!(s.pending_triage.len(), 1);
        assert!(s.pending_triage.contains_key(id));
        assert!(!s.pending_triage.contains_key("status"));
        assert_eq!(ids(&s), ["status"], "{id} leaves the status update visible");
    }
}

#[test]
fn replies_and_receipts_have_no_independent_archive_scope() {
    let s = State {
        rows: vec![fyi("post", "one", 1)],
        ..Default::default()
    };
    for activity in [
        json!({"type":"reply","reply":{"id":"r","kind":"answer","text":"Mine"}}),
        json!({"type":"receipt","receipt":{"at":2}}),
    ] {
        let entry = json!({"messageID":"post","threadID":"one","revision":1,"activity":activity});
        assert_eq!(s.history_state(&entry), None);
        assert_eq!(s.history_archive_help(&entry), None);
    }
    let post = json!({"messageID":"post","threadID":"one","revision":1,"body":"Status"});
    assert_eq!(s.history_state(&post), Some(HistoryState::Inbox));
    assert!(s.history_archive_help(&post).is_some());
}

#[test]
fn failed_status_archive_clears_the_whole_preview_and_reconciles() {
    let rows = vec![fyi("new", "one", 2), fyi("old", "one", 1)];
    let (backend, requests, responses) = Backend::test_channels();
    let mut s = State {
        backend: Some(backend),
        rows: rows.clone(),
        ..Default::default()
    };
    s.select("new".into());
    s.archive_selected();
    let (rpc, _) = requests
        .try_iter()
        .find(|(_, req)| req["method"] == "triage")
        .unwrap();
    assert!(s.pending_triage.contains_key("old"));
    responses
        .send(crate::backend::Response {
            id: rpc,
            partial: false,
            result: None,
            error: Some("Archive rejected.".into()),
            error_detail: None,
        })
        .unwrap();
    let mut ui = Runtime::new(s, view, (1080., 760.), Env::default());
    ui.update(|s, tx| {
        poll(s, true, tx);
    });
    assert!(ui.state.pending_triage.is_empty());
    assert!(ui.state.triage_previews.is_empty());
    assert_eq!(ids(&ui.state), ["new"]);
    assert_eq!(ui.state.selected.as_deref(), Some("new"));
    assert_eq!(ui.state.notice, "Archive rejected.");
}

#[test]
fn thread_history_marks_archived_and_inbox_originals_and_scopes_archive_help() {
    let mut head = fyi("head", "one", 3);
    head["priority"] = json!("blocking");
    head["card"] = json!({"kind":"decision","choices":[{"label":"Ship"}]});
    let mut s = State {
        demo: true,
        loaded: true,
        rows: vec![fyi("old", "one", 1), fyi("middle", "one", 2), head],
        ..Default::default()
    };
    s.triage.insert(
        "old".into(),
        json!({"id":"old","source":"message","revision":1,"until":null}),
    );
    s.read.insert(("middle".into(), 1));
    s.select("head".into());
    let mut ui = Runtime::new(s, view, (1080., 760.), Env::default());
    ui.frame(0.);
    let elements = ui.elements();
    let label = |key| {
        elements
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .and_then(|e| e.label.clone())
            .unwrap()
    };
    assert_eq!(label("history-post-old"), "Session update · Archived");
    let inbox = label("history-post-middle");
    assert!(inbox.starts_with("Session update · In inbox"));
    assert!(inbox.contains("status updates in this thread"));
    let tree = serde_json::to_string(&ui.accessibility_json()).unwrap();
    assert!(tree.contains("status updates in this thread"));
    assert!(tree.contains("Archived. Restore it from Archived & snoozed."));
    assert!(ui.presented("history-post-old").is_some());
    assert!(
        ui.presented("history-post-middle").is_some(),
        "all updates remain visible in history"
    );
}

#[test]
fn fyi_aggregation_preserves_actionable_cards_and_qualified_threads() {
    let mut s = State {
        rows: vec![
            fyi("old", r#"["local","thread","one"]"#, 1),
            fyi("new", r#"["local","thread","one"]"#, 2),
            fyi("remote", r#"["remote","thread","one"]"#, 1),
        ],
        ..Default::default()
    };
    for (id, kind, priority) in [
        ("decision", "decision", "info"),
        ("review", "review", "info"),
        ("checklist", "checklist", "info"),
        ("question", "question", "info"),
        ("ack", "fyi", "ack"),
        ("blocking", "fyi", "blocking"),
        ("async", "fyi", "async"),
    ] {
        let mut row = fyi(id, r#"["local","thread","one"]"#, 0);
        row["card"]["kind"] = json!(kind);
        row["priority"] = json!(priority);
        s.rows.push(row);
    }
    assert_eq!(ids(&s).len(), 9);
    assert!(!ids(&s).contains(&"old"));
    s.rows
        .extend([fyi("no-thread-a", "", 0), fyi("no-thread-b", "", 0)]);
    assert_eq!(ids(&s).len(), 11, "missing thread IDs are never grouped");
    let mut unavailable = fyi("unavailable", r#"["local","thread","one"]"#, 0);
    unavailable["queueIndependent"] = json!(true);
    s.rows.push(unavailable);
    assert_eq!(
        ids(&s).len(),
        12,
        "remote review fallback remains independent"
    );
}

#[test]
fn expired_head_does_not_resurrect_older_fyi_and_ties_are_stable() {
    let mut s = State {
        rows: vec![fyi("b", "one", 1), fyi("a", "one", 1)],
        ..Default::default()
    };
    assert_eq!(ids(&s), ["a"]);
    s.rows.reverse();
    assert_eq!(ids(&s), ["a"]);
    s.rows[0]["disposition"] = json!("expired");
    assert!(ids(&s).is_empty());
    s.include_settled = true;
    assert_eq!(ids(&s), ["a"]);
}

#[test]
fn snoozed_fyi_still_suppresses_older_posts() {
    let mut s = State {
        demo: true,
        rows: vec![fyi("new", "one", 2), fyi("old", "one", 1)],
        ..Default::default()
    };
    s.select("new".into());
    s.open_snooze(true);
    s.confirm_snooze(0);
    assert!(ids(&s).is_empty());
    s.hidden = true;
    assert_eq!(ids(&s), ["new"]);
    s.rows.push(fyi("next", "one", 3));
    assert!(ids(&s).is_empty());
    s.hidden = false;
    assert_eq!(ids(&s), ["next"]);
}

#[test]
fn rapid_archives_survive_stale_snapshots_and_reconcile_independently() {
    let rows = vec![
        fyi("first", "a", 3),
        fyi("second", "b", 2),
        fyi("third", "c", 1),
    ];
    let (backend, requests, responses) = Backend::test_channels();
    let mut s = State {
        backend: Some(backend),
        rows: rows.clone(),
        ..Default::default()
    };
    s.select("first".into());
    s.archive_selected();
    assert_eq!(s.selected.as_deref(), Some("second"));
    s.archive_selected();
    assert_eq!(s.selected.as_deref(), Some("third"));
    s.snapshot(json!({"messages":rows,"triage":[]}));
    assert_eq!(ids(&s), ["third"]);
    assert!(s.triage.is_empty(), "pending writes are display-only");
    let writes: Vec<_> = requests
        .try_iter()
        .filter(|(_, req)| req["method"] == "triage")
        .collect();
    assert_eq!(writes.len(), 2);
    for (i, error) in [(1, None), (0, Some("Archive rejected.".into()))] {
        responses
            .send(crate::backend::Response {
                id: writes[i].0,
                partial: false,
                result: None,
                error,
                error_detail: None,
            })
            .unwrap();
    }
    let mut ui = Runtime::new(s, view, (1080., 760.), Env::default());
    ui.update(|s, tx| {
        poll(s, true, tx);
    });
    let s = &ui.state;
    assert_eq!(ids(&s), ["first", "third"]);
    assert_eq!(
        s.selected.as_deref(),
        Some("third"),
        "a failure must not steal selection"
    );
    assert_eq!(s.notice, "Archive rejected.");
}

#[test]
fn reader_archive_and_hidden_restore_use_exact_message_keys_across_refresh() {
    let first = r#"["home","message","first"]"#;
    let second = r#"["home","message","second"]"#;
    // Separate threads keep this restore test independent of status expansion.
    let rows = vec![
        fyi(first, r#"["home","thread","first"]"#, 3),
        fyi(second, r#"["home","thread","second"]"#, 2),
    ];
    let (backend, requests, _responses) = Backend::test_channels();
    let mut s = State {
        backend: Some(backend),
        loaded: true,
        rows: rows.clone(),
        ..Default::default()
    };
    s.select(first.into());
    let mut ui = Runtime::new(s, view, (1080., 760.), Env::default());
    let mut triage = Vec::new();
    for (id, successor) in [(first, Some(second)), (second, None)] {
        ui.frame(0.);
        let (x, y) = ui.find("archive").unwrap();
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.);
        let writes: Vec<_> = requests
            .try_iter()
            .filter(|(_, req)| req["method"] == "triage")
            .collect();
        let item = json!({"id": id, "source": "message", "revision": 1});
        assert_eq!(writes.len(), 1);
        assert_eq!(
            writes[0].1["params"],
            json!({"items": [item], "until": null})
        );
        assert!(ui.presented(&format!("row-{id}")).is_none());
        assert_eq!(ui.state.selected.as_deref(), successor);
        if let Some(next) = successor {
            assert!(ui.presented(&format!("displayed-{next}-1")).is_some());
        }

        ui.update(|s, _| {
            s.apply_live(
                json!({"sourceID": "home", "messages": rows, "triage": triage}),
                true,
            );
        });
        assert_eq!(ids(&ui.state), successor.into_iter().collect::<Vec<_>>());
        assert_eq!(ui.state.selected.as_deref(), successor);

        triage.push(json!({"id": id, "source": "message", "revision": 1, "until": null}));
        ui.update(|s, _| {
            s.finish_triage(&[item], Ok(Value::Null));
            s.apply_live(
                json!({
                    "messages": rows, "triage": triage,
                    "completeMessageSources": ["home"], "completeFormSources": ["home"]
                }),
                false,
            );
        });
        assert_eq!(ids(&ui.state), successor.into_iter().collect::<Vec<_>>());
        assert_eq!(ui.state.selected.as_deref(), successor);
    }
    ui.update(|s, _| s.hidden_view());
    assert_eq!(ids(&ui.state), [first, second]);
    for key in ["g", "b"] {
        ui.frame(0.);
        ui.key(KeyEvent {
            key: Key::Text(key.into()),
            mods: Default::default(),
        });
        ui.frame(0.);
    }
    let writes: Vec<_> = requests
        .try_iter()
        .filter(|(_, req)| req["method"] == "triage")
        .collect();
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0].1["params"],
        json!({
            "items": [{"id": first, "source": "message", "revision": 1}],
            "until": "restore"
        })
    );
    assert_eq!(ids(&ui.state), [second]);
    ui.update(|s, _| {
        s.finish_triage(&array(&writes[0].1["params"]["items"]), Ok(Value::Null));
        s.apply_live(
            json!({
                "messages": rows, "triage": [triage[1]],
                "completeMessageSources": ["home"], "completeFormSources": ["home"]
            }),
            false,
        );
    });
    assert_eq!(ids(&ui.state), [second]);
    ui.update(|s, _| s.hidden_view());
    assert_eq!(ids(&ui.state), [first]);
}

#[test]
fn history_archive_shortcut_only_targets_a_matching_focused_post() {
    let state = State {
        demo: true,
        loaded: true,
        rows: vec![fyi("old", "one", 1), fyi("head", "one", 2)],
        ..Default::default()
    };
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    for key in ["g", "T"] {
        ui.key(KeyEvent {
            key: Key::Text(key.into()),
            mods: Default::default(),
        });
        ui.frame(0.);
    }
    assert_eq!(ui.presented_focus_key(), Some("history-post-old"));
    // A cached history revision must not mutate a different queue revision.
    ui.update(|s, _| s.history[0]["revision"] = json!(2));
    let archive = KeyEvent {
        key: Key::Text("x".into()),
        mods: Default::default(),
    };
    ui.key(archive.clone());
    ui.frame(0.);
    assert!(ui.state.triage.is_empty());
    ui.update(|s, _| s.history[0]["revision"] = json!(1));
    ui.key(archive);
    ui.frame(0.);
    assert!(ids(&ui.state).is_empty());
    assert_eq!(ui.state.selected.as_deref(), None);
    assert_eq!(ui.state.triage.len(), 2);
    for id in ["old", "head"] {
        assert_eq!(ui.state.triage[id]["until"], Value::Null);
    }
}

#[test]
fn queue_archive_shortcut_only_targets_the_focused_message() {
    let mut first = fyi("first", "one", 3);
    let mut second = fyi("second", "one", 2);
    first["queueIndependent"] = json!(true);
    second["queueIndependent"] = json!(true);
    let mut ui = Runtime::new(
        State {
            demo: true,
            loaded: true,
            rows: vec![first, second],
            ..Default::default()
        },
        view,
        (1080., 760.),
        Env::default(),
    );
    for (key, selected) in [("g", Some("first")), ("x", Some("second")), ("x", None)] {
        ui.frame(0.);
        ui.key(KeyEvent {
            key: Key::Text(key.into()),
            mods: Default::default(),
        });
        ui.frame(0.);
        assert_eq!(ui.state.selected.as_deref(), selected);
        if selected == Some("second") {
            assert_eq!(ids(&ui.state), ["second"]);
            assert_eq!(ui.state.triage.len(), 1);
        }
    }
    assert!(ids(&ui.state).is_empty());
}

#[test]
fn archive_selects_the_next_row_on_the_first_frame_then_falls_back_to_previous() {
    let state = State {
        demo: true,
        loaded: true,
        rows: vec![
            fyi("first", "a", 3),
            fyi("middle", "b", 2),
            fyi("last", "c", 1),
        ],
        ..Default::default()
    };
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    for (key, selected) in [
        ("g", Some("first")),
        ("j", Some("middle")),
        ("x", Some("last")),
        ("x", Some("first")),
        ("x", None),
    ] {
        ui.key(KeyEvent {
            key: Key::Text(key.into()),
            mods: Default::default(),
        });
        ui.frame(0.);
        assert_eq!(ui.state.selected.as_deref(), selected);
        if let Some(id) = selected {
            assert_eq!(ui.presented_focus_key(), Some(format!("row-{id}").as_str()));
        }
    }
}

#[test]
fn rendered_fyi_history_does_not_consume_a_receipt_until_its_post_is_displayed() {
    let state = State {
        demo: true,
        loaded: true,
        rows: vec![fyi("old", "one", 1), fyi("head", "one", 2)],
        ..Default::default()
    };
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    assert!(ui.presented("row-head").is_some());
    assert!(ui.presented("row-old").is_none());
    ui.key(KeyEvent {
        key: Key::Text("g".into()),
        mods: Default::default(),
    });
    ui.frame(0.);
    assert!(ui.presented("history-post-old").is_some());
    assert!(
        ui.presented("history-post-head").is_none(),
        "current post is rendered above history once"
    );
    assert!(!ui.state.read.contains(&("old".into(), 1)));
    ui.key(KeyEvent {
        key: Key::Text("x".into()),
        mods: Default::default(),
    });
    ui.frame(0.);
    assert!(ui.presented("row-head").is_none());
    assert!(ui.presented("row-old").is_none());
    assert!(ui.state.selected.is_none());
    ui.update(|s, _| s.rows.push(fyi("next", "one", 3)));
    ui.frame(0.);
    assert!(ui.presented("row-next").is_some());
    ui.key(KeyEvent {
        key: Key::Text("g".into()),
        mods: Default::default(),
    });
    ui.frame(0.);
    let old = ui.presented("history-post-old").unwrap().0;
    let head = ui.presented("history-post-head").unwrap().0;
    assert!(
        head[1] < old[1],
        "the newer history entry must appear above the older one"
    );
}

fn selection_post(host: &str, name: &str, at: i64) -> Value {
    let id = json!([host, "message", name]).to_string();
    let thread = json!([host, "thread", "shared"]).to_string();
    let mut row = fyi(&id, &thread, at);
    // Keep distinct selectable cards on the same thread.
    row["queueIndependent"] = json!(true);
    row
}

fn saved_selection(path: &std::path::Path) -> State {
    let mut state = State::default();
    state.load_selection(Some(cache::PrivateCache::at(path.to_owned())));
    state
}

#[test]
fn selection_cache_round_trips_the_exact_row_from_a_real_queue_click() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private/selection.json");
    let other = selection_post("local", "newer-same-thread", 2);
    let selected = selection_post("local", "selected", 1);
    let id = field(&selected, "messageID");
    let snapshot = json!({"messages":[other, selected],"forms":[],"triage":[]});
    let mut state = saved_selection(&path);
    state.demo = true;
    state.snapshot(snapshot.clone());
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    assert!(
        ui.state.selected.is_none(),
        "fresh cache leaves selection empty"
    );

    let (x, y) = ui.find(&format!("row-{id}")).unwrap();
    ui.pointer_down(x, y);
    ui.pointer_up(x, y);
    ui.frame(0.);
    assert_eq!(ui.state.selected.as_deref(), Some(id));

    let mut relaunched = saved_selection(&path);
    relaunched.restore_queue(cache::SavedQueue {
        at: Local::now(),
        snapshot,
    });
    assert!(relaunched.showing_saved);
    assert_eq!(relaunched.selected.as_deref(), Some(id));
    assert!(relaunched.compact_reader);
    assert!(!relaunched.selection_fallback);
}

#[test]
fn cold_selection_waits_for_exact_card_and_respects_user_choice_on_incomplete_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private/selection.json");
    let selected = selection_post("remote", "selected", 1);
    let other = selection_post("remote", "same-thread", 2);
    let local = selection_post("local", "local", 3);
    let id = field(&selected, "messageID");
    let local_id = field(&local, "messageID");
    let other_id = field(&other, "messageID");
    let mut state = saved_selection(&path);
    state.snapshot(json!({"messages":[selected]}));
    state.select(id.into());

    for user_selects in [false, true] {
        let mut relaunched = saved_selection(&path);
        relaunched.apply_live(
            json!({"sourceID":"local","messages":[local],"triage":[]}),
            true,
        );
        assert!(relaunched.selected.is_none());
        relaunched.apply_live(
            json!({"messages":[local,other],"triage":[],"completeMessageSources":["local"]}),
            false,
        );
        assert_eq!(relaunched.selected.as_deref(), Some(local_id));
        assert!(relaunched.selection_fallback);
        if user_selects {
            // Clicking the already-highlighted fallback also claims it.
            relaunched.select(local_id.into());
            assert!(!relaunched.selection_fallback);
        }
        relaunched.apply_live(
            json!({"sourceID":"remote","messages":[other,selected],"triage":[]}),
            true,
        );
        assert_eq!(
            relaunched.selected.as_deref(),
            Some(if user_selects { local_id } else { id })
        );
        assert!(!relaunched.selection_fallback);
        assert_eq!(
            relaunched
                .rows
                .iter()
                .filter(|row| row["id"] == other_id)
                .count(),
            1
        );
    }
    assert_eq!(
        saved_selection(&path).restore_selection.unwrap().id,
        local_id
    );
}

#[test]
fn selection_cache_fallback_obeys_filters_and_only_marks_read_after_explicit_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private/selection.json");
    let selected = selection_post("local", "selected", 4);
    let hidden = selection_post("local", "hidden", 3);
    let mut settled = selection_post("local", "settled", 2);
    settled["disposition"] = json!("answered");
    let fallback = selection_post("local", "fallback", 1);
    let id = field(&selected, "messageID");
    let fallback_id = field(&fallback, "messageID");
    let mut state = saved_selection(&path);
    state.snapshot(json!({"messages":[selected]}));
    state.select(id.into());
    let triage = json!([{"id":hidden["messageID"], "revision":1, "until":null}]);

    for missing in [false, true] {
        let mut relaunched = saved_selection(&path);
        if missing {
            relaunched.restore_queue(cache::SavedQueue {
                at: Local::now(),
                snapshot: json!({"messages":[selected, fallback],"triage":[]}),
            });
            assert_eq!(relaunched.selected.as_deref(), Some(id));
        }
        let mut messages = vec![hidden.clone(), settled.clone(), fallback.clone()];
        let mut triage = triage.clone();
        if !missing {
            messages.push(selected.clone());
            triage
                .as_array_mut()
                .unwrap()
                .push(json!({"id":id, "revision":1, "until":null}));
        }
        let (backend, requests, _responses) = Backend::test_channels();
        relaunched.backend = Some(backend);
        relaunched.apply_live(
            json!({"messages":messages,"triage":triage,"completeMessageSources":["local"]}),
            false,
        );
        assert!(relaunched.restore_selection.is_none());
        assert_eq!(relaunched.selected.as_deref(), Some(fallback_id));
        let mut ui = Runtime::new(relaunched, view, (1080., 760.), Env::default());
        ui.set_live_visible(true);
        ui.frame(0.);
        ui.frame(0.);
        assert!(ui.state.read.is_empty());
        assert!(!requests.try_iter().any(|(_, r)| r["method"] == "markRead"));
        assert_eq!(saved_selection(&path).restore_selection.unwrap().id, id);

        if missing {
            // Once absence is authoritative, a later refresh must not jump the
            // reader away from the fallback, even if a stale row reappears.
            ui.update(|s, _| {
                s.apply_live(
                    json!({"sourceID":"local","messages":[selected, fallback],"triage":[]}),
                    true,
                )
            });
            assert_eq!(ui.state.selected.as_deref(), Some(fallback_id));
            let (x, y) = ui.find(&format!("row-{fallback_id}")).unwrap();
            ui.pointer_down(x, y);
            ui.pointer_up(x, y);
            ui.frame(0.);
            ui.frame(0.);
            let (_, request) = requests
                .try_iter()
                .find(|(_, r)| r["method"] == "markRead")
                .unwrap();
            assert_eq!(request["params"]["items"][0]["id"], fallback_id);
        }
    }
}

#[test]
fn archived_arrival_anchors_project_across_refresh() {
    let post = |id, name, at| {
        let mut row = message(id, name, "info", at);
        row["messageID"] = json!(id);
        row
    };
    let mut rows = vec![
        post("a12", "A", 12),
        post("b11", "B", 11),
        post("a09", "A", 9),
    ];
    let mut s = State {
        demo: true,
        ..Default::default()
    };
    s.snapshot(json!({"messages":rows}));
    s.select("a12".into());
    s.archive_selected();
    assert_eq!(ids(&s), ["a09", "b11"]);
    let archived = json!([{"id":"a12","revision":1,"until":null,"updatedAt":20}]);
    rows.reverse();
    s.snapshot(json!({"messages":rows,"triage":archived}));
    assert_eq!(ids(&s), ["a09", "b11"]);
    assert_eq!(s.selected.as_deref(), Some("a09"));
    rows.push(post("b13", "B", 13));
    s.snapshot(json!({"messages":rows,"triage":archived}));
    assert_eq!(ids(&s), ["b13", "b11", "a09"]);
    assert_eq!(s.selected.as_deref(), Some("a09"));
    s.archive_selected();
    assert_eq!(s.selected.as_deref(), Some("b11"));
}

#[test]
fn archived_activity_is_source_scoped_and_ties_are_stable() {
    let mut s = State {
        rows: vec![
            message("old", "A", "info", 1),
            message("other", "B", "info", 3),
            message("remote", "A", "info", 2),
            message("archived", "A", "info", 3),
        ],
        ..Default::default()
    };
    for row in &mut s.rows[2..] {
        row["sourceID"] = json!("remote");
    }
    s.triage
        .insert("archived".into(), json!({"revision":1,"until":null}));
    assert_eq!(ids(&s), ["other", "remote", "old"]);
    s.rows.reverse();
    assert_eq!(ids(&s), ["other", "remote", "old"]);
    s.rows[0]["createdAt"] = json!(4);
    assert_eq!(ids(&s), ["remote", "other", "old"]);
    s.hidden = true;
    assert_eq!(ids(&s), ["archived"]);
}

#[test]
fn archive_keeps_scrolled_row_slot_and_keyboard_focus_after_reload() {
    let mut rows: Vec<_> = (0..32)
        .map(|i| {
            let id = format!("p{i}");
            let mut row = fyi(&id, &id, 100 - i);
            row["projectLabel"] = json!(id);
            row
        })
        .collect();
    let mut next = fyi("older", "older", 1);
    next["projectLabel"] = json!("p14");
    rows.push(next);
    let mut ui = Runtime::new(
        State {
            demo: true,
            loaded: true,
            rows: rows.clone(),
            ..Default::default()
        },
        view,
        (1080., 640.),
        Env::default(),
    );
    ui.frame(0.);
    let press = |ui: &mut Runtime<State>, key: &str| {
        ui.key(KeyEvent {
            key: Key::Text(key.into()),
            mods: Default::default(),
        });
        ui.frame(0.);
        ui.frame(0.5);
    };
    press(&mut ui, "g");
    for _ in 0..14 {
        press(&mut ui, "j");
    }
    let offset = ui.scroll_offset_f64("queue-scroll").unwrap().1;
    assert!(offset > 0.);
    let y = ui.presented("row-p14").unwrap().0[1];
    press(&mut ui, "x");
    rows.reverse();
    ui.update(|s, _| {
        s.snapshot(json!({"messages":rows,"triage":[{"id":"p14","revision":1,"until":null}]}))
    });
    for dt in [0., 0.1, 0.5] {
        ui.frame(dt);
        assert_eq!(ui.presented_focus_key(), Some("row-older"));
        assert!((ui.scroll_offset_f64("queue-scroll").unwrap().1 - offset).abs() < 1.);
        assert!((ui.presented("row-older").unwrap().0[1] - y).abs() < 1.);
    }
}

#[test]
fn pending_archive_survives_partial_then_authoritative_project_refresh() {
    let a = r#"["local","message","new"]"#;
    let b = r#"["local","message","older"]"#;
    let c = r#"["remote","message","other"]"#;
    let mut other = fyi(c, "c", 11);
    other["projectLabel"] = json!("Beta");
    let local = vec![fyi(a, "a", 12), fyi(b, "b", 9)];
    let (backend, _requests, _responses) = Backend::test_channels();
    let mut s = State {
        backend: Some(backend),
        ..Default::default()
    };
    s.snapshot(json!({"messages":[local[0],local[1],other]}));
    s.select(a.into());
    s.archive_selected();
    s.apply_live(
        json!({"sourceID":"local","messages":local,"triage":[]}),
        true,
    );
    assert_eq!(ids(&s), [b, c]);
    let items = vec![s.pending_triage[a].clone()];
    s.finish_triage(&items, Ok(Value::Null));
    s.apply_live(json!({"completeMessageSources":["local","remote"],"messages":[other,local[1],local[0]],"triage":items}),false);
    assert_eq!(ids(&s), [b, c]);
    assert_eq!(s.selected.as_deref(), Some(b));
}
