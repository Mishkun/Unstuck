use super::*;

#[test]
fn delayed_checklist_bridge_keeps_steps_and_send_interactive() {
    let mut s = State::default();
    crate::ui::fixture_checklist(&mut s);
    let id = s.selected.clone().unwrap();
    let (backend, requests, _responses) = crate::backend::Backend::test_channels();
    s.test_history_backend(backend);
    s.demo = false;
    let mut ui = rune::Runtime::new(s, crate::ui::view, (1080., 800.), rune::Env::default());
    ui.frame(0.);
    let requests = || {
        requests.try_iter().filter(|(_, request)| {
            request["method"]
                .as_str()
                .unwrap()
                .starts_with("checklist.")
        })
    };
    let click = |ui: &mut rune::Runtime<State>, key| {
        let (x, y) = ui.find(key).expect(key);
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(1. / 60.);
    };
    let positions = |ui: &rune::Runtime<State>| {
        ["step-toggle-local", "step-toggle-remote", "card-primary"]
            .map(|key| ui.presented(key).unwrap().0)
    };
    let idle = positions(&ui);
    click(&mut ui, "step-toggle-local");
    let (first, request) = requests().next().unwrap();
    assert_eq!(request["method"], "checklist.set");
    let editor = &ui.state.cards.entries[&id];
    assert!(!checklist_writes::needs_save(editor, &editor.steps[0]));
    assert!(can_send(ui.state.selected_row().unwrap(), editor));
    assert_eq!(positions(&ui), idle);
    // Keep the first bridge receipt outstanding while clicking the next step and Send.
    let second_key = format!("step-toggle-{}", ui.state.cards.entries[&id].steps[1].id);
    click(&mut ui, &second_key);
    assert_eq!(ui.state.cards.entries[&id].steps[1].state, "done");
    assert_eq!(positions(&ui), idle);
    click(&mut ui, "card-primary");
    assert!(ui.state.cards.entries[&id].busy);
    assert!(
        requests().next().is_none(),
        "Send must wait for the private writes"
    );
    received(
        &mut ui.state,
        first,
        "checklist.set",
        Ok(json!({"steps":[{"id":"local","state":"done"}]})),
    );
    let (second, request) = requests().next().unwrap();
    assert_eq!(request["method"], "checklist.set");
    received(
        &mut ui.state,
        second,
        "checklist.set",
        Ok(json!({"steps":[{"id":request["params"]["stepID"],"state":"done"}]})),
    );
    assert_eq!(requests().next().unwrap().1["method"], "checklist.send");
}

#[test]
fn delayed_checklist_final_waits_for_latest_intent_after_switching_selection() {
    let mut s = State::default();
    crate::ui::fixture_checklist_ready(&mut s);
    let id = s.selected.clone().unwrap();
    let (backend, requests, _) = crate::backend::Backend::test_channels();
    s.test_history_backend(backend);
    s.demo = false;
    entry(&mut s, &id).text = TextEdit::default();
    let step = entry(&mut s, &id).steps[0].id.clone();
    set_step(&mut s, &id, 0, "open");
    let (first, _) = requests.try_recv().unwrap();
    set_step(&mut s, &id, 0, "done");
    set_step(&mut s, &id, 0, "open");
    set_step(&mut s, &id, 0, "unable");
    assert!(can_send(s.selected_row().unwrap(), &s.cards.entries[&id]));
    send(&mut s);
    assert!(s.cards.entries[&id].busy);
    s.selected = Some("release".into());
    received(
        &mut s,
        first,
        "checklist.set",
        Ok(
            json!({"steps":[{"id":step,"state":"open","note":"Keyboard and focus verified locally."}]}),
        ),
    );
    assert_eq!(s.cards.entries[&id].steps[0].state, "unable");
    let (last, request) = requests.try_recv().unwrap();
    assert_eq!(request["params"]["messageID"], id);
    assert_eq!(request["params"]["stepID"], step);
    assert_eq!(request["params"]["patch"], json!({"state":"unable"}));
    assert!(requests.try_recv().is_err());
    received(
        &mut s,
        last,
        "checklist.set",
        Ok(json!({"steps":[{"id":step,"state":"unable"}]})),
    );
    let (_, finish) = requests.try_recv().unwrap();
    assert_eq!(finish["method"], "checklist.send");
    assert_eq!(finish["params"]["messageID"], id);
    assert_eq!(finish["params"]["expect"], "final");
    assert_eq!(s.selected.as_deref(), Some("release"));
}

#[test]
fn failure_cancels_waiting_checklist_send_without_forgetting_clicks_or_drafts() {
    for (outcome, saved_state) in [("not_started", "open"), ("unknown", "done")] {
        let mut s = State::default();
        crate::ui::fixture_checklist(&mut s);
        let id = s.selected.clone().unwrap();
        let (backend, requests, _) = crate::backend::Backend::test_channels();
        s.test_history_backend(backend);
        s.demo = false;
        entry(&mut s, &id).text = edit("Keep this update");
        let (first_id, second_id) = {
            let e = entry(&mut s, &id);
            (e.steps[0].id.clone(), e.steps[1].id.clone())
        };
        set_step(&mut s, &id, 0, "done");
        set_step(&mut s, &id, 1, "unable");
        let (first, _) = requests.try_recv().unwrap();
        send(&mut s);
        received_failure(
            &mut s,
            first,
            "checklist.set",
            "Step failed.".into(),
            outcome,
        );
        let e = &s.cards.entries[&id];
        assert!(e.status.contains("Your message was not sent."));
        assert_eq!(e.text.text, "Keep this update");
        assert_eq!(e.steps[1].state, "unable");
        assert!(!e.busy);
        assert!(requests.try_recv().is_err());
        assert!(!can_send(s.selected_row().unwrap(), e));
        if outcome == "unknown" {
            keyboard::action(&mut s, "retry-steps");
            let (read, _) = requests
                .try_iter()
                .find(|(_, request)| request["method"] == "checklist.get")
                .unwrap();
            received(
                &mut s,
                read,
                "checklist.get",
                Ok(json!({"steps":[
                    {"id":first_id,"state":saved_state},{"id":second_id,"state":"open"}
                ]})),
            );
            assert!(!entry(&mut s, &id).uncertain);
            assert!(requests.try_recv().is_err());
        }
        keyboard::action(&mut s, "retry-steps");
        let (retry, request) = requests.try_recv().unwrap();
        if outcome == "not_started" {
            assert_eq!(request["params"]["stepID"], first_id);
            received(
                &mut s,
                retry,
                "checklist.set",
                Ok(json!({"steps":[{"id":first_id,"state":"done"}]})),
            );
        } else {
            assert_eq!(request["params"]["stepID"], second_id);
            received(
                &mut s,
                retry,
                "checklist.set",
                Ok(json!({"steps":[{"id":second_id,"state":"unable"}]})),
            );
            assert!(
                requests.try_recv().is_err(),
                "retrying a save must not resend"
            );
        }
    }
}

#[test]
fn stale_checklist_read_and_save_cannot_replace_newer_local_note() {
    let mut s = State::default();
    crate::ui::fixture_checklist(&mut s);
    let id = s.selected.clone().unwrap();
    let (backend, requests, _) = crate::backend::Backend::test_channels();
    s.test_history_backend(backend);
    s.demo = false;
    refresh_checklist(&mut s);
    let (read, _) = requests.try_recv().unwrap();
    let step = &mut entry(&mut s, &id).steps[0];
    let step_id = step.id.clone();
    step.note = edit("Saved snapshot");
    step.dirty = true;
    save_step(&mut s, &id, 0);
    let (save, _) = requests.try_recv().unwrap();
    entry(&mut s, &id).steps[0].note = edit("New unsaved draft");
    received(
        &mut s,
        save,
        "checklist.set",
        Ok(json!({"steps":[
            {"id":step_id,"state":"open","note":"Saved snapshot"}
        ]})),
    );
    received(
        &mut s,
        read,
        "checklist.get",
        Ok(json!({"steps":[{"id":step_id,"state":"open"}]})),
    );
    assert_eq!(s.cards.entries[&id].steps[0].note.text, "New unsaved draft");
    assert!(can_send(s.selected_row().unwrap(), &s.cards.entries[&id]));
    refresh_checklist(&mut s);
    let (read, _) = requests.try_recv().unwrap();
    received(
        &mut s,
        read,
        "checklist.get",
        Ok(json!({"steps":[{"id":step_id,"state":"done","note":"Remote note"}]})),
    );
    let e = &s.cards.entries[&id];
    assert_eq!(e.steps[0].state, "done");
    assert_eq!(e.steps[0].note.text, "New unsaved draft");
    save_step(&mut s, &id, 0);
    assert_eq!(
        requests.try_recv().unwrap().1["params"]["patch"],
        json!({"note":"New unsaved draft"})
    );
}

