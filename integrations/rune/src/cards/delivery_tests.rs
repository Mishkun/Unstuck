use super::*;
use crate::backend::{Backend, Response};
use rune::{Env, Runtime};

#[test]
fn admitting_an_optimistic_reply_keeps_older_history_in_place() {
    let mut state = State::default();
    crate::ui::fixture_timeline(&mut state);
    let reply = state
        .history
        .iter_mut()
        .find(|row| row["activity"]["type"] == "reply")
        .unwrap();
    reply["activity"]["reply"]["status"] = json!("sending");
    reply["activity"]["reply"]["id"] = json!("local:stable");
    reply["activity"]["reply"]["requestID"] = json!("stable");
    let mut ui = Runtime::new(state, crate::ui::view, (1080., 760.), Env::default());
    ui.frame(0.);
    let receipt = ui.presented("reply-receipt-draft-stable").unwrap().0;
    let older = ui.presented("history-post-draft").unwrap().0;
    assert_eq!(receipt[3], 18.);
    ui.update(|s, _| {
        let reply = s
            .history
            .iter_mut()
            .find(|row| row["activity"]["type"] == "reply")
            .unwrap();
        reply["activity"]["reply"]["id"] = json!("server-stable");
        reply["activity"]["reply"]["status"] = json!("admitted");
    });
    ui.frame(0.);
    assert_eq!(
        ui.presented("reply-receipt-draft-stable").unwrap().0,
        receipt
    );
    assert_eq!(ui.presented("history-post-draft").unwrap().0, older);
}

fn tap(ui: &mut Runtime<State>, key: &str) {
    let (x, y) = ui.find(key).expect(key);
    ui.pointer_down(x, y);
    ui.pointer_up(x, y);
    ui.frame(0.);
}

#[test]
fn send_clears_the_draft_in_the_input_frame_and_preserves_delivery_recovery() {
    for (followup, outcome) in [
        (false, "not_started"),
        (true, "not_started"),
        (false, "unknown"),
        (true, "undeliverable"),
        (true, "admitted"),
    ] {
        let mut state = State::default();
        crate::ui::fixture(&mut state);
        let target = state.selected.clone().unwrap();
        let (backend, requests, _responses) = Backend::test_channels();
        state.test_history_backend(backend);
        state.demo = false;
        let editor = entry(&mut state, &target);
        editor.followup = followup;
        editor.choice = (!followup).then(|| "Deploy build 184".into());
        composer::restore(
            editor,
            &json!({
                "text":"  Проверка \u{fffc}\nKeeping this whitespace.  ",
                "images":[{"id":"image","name":"attachment.png","mime":"image/png","data":"aGVsbG8="}]
            }),
        );
        let mut original = draft(editor);
        let request_id = original["requestID"].clone();
        let mut ui = Runtime::new(state, crate::ui::view, (1080., 760.), Env::default());
        ui.frame(0.);
        if followup {
            ui.update(|_, tx| tx.focus(format!("reply-{target}"), false));
            ui.frame(0.);
            ui.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods {
                    cmd: true,
                    ..Default::default()
                },
            });
            ui.frame(0.);
        } else {
            tap(&mut ui, "card-primary");
        }
        let editor = &ui.state.cards.entries[&target];
        assert!(editor.text.text.is_empty());
        assert_eq!(composer::count(editor), 0);
        assert!(editor.choice.is_none());
        let (rpc, request) = requests
            .try_iter()
            .find(|(_, request)| request["method"] == "reply")
            .unwrap();
        assert_eq!(request["params"]["draft"], original);
        assert_eq!(
            ui.state.cards.submitted[0]["activity"]["reply"]["status"],
            "sending"
        );
        ui.update(|s, _| send(s));
        assert!(requests
            .try_iter()
            .all(|(_, request)| request["method"] != "reply"));

        if outcome == "admitted" {
            let delivered_at = 1_767_268_320_000_i64;
            ui.update(|s, _| {
                received(
                    s,
                    rpc,
                    "reply",
                    Ok(json!({
                        "id":"sent-reply", "status":"admitted", "deliveredAt":delivered_at
                    })),
                )
            });
            ui.frame(0.);
            let time = chrono::DateTime::from_timestamp_millis(delivered_at)
                .unwrap()
                .with_timezone(&chrono::Local)
                .format("%H:%M");
            let receipt = format!("Delivered · {time}");
            assert!(ui
                .elements()
                .iter()
                .any(|e| e.text.as_deref() == Some(receipt.as_str())));
            assert!(ui.state.cards.entries[&target].text.text.is_empty());
        } else {
            ui.update(|s, _| match outcome {
                "undeliverable" => received(s, rpc, "reply", Ok(json!({"status":"undeliverable"}))),
                _ => received_failure(s, rpc, "reply", "Bridge disconnected".into(), outcome),
            });
            let editor = &ui.state.cards.entries[&target];
            if outcome != "unknown" {
                assert!(can_send(ui.state.selected_row().unwrap(), editor));
                assert_ne!(editor.request_id, request_id);
                original["requestID"] = json!(editor.request_id);
            } else {
                assert!(editor.uncertain_send);
                assert!(!can_send(ui.state.selected_row().unwrap(), editor));
            }
            assert_eq!(draft(editor), original);
            if outcome != "unknown" {
                ui.update(|s, _| send(s));
                let retry = requests
                    .try_iter()
                    .filter(|(_, req)| req["method"] == "reply")
                    .collect::<Vec<_>>();
                assert_eq!(retry.len(), 1);
                assert_eq!(retry[0].1["params"]["draft"], original);
            } else {
                ui.update(|s, _| send(s));
                assert!(requests
                    .try_iter()
                    .all(|(_, request)| request["method"] != "reply"));
            }
        }
    }
}