#[test]
fn checklist_revision_change_requires_review_before_retrying_queued_writes() {
    let mut s = State::default();
    crate::ui::fixture_checklist(&mut s);
    let id = s.selected.clone().unwrap();
    let (backend, requests, _) = crate::backend::Backend::test_channels();
    s.test_history_backend(backend);
    s.demo = false;
    set_step(&mut s, &id, 0, "done");
    let (first, _) = requests.try_recv().unwrap();
    set_step(&mut s, &id, 1, "unable");
    send(&mut s);
    let row = s.rows.iter_mut().find(|row| row["id"] == id).unwrap();
    let revision = revision(row) + 1;
    row["revision"] = json!(revision);
    received(
        &mut s,
        first,
        "checklist.set",
        Ok(json!({"steps":[{"id":"local","state":"done"}]})),
    );
    assert!(entry(&mut s, &id)
        .status
        .contains("Your message was not sent."));
    keyboard::action(&mut s, "retry-steps");
    assert!(requests.try_recv().is_err());
    keyboard::action(&mut s, "=");
    let (read, request) = requests.try_recv().unwrap();
    assert_eq!(request["method"], "checklist.get");
    received(
        &mut s,
        read,
        "checklist.get",
        Ok(json!({"revision":revision,"steps":[
            {"id":"remote","label":"Revised remote step","state":"open"},
            {"id":"local","label":"Local step","state":"done"}
        ]})),
    );
    let e = &s.cards.entries[&id];
    assert_eq!(e.steps[0].state, "unable");
    assert_eq!(e.steps[0].label, "Revised remote step");
    assert!(requests.try_recv().is_err());
    keyboard::action(&mut s, "retry-steps");
    let (_, request) = requests.try_recv().unwrap();
    assert_eq!(request["method"], "checklist.set");
    assert_eq!(request["params"]["expectedRevision"], revision);
    assert_eq!(request["params"]["stepID"], "remote");
}

#[test]
fn checklist_loads_progress_and_cross_client_followup_draft_without_hiding_rows() {
    for progress_first in [false, true] {
        let mut s = State::default();
        crate::ui::fixture_checklist(&mut s);
        let id = s.selected.clone().unwrap();
        s.cards.entries.remove(&id);
        let (backend, requests, _responses) = crate::backend::Backend::test_channels();
        s.test_history_backend(backend);
        s.demo = false;
        select(&mut s);
        let (draft_rpc, draft_request) = requests.try_recv().unwrap();
        let (steps_rpc, steps_request) = requests.try_recv().unwrap();
        assert_eq!(draft_request["method"], "draft.get");
        assert_eq!(steps_request["method"], "checklist.get");
        let restored = json!({"kind":"followup","text":"Question written in Rex","requestID":"rex-private-draft"});
        let progress = json!({"steps":[{"id":"local","label":"Open the local inbox","state":"open","note":""}]});
        if progress_first {
            received(&mut s, steps_rpc, "checklist.get", Ok(progress));
            received(&mut s, draft_rpc, "draft.get", Ok(restored));
        } else {
            received(&mut s, draft_rpc, "draft.get", Ok(restored));
            received(&mut s, steps_rpc, "checklist.get", Ok(progress));
        }
        let e = &s.cards.entries[&id];
        assert!(!e.followup);
        assert!(e.checklist);
        assert_eq!(draft(e)["kind"], "followup");
        assert_eq!(draft(e)["requestID"], "rex-private-draft");
        assert!(can_send(s.selected_row().unwrap(), e));
        let mut ui = rune::Runtime::new(s, crate::ui::view, (1080., 800.), rune::Env::default());
        ui.frame(0.);
        assert!(ui.presented("step-local").is_some());
        assert!(ui.presented("card-finish").is_none());
        assert_eq!(
            ui.state.cards.entries[&id].text.text,
            "Question written in Rex"
        );
    }
}

#[test]
fn native_checklist_send_uses_one_server_snapshot_rpc_and_never_implicitly_finishes() {
    let mut s = State::default();
    crate::ui::fixture_checklist_progress(&mut s);
    let id = s.selected.clone().unwrap();
    let (backend, requests, _responses) = crate::backend::Backend::test_channels();
    s.test_history_backend(backend);
    s.demo = false;
    let text = entry(&mut s, &id).text.text.clone();
    let request_id = entry(&mut s, &id).request_id.clone();
    assert!(can_send(s.selected_row().unwrap(), &s.cards.entries[&id]));
    send(&mut s);
    let (rpc_id, request) = requests.try_recv().unwrap();
    assert_eq!(request["method"], "checklist.send");
    assert_eq!(request["params"]["messageID"], id);
    assert_eq!(request["params"]["requestID"], request_id);
    assert_eq!(request["params"]["text"], text);
    assert_eq!(request["params"]["revision"], 1);
    assert_eq!(request["params"]["expect"], "progress");
    assert!(request["params"].get("expectedRevision").is_none());
    assert!(
        request["params"]["steps"].is_null(),
        "server owns the atomic snapshot"
    );
    send(&mut s);
    assert!(
        requests.try_recv().is_err(),
        "pending submission must not produce another RPC"
    );
    received(
        &mut s,
        rpc_id,
        "checklist.send",
        Ok(json!({
            "id":"progress-reply", "status":"admitted", "text":"Server snapshot: one done, two open."
        })),
    );
    assert_eq!(
        s.cards.submitted[0]["activity"]["reply"]["text"],
        "Server snapshot: one done, two open."
    );
    assert_eq!(s.selected_row().unwrap()["disposition"], "open");
    assert!(!entry(&mut s, &id).settled);
}

#[test]
fn accepted_checklist_progress_disables_unchanged_send_for_click_and_shortcut() {
    let mut state = State::default();
    crate::ui::fixture_checklist_progress(&mut state);
    let id = state.selected.clone().unwrap();
    let (backend, requests, _) = crate::backend::Backend::test_channels();
    state.test_history_backend(backend);
    state.demo = false;
    send(&mut state);
    let (rpc_id, request) = requests.try_recv().unwrap();
    assert_eq!(request["method"], "checklist.send");
    assert_eq!(request["params"]["expect"], "progress");
    let summary = checklist::summary(
        &state.cards.entries[&id],
        checklist::Intent::Progress,
        request["params"]["text"].as_str().unwrap(),
    );
    received(
        &mut state,
        rpc_id,
        "checklist.send",
        Ok(json!({"id":"progress-reply","status":"admitted","text":summary})),
    );
    assert!(state.cards.entries[&id].text.text.is_empty());
    assert!(!can_send(
        state.selected_row().unwrap(),
        &state.cards.entries[&id]
    ));

    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 760.), rune::Env::default());
    ui.frame(0.);
    let button = ui
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("card-primary"))
        .unwrap();
    assert_eq!(button.fill, paint(DISABLED));
    let [x, y, w, h] = button.rect;
    ui.pointer_down(x + w / 2., y + h / 2.);
    ui.pointer_up(x + w / 2., y + h / 2.);
    let field_key = format!("reply-{id}");
    ui.update(|_, tx| tx.focus(field_key.clone(), false));
    ui.frame(1. / 60.);
    assert_eq!(ui.presented_focus_key(), Some(field_key.as_str()));
    ui.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods {
            cmd: true,
            logo: true,
            ..Default::default()
        },
    });
    ui.frame(1. / 60.);
    assert!(requests
        .try_iter()
        .all(|(_, req)| req["method"] != "checklist.send"));

    // The fingerprint includes the labels delivered to the owner. An agent's
    // step edit makes this a new snapshot even without any new local input.
    ui.update(|s, _| entry(s, &id).steps[1].label.push_str(" — updated by agent"));
    ui.frame(1. / 60.);
    assert!(can_send(
        ui.state.selected_row().unwrap(),
        &ui.state.cards.entries[&id],
    ));
}

#[test]
fn checklist_editor_text_line_stays_put_after_progress_and_final_send() {
    for dark in [false, true] {
        for draft in ["", "A first line"] {
            let geometry = |scene| {
                let mut state = State::default();
                if scene == "open" {
                    crate::ui::fixture_checklist(&mut state);
                } else {
                    crate::ui::fixture_checklist_send(&mut state, scene);
                }
                let id = state.selected.clone().unwrap();
                entry(&mut state, &id).text = edit(draft);
                let mut ui = rune::Runtime::new(
                    state,
                    crate::ui::view,
                    (1080., 760.),
                    rune::Env::new(dark, 2.),
                );
                ui.frame(0.);
                // Rune centers runs of the same font on the line. The box's
                // top alone misses a shift caused by a change in line height.
                let [_, y, _, h] = ui.text_line(&format!("reply-{id}"), 0).unwrap().rect;
                (y + h / 2., ui.presented("card-primary").unwrap().0)
            };
            let open = geometry("open");
            for scene in ["progress-sent", "final-sent"] {
                assert_eq!(
                    geometry(scene),
                    open,
                    "{scene}, dark={dark}, draft={draft:?}"
                );
            }
        }
    }
}