#[test]
fn pending_answers_stay_locked_and_not_started_attempts_keep_an_open_draft() {
    let mut pending = State::default();
    crate::ui::fixture_sending(&mut pending);
    let original = pending.cards.submitted[0]["activity"]["reply"].clone();
    received(&mut pending, 1, "reply", Ok(json!({"status":"pending"})));
    let editor = &pending.cards.entries["release"];
    assert!(!can_send(pending.selected_row().unwrap(), editor));
    assert_eq!(draft(editor)["text"], original["text"]);
    assert_eq!(draft(editor)["choice"], original["choice"]);
    assert_eq!(draft(editor)["requestID"], original["requestID"]);

    let mut not_started = State::default();
    crate::ui::fixture_sending(&mut not_started);
    let original = not_started.cards.submitted[0]["activity"]["reply"].clone();
    received_failure(
        &mut not_started,
        1,
        "reply",
        "Bridge was offline.".into(),
        "not_started",
    );
    let editor = &not_started.cards.entries["release"];
    assert!(can_send(not_started.selected_row().unwrap(), editor));
    let restored = draft(editor);
    assert_ne!(restored["requestID"], original["requestID"]);
    assert_eq!(restored["choice"], original["choice"]);
    assert_eq!(restored["text"], original["text"]);
}

#[test]
fn a_failed_older_attempt_cannot_reopen_an_admitted_answer() {
    let mut state = State::default();
    crate::ui::fixture_send_failed(&mut state);
    let mut stale = state.selected_row().unwrap().clone();
    let editor = &state.cards.entries["release"];
    stale["activity"] = json!({"type":"reply","reply":{
        "id":"old-failed-answer","requestID":editor.request_id,
        "kind":"answer","revision":stale["revision"],"status":"undeliverable"
    }});
    state.rows[0]["disposition"] = json!("answered");
    state.rows[0]["replyPreview"] = json!([{"id":"new-admitted-answer","kind":"answer",
        "revision":stale["revision"],"status":"admitted"}]);
    checked_reply_delivery(
        &mut state,
        str_at(&stale, "threadID"),
        Some(&[stale.clone()]),
    );
    assert_eq!(state.rows[0]["disposition"], "answered");
    assert!(!can_send(
        state.selected_row().unwrap(),
        &state.cards.entries["release"]
    ));
}