#[test]
fn checklist_has_one_send_with_no_caption() {
    let scenes = [
        ("progress-before", PRIMARY),
        ("progress-sent", DISABLED),
        ("final-before", PRIMARY),
        ("unable-before", PRIMARY),
    ];
    for (scene, fill) in scenes {
        let mut state = State::default();
        crate::ui::fixture_checklist_send(&mut state, scene);
        let mut ui =
            rune::Runtime::new(state, crate::ui::view, (1000., 700.), rune::Env::default());
        ui.frame(0.);
        let elements = ui.elements();
        assert!(
            elements.iter().all(|e| {
                !e.text.as_deref().is_some_and(|text| {
                    text.starts_with("Progress ·")
                        || text.starts_with("✓ Progress sent")
                        || text.starts_with("Final result ·")
                        || text.contains("checklist stays open")
                })
            }),
            "{scene}"
        );
        let buttons: Vec<_> = elements
            .iter()
            .filter(|e| e.key.as_deref() == Some("card-primary"))
            .collect();
        assert_eq!(buttons.len(), 1);
        assert_eq!(buttons[0].label.as_deref(), Some("Send"));
        assert_eq!(buttons[0].fill, paint(fill));
        assert_eq!(
            buttons[0].border_color,
            (scene == "progress-sent").then(line),
            "{scene}"
        );
        assert!(ui.presented("card-annotate").is_some(), "{scene}");
        for key in [
            "card-finish",
            "card-attach-images",
            "composer-feedback",
        ] {
            assert!(ui.presented(key).is_none(), "{scene}: {key}");
        }
    }

    let mut state = State::default();
    crate::ui::fixture_checklist(&mut state);
    assert!(!can_send(
        state.selected_row().unwrap(),
        &state.cards.entries["verify"]
    ));
}

#[test]
fn checklist_step_edit_appears_in_thread_history_after_later_revisions() {
    let mut state = State::default();
    crate::ui::fixture_checklist_send(&mut state, "steps-updated");
    assert_eq!(state.selected_row().unwrap()["revision"], 3);
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1000., 700.), rune::Env::default());
    ui.frame(0.);
    assert!(ui.presented("thread-timeline").is_some());
    assert!(ui.presented("history-checklist-steps-verify-2").is_some());
    assert!(ui
        .elements()
        .iter()
        .any(|e| e.text.as_deref() == Some("Session changed the steps")));
    assert!(ui
        .elements()
        .iter()
        .any(|e| e.text.as_deref() == Some("12:14")));
}

#[test]
fn checklist_step_edit_names_a_single_change_in_the_heading() {
    let mut state = State::default();
    crate::ui::fixture_checklist_send(&mut state, "step-edit-one");
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 760.), rune::Env::default());
    ui.frame(0.);
    let elements = ui.elements();
    let title =
        "Session renamed step 2: \"Second smoke step\" → \"Second smoke step — updated by agent\"";
    let heading = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("history-checklist-steps-verify-2"))
        .unwrap();
    assert_eq!(heading.label.as_deref(), Some(title));
    assert_eq!(heading.help.as_deref(), Some(title));
    assert!(elements.iter().any(|e| e.text.as_deref() == Some(title)));
    assert!(!elements.iter().any(|e| e.text.as_deref() == Some("▸ More")));
}

#[test]
fn wrapped_checklist_step_edit_aligns_mark_and_timestamp_with_first_line() {
    let mut state = State::default();
    crate::ui::fixture_checklist_send(&mut state, "step-edit-one");
    let mut ui = rune::Runtime::new(state, crate::ui::view, (560., 720.), rune::Env::default());
    ui.frame(0.);
    let elements = ui.elements();
    let heading = elements
        .iter()
        .position(|e| e.key.as_deref() == Some("history-checklist-steps-verify-2"))
        .unwrap();
    let children = || elements.iter().filter(|e| e.parent == Some(heading));
    let title = children()
        .find(|e| e.text.as_deref() == elements[heading].label.as_deref())
        .unwrap();
    let line_height = title.text_style.as_ref().unwrap().line_height;
    assert_eq!(title.rect[3], 2. * line_height);
    let first_line_center = title.rect[1] + line_height / 2.;
    let mark = children().find(|e| e.role == "img").unwrap();
    assert_eq!(&mark.rect[2..], &[14., 14.]);
    let timestamp = children()
        .find(|e| e.text.as_deref() == Some("12:14"))
        .unwrap();
    for (name, element) in [("mark", mark), ("timestamp", timestamp)] {
        let center = element.rect[1] + element.rect[3] / 2.;
        assert!(
            (center - first_line_center).abs() < 0.01,
            "{name} center {center} should match first-line center {first_line_center}",
        );
    }
}

#[test]
fn checklist_step_edit_folds_several_changes() {
    let mut state = State::default();
    crate::ui::fixture_checklist_send(&mut state, "step-edit-several-folded");
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 760.), rune::Env::default());
    ui.frame(0.);
    let key = "history-checklist-steps-verify-2";
    let click = |ui: &mut rune::Runtime<State>| {
        let (x, y) = ui.find(key).unwrap();
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(1. / 60.);
    };
    let check = |ui: &rune::Runtime<State>, expanded: bool| {
        let elements = ui.elements();
        let heading = elements
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap();
        assert_eq!(heading.role, "button");
        assert!(heading.focusable);
        let has = |line| {
            elements
                .iter()
                .any(|e| !e.exiting && e.text.as_deref() == Some(line))
        };
        assert!(has("Session changed 3 steps"));
        assert_eq!(has("▸ More"), !expanded);
        assert_eq!(has("▾ Less"), expanded);
        let changes = [
            "Renamed step 2: \"Second smoke step\" → \"Second smoke step — updated by agent\"",
            "Removed step 3: \"Restore a snoozed message\"",
            "Added step 3: \"Check Send in both themes\"",
        ];
        let displayed: Vec<_> = elements
            .iter()
            .filter(|e| !e.exiting)
            .filter_map(|e| e.text.as_deref())
            .filter(|text| changes.contains(text))
            .collect();
        assert_eq!(displayed, if expanded { changes.as_slice() } else { &[] });
    };
    check(&ui, false);
    click(&mut ui);
    check(&ui, true);
    click(&mut ui);
    check(&ui, false);
}

#[test]
fn checklist_final_sends_the_message_and_enables_followups() {
    let mut s = State::default();
    crate::ui::fixture_checklist_send(&mut s, "unable-before");
    let id = s.selected.clone().unwrap();
    let e = entry(&mut s, &id);
    e.last_progress = Some(checklist::fingerprint(e));
    let question = std::mem::take(&mut e.text);
    assert!(can_send(s.selected_row().unwrap(), &s.cards.entries[&id]));
    entry(&mut s, &id).text = question;
    let (backend, requests, _) = crate::backend::Backend::test_channels();
    s.test_history_backend(backend);
    s.demo = false;
    let mut ui = rune::Runtime::new(s, crate::ui::view, (1000., 700.), rune::Env::default());
    ui.frame(0.);
    ui.update(|_, tx| tx.focus("step-archive", false));
    ui.frame(0.);
    assert_eq!(ui.presented_focus_key(), Some("step-archive"));
    ui.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods {
            cmd: true,
            logo: true,
            ..Default::default()
        },
    });
    ui.frame(1. / 60.);
    let (rpc_id, request) = requests
        .try_iter()
        .find(|(_, request)| request["method"] == "checklist.send")
        .unwrap();
    assert_eq!(request["params"]["expect"], "final");
    assert_eq!(request["params"]["revision"], 1);
    assert_eq!(
        request["params"]["text"],
        "Send step 2 again as its own checklist on Thursday."
    );
    received(
        &mut ui.state,
        rpc_id,
        "checklist.send",
        Ok(json!({
            "id":"final-reply","status":"admitted","at":1800000000000_i64,"revision":1
        })),
    );
    let row = ui.state.selected_row().unwrap();
    assert_eq!(row["disposition"], "answered");
    assert!(ui.state.rows.iter().any(|row| row["id"] == id));
    let e = &ui.state.cards.entries[&id];
    assert!(e.followup);
    assert!(e.text.text.is_empty());
    assert!(!can_send(row, e));
    ui.update(|_, _| {});
    ui.frame(1.);
    assert!(ui.presented("checklist-result-step-archive").is_some());
    assert!(ui.presented("step-toggle-archive").is_none());
    assert!(ui.elements().iter().any(|e| {
        e.text
            .as_deref()
            .is_some_and(|text| text.starts_with("✓ Result sent · "))
    }));
    assert!(ui
        .elements()
        .iter()
        .any(|e| e.text.as_deref() == Some("YOU SENT THE RESULT")));
}