#[test]
fn checklist_check_again_reconciles_the_original_send_from_history() {
    let mut state = State::default();
    crate::ui::fixture_checklist_send(&mut state, "progress-before");
    let row = state.selected_row().unwrap().clone();
    let (backend, requests, _) = Backend::test_channels();
    state.test_history_backend(backend);
    state.demo = false;
    send(&mut state);
    let (id, request) = requests.try_recv().unwrap();
    let request_id = request["params"]["requestID"].clone();
    received_failure(
        &mut state,
        id,
        "checklist.send",
        "Connection lost.".into(),
        "unknown",
    );
    let mut ui = Runtime::new(state, crate::ui::view, (1000., 700.), Env::default());
    ui.frame(0.);
    assert!(ui
        .elements()
        .iter()
        .any(|e| e.text.as_deref() == Some("May not have arrived.")));
    tap(&mut ui, "checklist-recovery-link");
    let issued: Vec<_> = requests.try_iter().collect();
    assert!(issued.iter().any(|(_, req)| req["method"] == "history"));
    assert!(issued
        .iter()
        .all(|(_, req)| req["method"] != "checklist.send"));
    let text = str_at(&request["params"], "text");
    let editor = &ui.state.cards.entries["verify"];
    assert_eq!(editor.text.text, text);
    let reply = json!({
        "messageID": row["messageID"], "threadID": row["threadID"], "revision": row["revision"],
        "activity":{"type":"reply","reply":{
            "id":"progress","requestID":request_id,"revision":row["revision"],"kind":"followup",
            "status":"admitted","text":checklist::summary(editor, checklist::Intent::Progress, text),
            "at":row["createdAt"]
        }}
    });
    ui.update(|s, _| checked_reply_delivery(s, str_at(&row, "threadID"), Some(&[reply])));
    ui.frame(1.);
    let editor = &ui.state.cards.entries["verify"];
    assert!(!editor.uncertain);
    assert!(editor.text.text.is_empty());
    assert!(!can_send(ui.state.selected_row().unwrap(), editor));
    assert_eq!(ui.state.selected_row().unwrap()["disposition"], "open");
    assert!(ui.presented("checklist-recovery-link").is_none());
}