#[test]
fn checklist_changed_refreshes_the_intent_without_sending_or_losing_the_draft() {
    let mut s = State::default();
    crate::ui::fixture_checklist_send(&mut s, "unable-before");
    let id = s.selected.clone().unwrap();
    let original = entry(&mut s, &id).text.text.clone();
    let (backend, requests, responses) = crate::backend::Backend::test_channels();
    s.test_history_backend(backend);
    s.demo = false;
    send(&mut s);
    let (rpc_id, request) = requests.try_recv().unwrap();
    assert_eq!(request["params"]["expect"], "final");
    responses
        .send(crate::backend::Response {
            id: rpc_id,
            partial: false,
            result: None,
            error: Some("The checklist changed before Send".into()),
            error_detail: Some(json!({"code":"checklist_changed","outcome":"not_started"})),
        })
        .unwrap();
    let mut ui = rune::Runtime::new(s, crate::ui::view, (1000., 700.), rune::Env::default());
    ui.update(|s, tx| {
        crate::ui::poll(s, true, tx);
    });
    assert!(ui.state.cards.submitted.is_empty());
    assert!(!can_send(
        ui.state.selected_row().unwrap(),
        &ui.state.cards.entries[&id]
    ));
    let (get_id, _) = requests
        .try_iter()
        .find(|(_, request)| request["method"] == "checklist.get")
        .unwrap();
    ui.update(|s, _| {
        s.rows.iter_mut().find(|row| row["id"] == id).unwrap()["revision"] = json!(2);
        received(
            s,
            get_id,
            "checklist.get",
            Ok(json!({"revision":2,"steps":[
                {"id":"local","label":"Open the local inbox","state":"done"},
                {"id":"new","label":"Check the new step","state":"open"}
            ]})),
        );
    });
    ui.frame(0.);
    let e = &ui.state.cards.entries[&id];
    assert_eq!(e.text.text, original);
    assert!(checklist::intent(e) == checklist::Intent::Progress);
    assert!(can_send(ui.state.selected_row().unwrap(), e));
    assert!(ui.elements().iter().all(|e| !matches!(
        e.text.as_deref(),
        Some("Steps were updated by the agent." | "The checklist changed before Send")
    )));
    assert!(requests
        .try_iter()
        .all(|(_, req)| req["method"] != "checklist.send"));
}

#[test]
fn submitted_timeline_distinguishes_unknown_and_not_started_without_draft_leaks() {
    for (outcome, status) in [("unknown", "unknown"), ("not_started", "not_sent")] {
        let mut s = State::default();
        crate::ui::fixture(&mut s);
        let id = s.selected.clone().unwrap();
        let (backend, requests, _responses) = crate::backend::Backend::test_channels();
        s.test_history_backend(backend);
        s.demo = false;
        entry(&mut s, &id).text = edit("Submit this answer");
        send(&mut s);
        let rpc_id = requests.try_recv().unwrap().0;
        received_failure(&mut s, rpc_id, "reply", "Transport failed".into(), outcome);
        assert_eq!(s.cards.submitted[0]["activity"]["reply"]["status"], status);
        assert_eq!(s.cards.entries[&id].uncertain, outcome == "unknown");
        let before = s.cards.submitted.clone();
        entry(&mut s, &id).text = edit("PRIVATE UNSUBMITTED EDIT");
        s.refresh_display_history();
        assert!(!serde_json::to_string(&s.history)
            .unwrap()
            .contains("PRIVATE UNSUBMITTED EDIT"));
        assert_eq!(s.cards.submitted, before);
        if outcome == "not_started" {
            send(&mut s);
            assert_eq!(s.cards.submitted.len(), 2);
            let failed = &s.cards.submitted[0]["activity"]["reply"];
            let retry = &s.cards.submitted[1]["activity"]["reply"];
            assert_eq!(failed["status"], "not_sent");
            assert_eq!(retry["status"], "sending");
            assert_ne!(failed["requestID"], retry["requestID"]);
        }
    }
}

#[test]
fn send_renders_answer_and_followup_before_any_rpc_or_history_response() {
    for followup in [false, true] {
        let mut s = State::default();
        crate::ui::fixture(&mut s);
        let id = s.selected.clone().unwrap();
        let thread = s.selected_row().unwrap()["threadID"].clone();
        let (backend, requests, responses) = crate::backend::Backend::test_channels();
        s.test_history_backend(backend);
        s.demo = false;
        {
            let e = entry(&mut s, &id);
            composer::restore(
                e,
                &json!({"text":"Explicitly submitted text \u{fffc}","images":[
                    {"id":"submitted-one","name":"attachment.png","mime":"image/png","data":"PRIVATE BASE64"}
                ]}),
            );
            e.followup = followup;
            e.choice = None;
        }
        let request_id = s.cards.entries[&id].request_id.clone();
        let mut ui = rune::Runtime::new(s, crate::ui::view, (1080., 1000.), rune::Env::default());
        ui.frame(0.);
        assert!(!ui
            .state
            .history
            .iter()
            .any(|r| r["activity"]["reply"]["requestID"] == request_id));
        ui.update(|s, _| send(s));
        ui.frame(0.);
        let (rpc_id, request) = requests.try_recv().unwrap();
        assert_eq!(request["method"], "reply");
        let labels: Vec<_> = ui.elements().into_iter().filter_map(|e| e.label).collect();
        assert!(
            labels.iter().any(|label| label
                == if followup {
                    "Your follow-up"
                } else {
                    "Your answer"
                }),
            "{labels:?}"
        );
        let submission = ui
            .state
            .history
            .iter()
            .find(|r| r["activity"]["reply"]["requestID"] == request_id)
            .unwrap();
        assert_eq!(submission["activity"]["reply"]["status"], "sending");
        assert!(!submission.to_string().contains("PRIVATE BASE64"));
        responses
            .send(crate::backend::Response {
                id: rpc_id,
                partial: false,
                result: Some(json!({"id":"server-reply","status":"admitted","at":99})),
                error: None,
                error_detail: None,
            })
            .unwrap();
        ui.update(|s, tx| {
            crate::ui::poll(s, true, tx);
        });
        ui.frame(0.);
        assert_eq!(
            ui.state
                .history
                .iter()
                .filter(|r| r["activity"]["reply"]["requestID"] == request_id)
                .count(),
            1
        );
        assert_eq!(
            ui.state.cards.submitted[0]["activity"]["reply"]["status"],
            "admitted"
        );
        assert_eq!(ui.state.cards.submitted[0]["threadID"], thread);
        let history_id = requests
            .try_iter()
            .filter(|(_, r)| r["method"] == "history")
            .last()
            .unwrap()
            .0;
        let mut authoritative = ui.state.selected_row().unwrap().clone();
        authoritative["createdAt"] = json!(99);
        authoritative["activity"] = json!({"type":"reply","reply":{
            "id":"server-reply","requestID":request_id,"kind":if followup {"followup"}else{"answer"},
            "text":"Authoritative full reply","status":"admitted","at":99}});
        responses
            .send(crate::backend::Response {
                id: history_id,
                partial: false,
                result: Some(json!([authoritative])),
                error: None,
                error_detail: None,
            })
            .unwrap();
        ui.update(|s, tx| {
            crate::ui::poll(s, true, tx);
        });
        ui.frame(0.);
        let replies: Vec<_> = ui
            .state
            .history
            .iter()
            .filter(|r| r["activity"]["reply"]["requestID"] == request_id)
            .collect();
        assert_eq!(replies.len(), 1);
        assert_eq!(
            replies[0]["activity"]["reply"]["text"],
            "Authoritative full reply"
        );
        if followup {
            ui.update(|s, _| {
                entry(s, &id).text = edit("Second follow-up");
                send(s);
            });
            ui.frame(0.);
            assert_eq!(ui.state.cards.submitted.len(), 2);
            assert_eq!(
                ui.state.cards.submitted[1]["activity"]["reply"]["status"],
                "sending"
            );
        }
    }
}

#[test]
fn cold_snapshot_renders_saved_answer_before_history() {
    let mut s = State::default();
    crate::ui::fixture(&mut s);
    let id = s.selected.clone().unwrap();
    let row = s.rows.iter_mut().find(|row| row["id"] == id).unwrap();
    row["replyPreview"] = json!([{"id":"saved","requestID":"saved-send","kind":"answer",
        "text":"Previously submitted","status":"admitted","at":9999999999999_i64}]);
    s.refresh_display_history();
    let mut ui = rune::Runtime::new(s, crate::ui::view, (1080., 1000.), rune::Env::default());
    ui.frame(0.);
    assert!(ui
        .elements()
        .iter()
        .any(|e| e.label.as_deref() == Some("Your answer")));
}

#[test]
fn routine_draft_saves_keep_controls_in_place_without_a_lock() {
    let mut state = State::default();
    crate::ui::fixture(&mut state);
    let id = state.selected.clone().unwrap();
    entry(&mut state, &id).text = edit("draft");
    let mut ui = rune::Runtime::new(state, crate::ui::view, (560., 700.), rune::Env::default());
    ui.frame(0.);
    let rects = |ui: &rune::Runtime<State>| {
        ["card-attach-images", "card-primary", "reply-shell"].map(|k| ui.presented(k).expect(k).0)
    };
    let before = rects(&ui);
    for saving in [true, false, true] {
        ui.update(|s, _| {
            let e = entry(s, &id);
            e.text = edit("draft");
            e.generation = 1;
            e.autosaving = saving;
            e.saved_generation = if saving { 0 } else { 1 };
        });
        ui.frame(0.);
        assert_eq!(rects(&ui), before);
        assert!(ui.find("draft-indicator").is_none());
        assert!(ui.find("card-retry-save").is_none());
    }
}

#[test]
fn send_stays_enabled_while_typing_and_sends_once_during_a_deferred_save() {
    for (fixture, method) in [
        (crate::ui::fixture as fn(&mut State), "reply"),
        (crate::ui::fixture_checklist, "checklist.send"),
    ] {
        let mut state = State::default();
        fixture(&mut state);
        let id = state.selected.clone().unwrap();
        let (backend, requests, responses) = crate::backend::Backend::test_channels();
        state.test_history_backend(backend);
        state.demo = false;
        let next_write = || {
            requests
                .try_iter()
                .find(|(_, r)| r["method"] == "draft.save" || r["method"] == method)
        };
        let mut ui =
            rune::Runtime::new(state, crate::ui::view, (1080., 800.), rune::Env::default());
        ui.frame(0.);
        ui.update(|_, tx| tx.focus(format!("reply-{id}"), false));
        ui.frame(0.);

        let primary = |ui: &rune::Runtime<State>| {
            ui.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("card-primary"))
                .unwrap()
        };
        let assert_enabled = |ui: &rune::Runtime<State>| {
            let button = primary(ui);
            assert_eq!(button.label.as_deref(), Some("Send"));
            assert!(
                button.focusable,
                "{method}: Send disabled during typing/save"
            );
            assert_eq!(
                button.fill,
                paint(PRIMARY),
                "{method}: Send lost its primary fill"
            );
            assert_eq!(button.border_color, None);
            let text = ui
                .elements()
                .into_iter()
                .find(|e| e.text.as_deref() == Some("Send  ⌘↩"))
                .unwrap();
            assert_eq!(text.text_color, Some(paint(crate::graphite::ON_PRIMARY)));
        };
        let respond = |ui: &mut rune::Runtime<State>, rpc_id, result| {
            responses
                .send(crate::backend::Response {
                    id: rpc_id,
                    partial: false,
                    result: Some(result),
                    error: None,
                    error_detail: None,
                })
                .unwrap();
            ui.update(|s, tx| {
                crate::ui::poll(s, true, tx);
            });
            ui.frame(1. / 60.);
        };

        key(&mut ui, rune::Key::Text("One".into()));
        let (save_id, save) = next_write().unwrap();
        assert_eq!(save["method"], "draft.save");
        assert_eq!(save["params"]["draft"]["text"], "One");
        assert_enabled(&ui);
        key(&mut ui, rune::Key::Text(" two".into()));
        assert!(next_write().is_none(), "first save is still in flight");
        assert_enabled(&ui);
        respond(&mut ui, save_id, Value::Null);
        let (save_id, save) = next_write().unwrap();
        assert_eq!(save["method"], "draft.save");
        assert_eq!(save["params"]["draft"]["text"], "One two");
        assert_enabled(&ui);
        respond(&mut ui, save_id, Value::Null);
        assert_enabled(&ui);
        key(&mut ui, rune::Key::Text(" three".into()));
        let (save_id, save) = next_write().unwrap();
        assert_eq!(save["method"], "draft.save");
        assert_enabled(&ui);
        key(&mut ui, rune::Key::Text(" four".into()));
        assert_enabled(&ui);

        let (x, y) = ui.find("card-primary").unwrap();
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(1.);
        assert!(!primary(&ui).focusable);
        if method == "checklist.send" {
            assert!(next_write().is_none());
            respond(&mut ui, save_id, Value::Null);
            let (last_save_id, last_save) = next_write().unwrap();
            assert_eq!(last_save["method"], "draft.save");
            assert_eq!(last_save["params"]["draft"]["text"], "One two three four");
            respond(&mut ui, last_save_id, Value::Null);
        }
        let (send_id, send) = next_write().unwrap();
        assert_eq!(send["method"], method);
        let payload = if method == "reply" {
            &send["params"]["draft"]
        } else {
            &send["params"]
        };
        assert_eq!(payload["text"], "One two three four");
        assert_eq!(payload["requestID"], save["params"]["draft"]["requestID"]);
        assert!(!primary(&ui).focusable);
        assert_eq!(primary(&ui).fill, paint(DISABLED));
        ui.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: rune::Mods {
                cmd: true,
                ..Default::default()
            },
        });
        if method == "reply" {
            respond(&mut ui, save_id, Value::Null);
        }
        assert!(
            next_write().is_none(),
            "no duplicate send or newer save may overtake Send"
        );
        respond(&mut ui, send_id, json!({"id":"sent","status":"admitted"}));
        assert!(next_write().is_none());
        assert!(!primary(&ui).focusable);
    }
}

#[test]
fn discard_is_keyboard_only_and_guarded_during_autosave() {
    let mut s = State::default();
    crate::ui::fixture_selected(&mut s);
    let id = s.selected.clone().unwrap();
    let (backend, requests, _responses) = crate::backend::Backend::test_channels();
    s.test_history_backend(backend);
    s.demo = false;
    entry(&mut s, &id).text = edit("Private contents");
    changed(&mut s, &id);
    let (save_id, save) = requests.try_recv().unwrap();
    assert_eq!(save["method"], "draft.save");
    entry(&mut s, &id).text.insert(" newer");
    changed(&mut s, &id);
    let private = draft(&s.cards.entries[&id]);
    assert!(discard_current(&mut s));
    let (discard_id, discard) = requests.try_recv().unwrap();
    assert_eq!(discard["method"], "draft.discard");
    assert_eq!(draft(&s.cards.entries[&id]), private);
    assert!(s.cards.entries[&id].busy);
    received(&mut s, save_id, "draft.save", Ok(Value::Null));
    assert!(requests.try_recv().is_err(), "no save may overtake discard");
    assert_eq!(draft(&s.cards.entries[&id]), private);
    received(&mut s, discard_id, "draft.discard", Ok(Value::Null));
    assert!(!has_draft(&s.cards.entries[&id]));
    assert!(!can_discard(&s.cards.entries[&id]));
    for guard in ["busy", "settled", "uncertain"] {
        let e = entry(&mut s, &id);
        e.text = edit("Keep private");
        e.busy = guard == "busy";
        e.settled = guard == "settled";
        e.uncertain = guard == "uncertain";
        assert!(!can_discard(e));
        assert!(!discard_current(&mut s));
        assert!(requests.try_recv().is_err());
        assert_eq!(s.cards.entries[&id].text.text, "Keep private");
    }
}

fn key(ui: &mut rune::Runtime<State>, key: rune::Key) {
    ui.key(rune::KeyEvent {
        key,
        mods: Default::default(),
    });
    ui.frame(1.0 / 60.0);
}

#[test]
fn attachment_and_annotation_controls_are_focusable_icon_targets_with_separate_budget() {
    let mut state = State::default();
    crate::ui::fixture(&mut state);
    let id = state.selected.clone().unwrap();
    composer::restore(
        entry(&mut state, &id),
        &json!({"text":"\u{fffc} \u{fffc}","images":[
            {"id":"one","name":"one.png","mime":"image/png","data":"b25l"},
            {"id":"two","name":"two.png","mime":"image/png","data":"dHdv"}
        ]}),
    );
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 760.), rune::Env::default());
    ui.frame(0.);
    let elements = ui.elements();
    let attach = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("card-attach-images"))
        .expect("paperclip control");
    assert!(attach.rect[2] >= 28. && attach.rect[3] >= 28.);
    assert_eq!(attach.label.as_deref(), Some("Attach images"));
    assert!(
        !elements
            .iter()
            .any(|e| e.text.as_deref() == Some("Attach images")),
        "the attachment action is icon-only"
    );
    assert!(ui.presented("card-annotate").is_some());
    assert!(
        !elements
            .iter()
            .any(|e| matches!(e.text.as_deref(), Some("Annotate") | Some("✎"))),
        "annotation is an icon, not a text button"
    );
    ui.update(|_, tx| tx.focus("card-attach-images", false));
    ui.frame(0.);
    assert_eq!(ui.presented_focus_key(), Some("card-attach-images"));
    assert!(
        serde_json::to_string(&ui.accessibility_json())
            .unwrap()
            .contains("2 files"),
        "the separate budget reports the attachment count"
    );
}

#[test]
fn composer_keeps_the_lock_hidden_and_shows_unsaved_feedback_beside_tools() {
    let mut state = State::default();
    crate::ui::fixture(&mut state);
    let id = state.selected.clone().unwrap();
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 760.), rune::Env::default());
    ui.frame(0.);
    assert!(ui.presented("draft-indicator").is_none());
    assert!(ui.presented("card-discard").is_none());
    let actions = |ui: &rune::Runtime<State>| {
        ["card-primary", "card-attach-images", "card-annotate"]
            .map(|key| ui.presented(key).expect(key).0)
    };
    let idle = actions(&ui);
    ui.update(|s, _| {
        let e = entry(s, &id);
        e.text = edit("x");
        e.generation = 1;
    });
    ui.frame(0.);
    assert!(ui.presented("draft-indicator").is_none());
    assert!(ui.presented("card-discard").is_none());
    assert_eq!(
        actions(&ui),
        idle,
        "the first character must not move actions"
    );
    let annotate = ui.presented("card-annotate").unwrap().0;
    let feedback = ui
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("composer-feedback"))
        .unwrap();
    assert_eq!(feedback.text.as_deref(), Some("Unsaved"));
    assert_eq!(feedback.rect[0], annotate[0] + annotate[2] + 6.);
}