#[test]
fn check_delivery_reads_history_without_resending_and_restores_a_confirmed_failure() {
    for width in [400., 560., 1080.] {
        let mut state = State::default();
        crate::ui::fixture_send_failed(&mut state);
        let selected = state.selected.clone().unwrap();
        let original_id = entry(&mut state, &selected).request_id.clone();
        let row = state.selected_row().unwrap().clone();
        let (backend, requests, responses) = Backend::test_channels();
        state.test_history_backend(backend);
        state.demo = false;
        let mut ui = Runtime::new(state, crate::ui::view, (width, 800.), Env::default());
        ui.frame(0.);
        let annotate = ui.presented("card-annotate").unwrap().0;
        assert!(ui
            .elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Delivery unconfirmed") && !e.text_cut));
        assert!(!can_send(&row, &ui.state.cards.entries[&selected]));
        ui.update(|s, _| send(s));
        assert!(requests.try_recv().is_err());
        for (status, request_id) in [
            ("admitted", "another-client-request"),
            ("pending", original_id.as_str()),
            ("undeliverable", original_id.as_str()),
        ] {
            tap(&mut ui, "card-inspect");
            let issued: Vec<_> = requests.try_iter().collect();
            let (id, _) = issued
                .iter()
                .rev()
                .find(|(_, req)| {
                    req["method"] == "history" && req["params"]["threadID"] == row["threadID"]
                })
                .unwrap();
            assert!(issued.iter().all(|(_, req)| req["method"] != "reply"));
            assert!(ui.state.cards.entries[&selected].checking_delivery);
            assert_eq!(ui.presented("card-annotate").unwrap().0, annotate);
            assert!(!can_send(&row, &ui.state.cards.entries[&selected]));
            responses.send(Response {
                    id: *id,
                partial: false,
                result: Some(json!([{
                    "messageID": row["messageID"], "threadID": row["threadID"], "revision": row["revision"],
                    "createdAt": row["createdAt"], "priority": row["priority"], "card": row["card"],
                    "disposition": if status == "undeliverable" { "open" } else { "answered" },
                    "activity": {"type": "reply", "reply": {
                            "id": "known-reply", "kind": "answer", "requestID": request_id,
                        "text": "Use the tested build after checking the deployment window.",
                        "revision": row["revision"], "status": status, "at": row["createdAt"]
                    }}
                }])),
                error: None,
                error_detail: None,
            }).unwrap();
            ui.update(|s, tx| {
                crate::ui::poll(s, true, tx);
            });
            ui.frame(0.);
            assert_eq!(
                ui.state.cards.entries[&selected].checking_delivery,
                status == "undeliverable"
            );
        }
        let issued: Vec<_> = requests.try_iter().collect();
        assert!(issued
            .iter()
            .all(|(_, req)| req["method"] != "reply" && req["method"] != "draft.save"));
        let id = issued
            .iter()
            .find(|(_, req)| req["method"] == "draft.get")
            .unwrap()
            .0;
        responses.send(Response {
            id, partial:false, error:None, error_detail:None,
            result:Some(json!({"requestID":"server-restored", "kind":"answer",
                "choice":"Deploy build 184", "text":"Use the tested build after checking the deployment window."})),
        }).unwrap();
        ui.update(|s, tx| {
            crate::ui::poll(s, true, tx);
        });
        ui.frame(0.);
        let editor = &ui.state.cards.entries[&selected];
        assert!(!editor.followup && !editor.uncertain);
        assert!(can_send(ui.state.selected_row().unwrap(), editor));
        assert_eq!(editor.choice.as_deref(), Some("Deploy build 184"));
        assert!(editor.text.text.contains("Use the tested build"));
        assert_ne!(editor.request_id, original_id);
        let saved: Vec<_> = requests.try_iter().collect();
        assert!(saved
            .iter()
            .all(|(_, req)| req["method"] != "reply" && req["method"] != "draft.save"));
        tap(&mut ui, "card-primary");
        let replies: Vec<_> = requests
            .try_iter()
            .filter(|(_, req)| req["method"] == "reply")
            .collect();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].1["params"]["draft"]["kind"], "answer");
        assert_eq!(
            replies[0].1["params"]["draft"]["choice"],
            "Deploy build 184"
        );
        assert_eq!(
            replies[0].1["params"]["draft"]["requestID"],
            "server-restored"
        );
    }
}

#[test]
fn failure_fixture_has_a_restored_draft_and_the_same_receipt_height_as_delivery() {
    let mut failed = State::default();
    crate::ui::fixture_reply_not_delivered(&mut failed);
    let mut failed = Runtime::new(failed, crate::ui::view, (1080., 760.), Env::default());
    failed.frame(0.);
    assert!(
        failed
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("card-primary")
                && el.label.as_deref() == Some("Send"))
    );
    assert!(failed.presented("row-release").is_some());
    assert_eq!(
        failed.state.cards.entries["release"].choice.as_deref(),
        Some("Deploy build 184")
    );
    let failed_height = failed
        .elements()
        .iter()
        .find(|el| el.text.as_deref() == Some("Reply not delivered"))
        .unwrap()
        .rect[3];
    let mut delivered = State::default();
    crate::ui::fixture_timeline(&mut delivered);
    let mut delivered = Runtime::new(delivered, crate::ui::view, (1080., 760.), Env::default());
    delivered.frame(0.);
    let delivered_height = delivered
        .elements()
        .iter()
        .find(|el| {
            el.text
                .as_deref()
                .is_some_and(|text| text.starts_with("Delivered · "))
        })
        .unwrap()
        .rect[3];
    assert_eq!(failed_height, delivered_height);
}