#[test]
fn decision_drops_the_uppercase_recommendation_heading() {
    let mut state = State::default();
    crate::ui::fixture(&mut state);
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 760.), rune::Env::default());
    ui.frame(0.);
    let elements = ui.elements();
    assert!(!elements
        .iter()
        .any(|e| e.text.as_deref() == Some("RECOMMENDATION")));
    assert!(elements
        .iter()
        .any(|e| e.text.as_deref() == Some("Recommended")));
}

#[test]
fn settlement_badges_only_the_choice_named_before_the_rationale() {
    let mut state = State::default();
    crate::ui::fixture_selected(&mut state);
    let id = state.selected.clone().unwrap();
    state.rows.iter_mut().find(|r| r["id"] == id).unwrap()["card"] = json!({
        "kind":"decision","brief":"The agreed result for Build report: Totals match.",
        "recommendation":"Not yet — I considered Yes, it is done, and Drop it.",
        "choices":[{"label":"Yes, it is done"},{"label":"Not yet"},{"label":"Drop it"}],
    });
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 760.), rune::Env::default());
    ui.frame(0.);
    let badges: Vec<_> = ui
        .elements()
        .into_iter()
        .filter(|e| e.text.as_deref() == Some("Recommended"))
        .collect();
    assert_eq!(badges.len(), 1);
    assert!(badges[0].path.contains("choice-1"), "{:?}", badges[0].path);
}

#[test]
fn bundle_send_uses_the_ordinary_decision_rect_in_both_reader_layouts() {
    for width in [560., 1080.] {
        let render = |bundle| {
            let mut state = State::default();
            crate::ui::fixture_selected(&mut state);
            if bundle {
                let id = state.selected.clone().unwrap();
                state.rows.iter_mut().find(|r| r["id"] == id).unwrap()["card"] = json!({
                    "kind":"decision","brief":"A synthetic bundle.",
                    "questions":[{"key":"color","title":"Choose a color"}],
                });
                let row = state.selected_row().unwrap().clone();
                bundle_questions::adopt(&mut state, &row);
                entry(&mut state, &id)
                    .fields
                    .get_mut("color")
                    .unwrap()
                    .custom = edit("Blue");
            }
            let mut ui =
                rune::Runtime::new(state, crate::ui::view, (width, 800.), rune::Env::default());
            ui.frame(0.);
            if ui.presented("card-primary").is_none() {
                ui.key(rune::KeyEvent {
                    key: rune::Key::Text("l".into()),
                    mods: Default::default(),
                });
                ui.frame(1. / 60.);
            }
            ui.presented("card-primary").unwrap().0
        };
        assert_eq!(render(true), render(false), "Send rect at {width} pt");
    }
}

#[test]
fn partial_bundle_answer_shows_locked_controls_and_timed_receipts() {
    fn ax_node<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
        if node["key"] == key {
            return Some(node);
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|child| ax_node(child, key))
    }
    let mut state = State::default();
    crate::ui::fixture_selected(&mut state);
    let id = state.selected.clone().unwrap();
    let row = state.rows.iter_mut().find(|r| r["id"] == id).unwrap();
    let at = 1_767_811_440_000;
    row["card"] = json!({
        "kind":"decision","brief":"A synthetic bundle.",
        "questions":[
            {"key":"color","title":"Choose a color","options":[{"label":"Blue","value":"blue"},{"label":"Red","value":"red"}]},
            {"key":"note","title":"Anything else?"}
        ],
    });
    row["replyPreview"] = json!([{
        "id":"partial", "requestID":"partial", "kind":"followup", "questionBundle":true,
        "text":"Choose a color: Blue", "status":"admitted", "at":at-60000, "deliveredAt":at,
    }]);
    let row = row.clone();
    bundle_questions::adopt(&mut state, &row);
    let e = entry(&mut state, &id);
    e.fields.get_mut("color").unwrap().picks = vec!["blue".into()];
    e.bundle.status.insert("color".into(), "admitted".into());
    e.bundle.delivered_at.insert("color".into(), at);
    state.refresh_display_history();
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 1000.), rune::Env::default());
    ui.frame(0.);
    let ax = ui.accessibility_json();
    for key in [
        "card-field-0-option-0",
        "card-field-0-option-1",
        &format!("native-{id}-color"),
    ] {
        let node = ax_node(&ax, key).unwrap_or_else(|| panic!("missing {key}"));
        assert!(
            node["states"]
                .as_array()
                .unwrap()
                .contains(&json!("disabled")),
            "{node}"
        );
    }
    let short = ui.presented(&format!("native-{id}-color")).unwrap().0;
    let long = ui.presented(&format!("native-{id}-note")).unwrap().0;
    assert!(short[3] < long[3]);
    let time = chrono::DateTime::from_timestamp_millis(at)
        .unwrap()
        .with_timezone(&chrono::Local);
    let receipt = format!("Delivered · {}", time.format("%H:%M"));
    let elements = ui.elements();
    for key in ["card-field-0-receipt", "reply-delivered-partial"] {
        assert!(
            elements
                .iter()
                .any(|e| e.key.as_deref() == Some(key) && e.text.as_deref() == Some(&receipt)),
            "missing {key}"
        );
    }
    assert!(elements
        .iter()
        .any(|e| e.text.as_deref() == Some("Your answer")));
    assert!(elements
        .iter()
        .any(|e| e.text.as_deref() == Some("Choose a color: Blue")));
    assert!(!elements
        .iter()
        .any(|e| e.text.as_deref() == Some("Your follow-up")));
}

#[test]
fn checklist_count_is_compact_and_icons_are_outline_not_font_glyphs() {
    let mut state = State::default();
    crate::ui::fixture_checklist(&mut state);
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 800.), rune::Env::default());
    ui.frame(0.);
    let count = ui
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("checklist-count"))
        .expect("count");
    assert_eq!(count.text.as_deref(), Some("0/3"));
    assert!(count
        .label
        .as_deref()
        .is_some_and(|label| label == "0 of 3 steps resolved"));
    assert!(
        !ui.elements().iter().any(|e| matches!(
            e.text.as_deref(),
            Some("✎") | Some("⊘") | Some("○") | Some("✓")
        )),
        "step controls use outline glyphs"
    );
}

#[test]
fn sending_keeps_reply_controls_at_the_same_pointer_targets() {
    for width in [390., 760., 800., 1080., 1440.] {
        let mut state = State::default();
        crate::ui::fixture_selected(&mut state);
        let id = state.selected.clone().unwrap();
        let mut ui =
            rune::Runtime::new(state, crate::ui::view, (width, 800.), rune::Env::default());
        ui.frame(0.);
        let bounds = |ui: &rune::Runtime<State>| {
            [
                "reader-scroll",
                "card-primary",
                "reply-shell",
                "card-attach-images",
                "card-annotate",
            ]
            .map(|k| ui.presented(k).expect(k).0)
        };
        let idle = bounds(&ui);
        for (busy, status) in [
            (true, "Working…"),
            (false, "Follow-up queued. You can write another."),
            (false, "Could not save your private reply. Try again."),
            (
                false,
                "Delivery could not be confirmed. Inspect before sending again.",
            ),
        ] {
            ui.update(|s, _| {
                let e = entry(s, &id);
                e.busy = busy;
                e.status = status.into();
                e.failed = status.starts_with("Could not") || status.starts_with("Delivery");
                e.uncertain = status.starts_with("Delivery");
                if e.failed {
                    e.generation = e.saved_generation + 1;
                }
            });
            for dt in [0., 0.125, 1.] {
                ui.frame(dt);
                assert_eq!(bounds(&ui), idle, "width {width}, status {status}, dt {dt}");
            }
        }
    }
}

#[test]
fn cold_checklist_shows_labels_at_their_final_positions_without_guessing_progress() {
    let mut s = State::default();
    crate::ui::fixture_checklist(&mut s);
    let id = s.selected.clone().unwrap();
    let mut ui = rune::Runtime::new(s, crate::ui::view, (1080., 800.), rune::Env::default());
    ui.frame(0.);
    let rect = ui.presented("step-remote").unwrap().0;
    ui.update(|s, _| entry(s, &id).steps.clear());
    ui.frame(1.);
    assert_eq!(
        ui.presented("step-remote")
            .expect("label visible before checklist.get")
            .0,
        rect
    );
    assert!(!can_send(
        ui.state.selected_row().unwrap(),
        &ui.state.cards.entries[&id]
    ));
    let (x, y) = ui.find("step-toggle-local").unwrap();
    ui.pointer_down(x, y);
    ui.pointer_up(x, y);
    ui.frame(0.);
    assert!(ui.state.cards.entries[&id].steps.is_empty());
}

#[test]
fn retrying_a_step_does_not_move_its_note_or_the_next_step() {
    for w in [390., 1080.] {
        let mut s = State::default();
        crate::ui::fixture_checklist(&mut s);
        let id = s.selected.clone().unwrap();
        entry(&mut s, &id).step_note_open = true;
        let mut ui = rune::Runtime::new(s, crate::ui::view, (w, 800.), rune::Env::default());
        ui.frame(0.);
        let rects = |ui: &rune::Runtime<State>| {
            [
                "step-local",
                "step-note-local",
                "save-step-local",
                "step-remote",
                "card-primary",
            ]
            .map(|k| ui.presented(k).expect(k).0)
        };
        let idle = rects(&ui);
        ui.update(|s, _| {
            let e = entry(s, &id);
            e.steps[0].dirty = true;
            e.failed = true;
            e.failed_step = Some("local".into());
            e.status = "Save rejected; retry when connected.".into();
        });
        ui.frame(1.);
        assert_eq!(rects(&ui), idle);
    }
}

#[test]
fn checklist_footer_targets_do_not_shift_during_saves_errors_or_completion() {
    for width in [390., 1080.] {
        let mut s = State::default();
        crate::ui::fixture_checklist(&mut s);
        let id = s.selected.clone().unwrap();
        let mut ui = rune::Runtime::new(s, crate::ui::view, (width, 800.), rune::Env::default());
        ui.frame(0.);
        let rects = |ui: &rune::Runtime<State>| {
            ["reply-shell", "card-primary"].map(|key| ui.presented(key).expect(key).0)
        };
        let idle = rects(&ui);
        for state in ["saving", "error", "unknown", "finished"] {
            ui.update(|s, _| {
                let e = entry(s, &id);
                e.busy = state == "saving";
                e.failed = matches!(state, "error" | "unknown");
                e.uncertain = state == "unknown";
                e.uncertain_send = state == "unknown";
                e.failed_step = (state == "error").then(|| "local".into());
                e.settled = state == "finished";
                e.status = "A deliberately long delivery or save status must not move any composer control.".into();
            });
            ui.frame(1.);
            assert_eq!(rects(&ui), idle, "{width}: {state}");
            if state == "error" {
                assert!(ui.presented("checklist-recovery-link").is_some());
                assert!(ui
                    .elements()
                    .iter()
                    .any(|e| e.text.as_deref() == Some("A step was not saved.")));
            }
        }
    }
}

#[test]
fn checklist_note_switching_preserves_private_drafts_and_keeps_only_one_editor_open() {
    let mut s = State::default();
    crate::ui::fixture_checklist_note(&mut s);
    let id = s.selected.clone().unwrap();
    let original = entry(&mut s, &id).steps[0].note.text.clone();
    let mut ui = rune::Runtime::new(s, crate::ui::view, (1080., 800.), rune::Env::default());
    ui.frame(0.);
    for step in ["remote", "local"] {
        let (x, y) = ui.find(&format!("step-edit-{step}")).unwrap();
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(1.);
        assert!(ui.presented(&format!("step-note-{step}")).is_some());
        let other = if step == "local" { "remote" } else { "local" };
        assert!(ui.presented(&format!("step-note-{other}")).is_none());
    }
    assert_eq!(ui.state.cards.entries[&id].steps[0].note.text, original);
}

#[test]
fn typing_does_not_flash_saving_or_unsaved_feedback() {
    let mut state = State::default();
    crate::ui::fixture(&mut state);
    let id = state.selected.clone().unwrap();
    let field = format!("reply-{id}");
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 760.), rune::Env::default());
    ui.frame(0.);
    ui.update(|_, tx| tx.focus(field.clone(), false));
    ui.frame(0.);
    for text in ["H", "He", "Hello"] {
        ui.key(rune::KeyEvent {
            key: rune::Key::Text(text.into()),
            mods: Default::default(),
        });
        ui.frame(1. / 60.);
        let labels: Vec<_> = ui.elements().into_iter().filter_map(|e| e.text).collect();
        assert!(
            !labels
                .iter()
                .any(|text| text == "Saving…" || text == "Unsaved"),
            "typing flickered save text: {labels:?}"
        );
    }
    assert!(ui.state.cards.entries[&id].generation > 0);
    key(&mut ui, rune::Key::Escape);
    assert!(ui
        .elements()
        .iter()
        .any(|e| e.text.as_deref() == Some("Unsaved")));
}

#[test]
fn composer_has_no_discard_button() {
    let mut state = State::default();
    crate::ui::fixture(&mut state);
    let id = state.selected.clone().unwrap();
    entry(&mut state, &id).text = edit("private");
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 760.), rune::Env::default());
    ui.frame(0.);
    assert!(ui.presented("card-discard").is_none());
    assert!(!ui
        .elements()
        .iter()
        .any(|e| e.text.as_deref() == Some("Discard draft")));
}

#[test]
fn control_c_discards_from_the_reply_editor_but_command_c_does_not() {
    let mut state = State::default();
    crate::ui::fixture(&mut state);
    let id = state.selected.clone().unwrap();
    entry(&mut state, &id).text = edit("private");
    let (backend, requests, _responses) = crate::backend::Backend::test_channels();
    state.test_history_backend(backend);
    state.demo = false;
    let field = format!("reply-{id}");
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 760.), rune::Env::default());
    ui.frame(0.);
    ui.update(|_, tx| tx.focus(field.clone(), false));
    ui.frame(0.);
    ui.key(rune::KeyEvent {
        key: rune::Key::Text("c".into()),
        mods: rune::Mods {
            cmd: true,
            ..Default::default()
        },
    });
    ui.frame(0.);
    assert!(
        !requests
            .try_iter()
            .any(|(_, request)| request["method"] == "draft.discard"),
        "Command-C stays copy"
    );
    ui.key(rune::KeyEvent {
        key: rune::Key::Text("c".into()),
        mods: rune::Mods {
            ctrl: true,
            ..Default::default()
        },
    });
    ui.frame(0.);
    let discard = requests
        .try_iter()
        .find(|(_, request)| request["method"] == "draft.discard")
        .expect("Control-C discards the focused draft");
    assert_eq!(discard.1["params"]["messageID"], id);
    assert_eq!(ui.state.cards.entries[&id].text.text, "private");
}

#[test]
fn control_c_ignores_unrelated_text_fields_and_unsafe_drafts() {
    let mut state = State::default();
    crate::ui::fixture_checklist(&mut state);
    let id = state.selected.clone().unwrap();
    entry(&mut state, &id).step_note_open = true;
    let (backend, requests, _responses) = crate::backend::Backend::test_channels();
    state.test_history_backend(backend);
    state.demo = false;
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 800.), rune::Env::default());
    ui.frame(0.);
    ui.update(|_, tx| tx.focus("step-note-local", false));
    ui.frame(0.);
    ui.key(rune::KeyEvent {
        key: rune::Key::Text("c".into()),
        mods: rune::Mods {
            ctrl: true,
            ..Default::default()
        },
    });
    ui.frame(0.);
    assert!(
        !requests
            .try_iter()
            .any(|(_, request)| request["method"] == "draft.discard"),
        "a checklist note is not the reply draft"
    );
}

#[test]
fn multiline_reply_wraps_and_scrolls_caret_inside_padded_box() {
    let mut state = State::default();
    crate::ui::fixture(&mut state);
    let id = state.selected.clone().unwrap();
    let field = format!("reply-{id}");
    let mut ui = rune::Runtime::new(
        state,
        crate::ui::view,
        (720., 760.),
        rune::Env::new(false, 1.),
    );
    ui.frame(0.);
    ui.update(|_, tx| tx.focus(field.clone(), false));
    ui.frame(0.);
    for i in 0..9 {
        key(
            &mut ui,
            rune::Key::Text(format!(
                "Line {i}: {}",
                "Wrapping must keep the caret inside the reply field. ".repeat(4)
            )),
        );
        key(&mut ui, rune::Key::Enter);
    }
    let value = &ui.state.cards.entries[&id].text.text;
    assert_eq!(value.lines().count(), 9);
    let first = ui.text_line(&field, 0).unwrap();
    assert!(
        first.next.unwrap() < value.find('\n').unwrap(),
        "long line must wrap"
    );
    let caret = ui.text_line(&field, value.len()).unwrap().rect;
    let box_rect = ui
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("reply-shell"))
        .or_else(|| {
            ui.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(field.as_str()))
        })
        .unwrap()
        .rect;
    assert!(
        caret[1] >= box_rect[1] + 8. && caret[1] + caret[3] <= box_rect[1] + box_rect[3] - 8.,
        "caret {caret:?} must stay inside padded textbox {box_rect:?}"
    );
    assert!(!ui.state.cards.entries[&id].settled);
    for _ in 0..40 {
        key(&mut ui, rune::Key::Up);
    }
    let first = ui.text_line(&field, 0).unwrap().rect;
    assert!(
        first[1] >= box_rect[1] + 8. && first[1] + first[3] <= box_rect[1] + box_rect[3] - 8.,
        "keyboard navigation must scroll back to the first line: {first:?}"
    );
}

#[test]
fn document_links_activate_from_card_heading_body_and_history_with_their_own_message_id() {
    let mut state = State::default();
    crate::ui::fixture_timeline(&mut state);
    let deck = "/Users/example/documents/Example — краткий обзор.pdf";
    let heading = "./release notes.md#overview";
    let body = "file:///Users/example/next%20steps.pdf#page=2";
    let earlier = "~/old draft.md";
    let current_id = r#"["local","message","docs"]"#;
    let earlier_id = r#"["ssh:example-host","message","draft"]"#;
    let row = state.rows.iter_mut().find(|r| r["id"] == "docs").unwrap();
    row["body"] = json!(format!(
        "Read [Release notes](<{heading}> \"Overview\"). Then open [Next steps]({body})."
    ));
    row["card"] = json!({
        "kind": "fyi",
        "brief": format!("Файл: `{deck}`. 32 слайда, 16:9. Ответ не нужен.")
    });
    // Keep the fixture's selected card state, but render and activate the
    // source-qualified message handles the live bridge provides.
    let editor = state.cards.entries.remove("docs").unwrap();
    state.cards.entries.insert(current_id.to_owned(), editor);
    let row = state.rows.iter_mut().find(|r| r["id"] == "docs").unwrap();
    row["id"] = json!(current_id);
    row["messageID"] = json!(current_id);
    state.selected = Some(current_id.to_owned());
    state.history = vec![json!({
        "threadID": row["threadID"], "messageID": earlier_id,
        "body": "Presentation draft", "brief": format!("See `{earlier}`.")
    })];
    let (backend, requests, responses) = crate::backend::Backend::test_channels();
    state.test_history_backend(backend);
    state.demo = false;
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 1000.), rune::Env::default());
    ui.frame(0.);
    assert!(requests
        .try_iter()
        .all(|(_, req)| req["method"] != "file.open"));

    for (href, label) in [
        (heading, "Release notes"),
        (body, "Next steps"),
        (deck, "Example — краткий обзор.pdf"),
    ] {
        assert!(ui.elements().iter().any(|e| e.role == "link"
            && e.key.as_deref() == Some(href)
            && e.text.as_deref() == Some(label)
            && e.help.as_deref() == Some(href)));
    }
    for _ in 0..40 {
        if ui
            .presented_focus_key()
            .is_some_and(|k| k.contains(heading))
        {
            break;
        }
        key(&mut ui, rune::Key::Tab);
    }
    assert!(requests
        .try_iter()
        .all(|(_, req)| req["method"] != "file.open"));
    key(&mut ui, rune::Key::Enter);
    let (_, request) = requests
        .try_iter()
        .find(|(_, req)| req["method"] == "file.open")
        .unwrap();
    assert_eq!(
        request["params"],
        json!({"messageID": current_id, "href": heading})
    );

    for (href, message) in [
        (body, current_id),
        (deck, current_id),
        (earlier, earlier_id),
    ] {
        if href == earlier {
            let (x, y) = ui.find(&format!("history-post-{earlier_id}")).unwrap();
            ui.pointer_down(x, y);
            ui.pointer_up(x, y);
            ui.frame(1. / 60.);
        }
        let (x, y) = ui.find(href).unwrap();
        ui.pointer_move(x, y);
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(1. / 60.);
        let (rpc_id, request) = requests
            .try_iter()
            .find(|(_, req)| req["method"] == "file.open")
            .unwrap();
        assert_eq!(
            request["params"],
            json!({"messageID": message, "href": href})
        );
        let remote_error = href == earlier;
        responses
            .send(crate::backend::Response {
                id: rpc_id,
                partial: false,
                result: (!remote_error).then(|| json!({"opened": true})),
                error: remote_error.then(|| "Document is on example-host.".into()),
                error_detail: None,
            })
            .unwrap();
        ui.update(|s, tx| {
            crate::ui::poll(s, true, tx);
        });
        assert_eq!(
            ui.state.notice,
            if remote_error {
                "Document is on example-host."
            } else {
                ""
            }
        );
    }

    open_markdown_link(&mut ui.state, None, deck, &mut rune::Tx::default());
    assert!(ui.state.notice.starts_with("Link not opened:"));
    assert!(requests
        .try_iter()
        .all(|(_, req)| req["method"] != "file.open"));
}

fn decision_reader(body: &str, card: Value) -> rune::Runtime<State> {
    let mut state = State::default();
    state.selected = Some("decision".into());
    state.rows = vec![json!({
        "id":"decision","revision":1,"source":"message","priority":"async","disposition":"open",
        "body":body,"card":card
    })];
    select(&mut state);
    entry(&mut state, "decision").loaded = true;
    let mut ui = rune::Runtime::new(state, crate::ui::view, (840., 980.), rune::Env::default());
    ui.frame(0.);
    assert!(ui.take_url_requests().is_empty());
    ui
}

// Headless Rune records the host open request instead of launching a browser.
fn click_decision_link(ui: &mut rune::Runtime<State>, href: &str) {
    let (x, y) = ui.find(href).expect(href);
    ui.pointer_move(x, y);
    ui.frame(1. / 60.);
    ui.pointer_down(x, y);
    ui.pointer_up(x, y);
    ui.frame(1. / 60.);
    assert_eq!(ui.take_url_requests(), [href]);
}

#[test]
fn decision_links_hit_the_requested_destination_without_selecting_an_answer() {
    let mut ui = decision_reader(
        "Выбери вариант. [Открыть документ](http://localhost:8080)",
        json!({"kind":"decision","brief":"[Brief](https://example.org/brief)",
            "recommendation":"Read [details](https://example.org/details)",
            "choices":[{"label":"See [sample](https://example.org/sample)",
                        "consequence":"Review [changes](https://example.org/changes)"},
                       {"label":"Other","consequence":"Later"}]}),
    );
    for href in [
        "http://localhost:8080",
        "https://example.org/brief",
        "https://example.org/details",
        "https://example.org/sample",
        "https://example.org/changes",
    ] {
        click_decision_link(&mut ui, href);
        assert!(ui.state.cards.entries["decision"].choice.is_none());
    }
    let (x, y) = ui.find("choice-1").unwrap();
    ui.pointer_down(x, y);
    ui.pointer_up(x, y);
    ui.frame(1. / 60.);
    assert_eq!(
        ui.state.cards.entries["decision"].choice.as_deref(),
        Some("Other")
    );
    assert!(ui.take_url_requests().is_empty());
}

#[test]
fn decision_links_in_question_fields_do_not_pick_an_option() {
    let mut ui = decision_reader(
        "Choose.",
        json!({
            "kind":"decision","brief":"Compare.", "questions":[{
                "key":"color","title":"See [palette](https://example.org/palette)",
                "description":"https://example.org/info",
                "options":[{"value":"blue","label":"[Blue](https://example.org/blue)",
                            "description":"See [example](https://example.org/example)"},
                           {"value":"red","label":"Red"}]
            }]
        }),
    );
    for path in ["palette", "info", "blue", "example"] {
        click_decision_link(&mut ui, &format!("https://example.org/{path}"));
        assert!(
            ui.state.cards.entries["decision"].fields["color"]
                .picks
                .is_empty()
        );
    }
}

#[test]
fn decision_links_survive_headline_splitting() {
    for body in [
        "[Открыть документ](http://localhost:8080)",
        "[Открыть\nдокумент](http://localhost:8080)",
        "[Открыть документ][review]\n\n[review]: http://localhost:8080",
    ] {
        let mut ui = decision_reader(body, json!({"kind":"decision","brief":"Выберите вариант."}));
        click_decision_link(&mut ui, "http://localhost:8080");
    }
}

#[test]
fn finder_is_bound_to_the_local_attachment_and_revision() {
    let (backend, requests, _responses) = crate::backend::Backend::test_channels();
    let mut state = State::default();
    let id = json!(["local","message","m"]).to_string();
    state.selected = Some(id.clone());
    state.rows = vec![json!({"id":id,"revision":3,"source":"message","priority":"async",
        "disposition":"open","body":"Sheet","card":{"kind":"decision","brief":"View",
        "evidence":[{"kind":"image","source":"/workspace/sheet.png","caption":"Sheet"}]}})];
    let mut remote = state.rows[0].clone();
    remote["id"] = json!(json!(["ssh:home","message","m"]).to_string());
    assert!(!can_reveal(&remote, &remote["card"]["evidence"][0]));
    select(&mut state);
    entry(&mut state, &id).loaded = true;
    state.test_history_backend(backend);
    let mut ui = rune::Runtime::new(state, crate::ui::view, (840., 980.), rune::Env::default());
    ui.frame(0.);
    let (x,y) = ui.find("card-finder-0").unwrap();
    ui.pointer_move(x,y);
    ui.pointer_down(x,y);
    ui.pointer_up(x,y);
    ui.frame(0.);
    let (_,req) = requests.try_iter().find(|(_,r)| r["method"] == "evidence.open").unwrap();
    assert_eq!(req["params"], json!({"messageID":id,"index":0,"expectedRevision":3,"reveal":true}));
}
