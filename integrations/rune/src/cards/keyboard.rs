use super::*;

/// One inventory for traversal and availability. Keys are positional, never parsed as IDs.
struct Control {
    key: String,
    edit: Option<String>,
}

fn controls(row: &Value, e: &Editor) -> Vec<Control> {
    let id = str_at(row, "id");
    let mut result = Vec::new();
    let blocked = e.busy || e.settled || e.uncertain || e.checklist_writes.reloading;
    if str_at(&row["card"], "kind") == "goal" {
        result.push(Control {
            key: "goal-details".into(),
            edit: (!blocked).then(|| format!("reply-{id}")),
        });
    }
    if !blocked {
        if question_controls(row) {
            for (i, spec) in question_fields(row).enumerate() {
                if !field_visible(spec, e)
                    || bundle_questions::locked(row, e)
                    || e.bundle.answered(str_at(spec, "key"))
                {
                    continue;
                }
                let custom = custom_question(row, spec)
                    .then(|| format!("native-{id}-{}", str_at(spec, "key")));
                if spec["options"].as_array().is_none_or(|a| a.is_empty()) {
                    result.push(Control {
                        key: format!("card-field-{i}"),
                        edit: custom.clone(),
                    });
                }
                for (j, _) in spec["options"].as_array().into_iter().flatten().enumerate() {
                    result.push(Control {
                        key: format!("card-field-{i}-option-{j}"),
                        edit: custom.clone(),
                    });
                }
                if let Some(key) = custom {
                    result.push(Control {
                        key: key.clone(),
                        edit: Some(key),
                    });
                }
            }
        } else if str_at(&row["card"], "kind") == "checklist" && !e.followup {
            for (i, step) in e.steps.iter().enumerate() {
                let edit = Some(format!("step-note-{}", step.id));
                for key in [
                    format!("step-{}", step.id),
                    format!("step-toggle-{}", step.id),
                    format!("step-edit-{}", step.id),
                    format!("step-unable-{}", step.id),
                ] {
                    result.push(Control {
                        key,
                        edit: edit.clone(),
                    });
                }
                if e.step_note_open && e.selected_step == i {
                    result.push(Control {
                        key: edit.clone().unwrap(),
                        edit: edit.clone(),
                    });
                    if checklist_writes::needs_save(e, step) {
                        result.push(Control {
                            key: format!("save-step-{}", step.id),
                            edit,
                        });
                    }
                }
            }
            result.push(Control {
                key: format!("reply-{id}"),
                edit: Some(format!("reply-{id}")),
            });
        } else {
            if !e.followup {
                for (i, _) in row["card"]["choices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    result.push(Control {
                        key: format!("choice-{i}"),
                        edit: Some(format!("reply-{id}")),
                    });
                }
            }
            if !(str_at(row, "priority") == "ack" && str_at(row, "disposition") == "open") {
                result.push(Control {
                    key: format!("reply-{id}"),
                    edit: Some(format!("reply-{id}")),
                });
            }
        }
    }
    if !e.busy {
        for (i, evidence) in row["card"]["evidence"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            result.push(Control {
                key: format!("card-evidence-{i}"),
                edit: None,
            });
            if can_reveal(row, evidence) {
                result.push(Control { key: format!("card-finder-{i}"), edit: None });
            }
        }
    }
    if can_send(row, e) {
        result.push(Control {
            key: "card-primary".into(),
            edit: None,
        });
    }
    if !e.busy && str_at(&row["card"], "kind") == "review" {
        result.push(Control {
            key: "card-review".into(),
            edit: None,
        });
    }
    for (_, _, key) in actions(row, e) {
        result.push(Control {
            key: key.into(),
            edit: None,
        });
    }
    result
}

fn actions(row: &Value, e: &Editor) -> Vec<(&'static str, &'static str, &'static str)> {
    let mut result = Vec::new();
    let blocked = e.busy || e.settled || e.uncertain || e.checklist_writes.reloading;
    let checklist = str_at(&row["card"], "kind") == "checklist" && !e.followup;
    if checklist
        && checklist::recovery_ready(e)
        && let Some(recovery) = checklist::recovery(row, e)
    {
        result.push((recovery.token, recovery.link, "checklist-recovery-link"));
    }
    if !e.busy {
        if revision(row) != e.revision
            && !e.checklist_writes.in_flight()
            && !e.checklist_writes.reading
        {
            result.push(("=", "Adopt displayed revision", "card-revision"));
        }
        if !checklist && e.read_error.is_some() && !e.checklist_writes.reading {
            result.push(("retry-load", "Retry loading", "card-retry-load"));
        }
        if !checklist && e.uncertain && !e.checking_delivery && !e.checklist_writes.reading {
            result.push((
                "inspect",
                if e.recovering_failure {
                    "Restore draft"
                } else if question_controls(row) {
                    "Inspect current state"
                } else {
                    "Check delivery"
                },
                "card-inspect",
            ));
        }
        if e.annotation.is_some() {
            result.push(("c", "Cancel annotation", "card-cancel-annotation"));
        }
    }
    if annotation::available(row, e) {
        result.push(("a", "Annotate in Plannotator", "card-annotate"));
    }
    if !question_controls(row) && !checklist && !blocked {
        if composer::available(row, e) && composer::count(e) < 4 {
            result.push(("A", "Attach images", "card-attach-images"));
        }
        if !e.autosaving {
            if e.generation > e.saved_generation {
                result.push(("retry-save", "Retry private draft save", "card-retry-save"));
            }
        }
    }
    result
}

/// Clicks and shortcuts share the same availability checks and side effects.
pub(super) fn action(s: &mut State, token: &str) {
    let Some(row) = s.selected_row().cloned() else {
        return;
    };
    let id = str_at(&row, "id");
    let Some(e) = s.cards.entries.get(id) else {
        return;
    };
    if !actions(&row, e).iter().any(|(key, _, _)| *key == token) {
        return;
    }
    match token {
        "A" => attach_images(s),
        "=" => {
            let e = entry(s, id);
            e.revision = revision(&row);
            e.status = "Updated revision selected. Review your answer before sending.".into();
            if str_at(&row["card"], "kind") == "checklist" {
                dispatch(s, "checklist.get", json!({"messageID":id}), false);
            } else if bundle_questions::is_bundle(&row) {
                bundle_questions::adopt(s, &row);
            }
        }
        "retry-steps" => checklist_writes::retry(s, id),
        "retry-save" => autosave(s, id),
        "retry-load" => {
            if bundle_questions::is_bundle(&row) {
                bundle_questions::refresh(s, id);
                return;
            }
            let method = e.read_error.clone().unwrap();
            let params = if native(&row) {
                json!({"id":id,"sessionID":row["sessionID"]})
            } else {
                json!({"messageID":id})
            };
            dispatch(s, &method, params, false);
        }
        "inspect" => {
            if bundle_questions::is_bundle(&row) {
                bundle_questions::refresh(s, id);
                return;
            }
            if e.recovering_failure {
                restore_failed_answer(s, id);
                return;
            }
            if e.uncertain_send && !native(&row) {
                let requested = s.recheck_history();
                entry(s, id).checking_delivery = requested;
                return;
            }
            s.refresh();
            s.show_thread();
            if native(&row) {
                dispatch(
                    s,
                    "form.get",
                    json!({"id":id,"sessionID":row["sessionID"]}),
                    false,
                );
            } else if str_at(&row["card"], "kind") == "checklist" {
                dispatch(s, "checklist.get", json!({"messageID":id}), false);
            }
        }
        _ => {}
    }
}

fn current_step(e: &Editor, focus: Option<&str>) -> Option<usize> {
    let focus = focus?;
    e.steps.iter().position(|step| {
        ["step", "step-toggle", "step-edit", "step-unable"]
            .iter()
            .any(|prefix| focus == format!("{prefix}-{}", step.id))
            || focus == format!("step-note-{}", step.id)
            || focus == format!("save-step-{}", step.id)
    })
}

fn focus(tx: &mut rune::Tx, key: impl Into<String>) {
    let key = key.into();
    tx.focus_when_shown(key.clone(), true);
    tx.scroll_into_view(key);
}

pub(super) fn field_key(s: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
    if event.key != rune::Key::Escape {
        return false;
    }
    tx.instant();
    if !keyboard(s, "leave-edit", tx) {
        tx.blur();
    }
    true
}

pub fn keyboard(s: &mut State, input: &str, tx: &mut rune::Tx) -> bool {
    if !matches!(
        input,
        "j" | "k"
            | "g"
            | "G"
            | "l"
            | "i"
            | "d"
            | "u"
            | "-"
            | "w"
            | "a"
            | "A"
            | "c"
            | "="
            | "retry-save"
            | "retry-load"
            | "inspect"
            | "leave-edit"
    ) {
        return false;
    }
    let Some(row) = s.selected_row().cloned() else {
        return false;
    };
    let id = str_at(&row, "id");
    let Some(e) = s.cards.entries.get(id) else {
        return false;
    };
    if input != "leave-edit" && tx.text_focused() {
        return false;
    }
    if matches!(
        input,
        "a" | "A" | "c" | "=" | "retry-save" | "retry-load" | "inspect"
    ) {
        if let Some((_, _, _)) = actions(&row, e)
            .into_iter()
            .find(|(token, _, _)| *token == input)
        {
            match input {
                "a" if !tx.key_repeat() => annotation::start(s, tx),
                "c" if !tx.key_repeat() => annotation::cancel(s, id, tx),
                "a" | "c" => {}
                _ => action(s, input),
            }
            return true;
        }
        return false;
    }
    let list = controls(&row, e);
    if input == "leave-edit" {
        let target = current_step(e, tx.focused())
            .map(|i| format!("step-{}", e.steps[i].id))
            .or_else(|| e.edit_origin.clone())
            .or_else(|| {
                list.iter()
                    .find(|c| {
                        c.edit.as_deref() == tx.focused() && Some(c.key.as_str()) != tx.focused()
                    })
                    .map(|c| c.key.clone())
            });
        s.editing = false;
        tx.blur();
        if let Some(key) = target {
            focus(tx, key);
            return true;
        }
        return false;
    }
    if tx.text_focused() {
        return false;
    }
    let position = list
        .iter()
        .position(|item| Some(item.key.as_str()) == tx.focused());
    if matches!(input, "j" | "k" | "g" | "G") {
        let Some(at) = position else { return false };
        if let Some(i) = current_step(e, tx.focused()) {
            let next = match input {
                "j" => (i + 1).min(e.steps.len() - 1),
                "k" => i.saturating_sub(1),
                "g" => 0,
                _ => e.steps.len() - 1,
            };
            let key = format!("step-{}", e.steps[next].id);
            checklist::select_step(s, id, next);
            focus(tx, key);
            return true;
        }
        let nav: Vec<_> = list
            .iter()
            .enumerate()
            .filter(|(_, c)| c.edit.as_deref() != Some(c.key.as_str()))
            .collect();
        if nav.is_empty() {
            return true;
        }
        let at = nav.iter().position(|(i, _)| *i == at).unwrap_or(0);
        let next = match input {
            "j" => (at + 1).min(nav.len() - 1),
            "k" => at.saturating_sub(1),
            "g" => 0,
            _ => nav.len() - 1,
        };
        focus(tx, nav[next].1.key.clone());
        return true;
    }
    if input == "l" {
        if let Some(first) = list
            .iter()
            .find(|c| c.edit.as_deref() != Some(c.key.as_str()))
        {
            focus(tx, first.key.clone());
            return true;
        }
    }
    if input == "i" {
        let target = position.and_then(|i| list[i].edit.clone()).or_else(|| {
            if question_controls(&row) && position.is_some() {
                None
            } else {
                list.iter().find_map(|c| c.edit.clone())
            }
        });
        if let Some(target) = target {
            if let Some(index) = current_step(e, tx.focused()) {
                let e = entry(s, id);
                e.selected_step = index;
                e.step_note_open = true;
            }
            entry(s, id).edit_origin = position.map(|i| list[i].key.clone());
            focus(tx, target);
            return true;
        }
    }
    if matches!(input, "d" | "u" | "-" | "w")
        && !e.busy
        && !e.settled
        && !e.uncertain
        && str_at(&row["card"], "kind") == "checklist"
        && !e.followup
    {
        if let Some(i) = current_step(e, tx.focused()) {
            if input == "w" {
                save_step(s, id, i);
            } else {
                set_step(
                    s,
                    id,
                    i,
                    match input {
                        "d" => "done",
                        "u" => "unable",
                        _ => "open",
                    },
                );
            }
            return true;
        }
    }
    false
}

pub fn key_hints(s: &State) -> Vec<(&'static str, &'static str)> {
    let Some(row) = s.selected_row() else {
        return Vec::new();
    };
    let Some(e) = s.cards.entries.get(str_at(row, "id")) else {
        return Vec::new();
    };
    let mut hints = Vec::new();
    let editable = !e.busy && !e.settled && !e.uncertain;
    let checklist = str_at(&row["card"], "kind") == "checklist" && !e.followup;
    let has_fields = question_fields(row).next().is_some();
    let has_steps = !e.steps.is_empty();
    let ack = str_at(row, "priority") == "ack" && str_at(row, "disposition") == "open";
    let has_editor = editable
        && if question_controls(row) {
            !bundle_questions::locked(row, e)
                && question_fields(row).any(|spec| {
                    !e.bundle.answered(str_at(spec, "key")) && custom_question(row, spec)
                })
        } else if checklist {
            has_steps
        } else {
            !ack
        };
    let available = actions(row, e);
    if has_editor
        || editable && (has_fields || checklist && has_steps)
        || can_send(row, e)
        || !available.is_empty()
        || !e.busy && str_at(&row["card"], "kind") == "review"
        || !e.busy
            && row["card"]["evidence"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
    {
        hints.push(("l", "Focus card controls"));
    }
    if has_editor {
        hints.push(("i", "Edit private answer / note"));
    }
    if !e.busy && !e.settled && !e.uncertain && e.focused_step.is_some() {
        hints.extend([("d", "Step done"), ("u", "Step unable"), ("-", "Step open")]);
        if e.focused_step
            .and_then(|i| e.steps.get(i))
            .is_some_and(|step| checklist_writes::needs_save(e, step))
        {
            hints.push(("w", "Save selected step"));
        }
    }
    hints.extend(available.into_iter().map(|(key, label, _)| {
        (
            match key {
                "retry-save" => "Ctrl-X w",
                "retry-load" => "Ctrl-X r",
                "inspect" => "I",
                _ => key,
            },
            label,
        )
    }));
    hints
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime(mut s: State) -> rune::Runtime<State> {
        s.demo = true;
        select(&mut s);
        let mut ui =
            rune::Runtime::new(s, crate::ui::view, (1080., 760.), rune::Env::new(false, 1.));
        ui.frame(0.);
        press(&mut ui, rune::Key::Tab);
        ui
    }
    fn press(ui: &mut rune::Runtime<State>, key: rune::Key) {
        ui.key(rune::KeyEvent {
            key,
            mods: Default::default(),
        });
        ui.frame(1. / 60.);
    }
    fn key(ui: &mut rune::Runtime<State>, key: &str) {
        press(ui, rune::Key::Text(key.into()));
    }
    fn command_enter(ui: &mut rune::Runtime<State>) {
        ui.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: rune::Mods {
                cmd: true,
                logo: true,
                ..Default::default()
            },
        });
        ui.frame(1. / 60.);
    }
    fn editor(ui: &rune::Runtime<State>) -> &Editor {
        &ui.state.cards.entries[ui.state.selected.as_ref().unwrap()]
    }
    fn basic(kind: &str, priority: &str) -> State {
        let mut s = State::default();
        s.selected = Some("test".into());
        s.rows = vec![json!({"id":"test","revision":1,"source":"message",
            "priority":priority,"disposition":"open","card":{"kind":kind}})];
        s
    }

    #[test]
    fn decision_navigation_selection_edit_and_explicit_send() {
        let mut s = State::default();
        crate::ui::fixture(&mut s);
        let mut ui = runtime(s);
        key(&mut ui, "l");
        assert_eq!(ui.presented_focus_key(), Some("choice-0"));
        key(&mut ui, "j");
        assert_eq!(ui.presented_focus_key(), Some("choice-1"));
        press(&mut ui, rune::Key::Enter);
        assert_eq!(editor(&ui).choice.as_deref(), Some("Keep build 183"));
        assert!(!editor(&ui).settled);
        key(&mut ui, "i");
        assert!(ui.state.editing);
        assert_eq!(
            ui.presented_focus_key(),
            Some(format!("reply-{}", ui.state.selected.as_ref().unwrap()).as_str())
        );
        key(&mut ui, "j");
        assert_eq!(
            editor(&ui).text.text,
            "j",
            "focus {:?}, status {}",
            ui.presented_focus_key(),
            editor(&ui).status
        );
        press(&mut ui, rune::Key::Escape);
        assert_eq!(ui.presented_focus_key(), Some("choice-1"));
        assert!(!ui.state.editing);
        command_enter(&mut ui);
        assert!(editor(&ui).status.contains("Preview only"));
    }

    #[test]
    fn checklist_moves_steps_and_escape_saves_the_same_selected_step() {
        let mut s = State::default();
        crate::ui::fixture_checklist(&mut s);
        let mut ui = runtime(s);
        key(&mut ui, "l");
        key(&mut ui, "j");
        let second = editor(&ui).steps[1].id.clone();
        assert_eq!(
            ui.presented_focus_key(),
            Some(format!("step-{second}").as_str())
        );
        key(&mut ui, "u");
        assert!(key_hints(&ui.state).iter().any(|(key, _)| *key == "w"));
        assert_eq!(editor(&ui).steps[1].state, "unable");
        assert_eq!(editor(&ui).steps[0].state, "open");
        key(&mut ui, "i");
        key(&mut ui, "reason");
        press(&mut ui, rune::Key::Escape);
        assert_eq!(
            ui.presented_focus_key(),
            Some(format!("step-{second}").as_str())
        );
        key(&mut ui, "w");
        assert!(editor(&ui).status.contains("Preview only"));
        assert_eq!(editor(&ui).steps[1].note.text, "reason");
        assert!(can_send(ui.state.selected_row().unwrap(), editor(&ui)));
        key(&mut ui, "-");
        assert_eq!(editor(&ui).steps[1].state, "open");
        key(&mut ui, "d");
        assert_eq!(editor(&ui).steps[1].state, "done");
        key(&mut ui, "g");
        assert_eq!(ui.presented_focus_key(), Some("step-local"));
    }

    #[test]
    fn native_options_and_custom_fields_are_private_and_not_navigation() {
        let mut s = basic("question", "blocking");
        s.rows[0]["source"] = json!("native");
        s.rows[0]["fields"] = json!([
            {"key":"one","title":"One","type":"string","options":[{"label":"A","value":"wire"}]},
            {"key":"two","title":"Two","type":"multiselect","custom":true,
             "options":[{"label":"B","value":"b"},{"label":"C","value":"c"}]}
        ]);
        let mut ui = runtime(s);
        key(&mut ui, "l");
        assert_eq!(ui.presented_focus_key(), Some("card-field-0-option-0"));
        press(&mut ui, rune::Key::Enter);
        assert_eq!(editor(&ui).fields["one"].picks, ["wire"]);
        key(&mut ui, "j");
        press(&mut ui, rune::Key::Enter);
        key(&mut ui, "j");
        press(&mut ui, rune::Key::Enter);
        assert_eq!(editor(&ui).fields["two"].picks, ["b", "c"]);
        key(&mut ui, "i");
        key(&mut ui, "jk");
        assert_eq!(editor(&ui).fields["two"].custom.text, "jk");
        assert!(editor(&ui).status.is_empty());
        press(&mut ui, rune::Key::Escape);
        assert_eq!(ui.presented_focus_key(), Some("card-field-1-option-1"));
        assert!(can_send(ui.state.selected_row().unwrap(), editor(&ui)));
    }

    #[test]
    fn bundled_questions_reuse_native_controls_and_send_only_unsent_fields() {
        let mut s = basic("decision", "async");
        s.rows[0]["card"]["questions"] = json!([
            {"key":"attend","title":"Attend?","options":[{"label":"Yes","value":"yes"},{"label":"No","value":"no"}]},
            {"key":"topic","title":"Topic?"},
            {"key":"notes","title":"Anything else?","required":false}
        ]);
        let mut ui = runtime(s);
        let (backend, requests, _) = crate::backend::Backend::test_channels();
        ui.state.test_history_backend(backend);
        ui.state.demo = false;
        bundle_questions::refresh(&mut ui.state, "test");
        let (get, request) = requests.try_recv().unwrap();
        assert_eq!(request["method"], "questions.get");
        received(
            &mut ui.state,
            get,
            "questions.get",
            Ok(json!({"revision":1,"disposition":"open","answers":[]})),
        );
        ui.frame(1. / 60.);
        key(&mut ui, "l");
        assert_eq!(ui.presented_focus_key(), Some("card-field-0-option-0"));
        press(&mut ui, rune::Key::Enter);
        assert!(requests.try_recv().is_err(), "picking must not send");
        assert!(can_send(ui.state.selected_row().unwrap(), editor(&ui)));
        command_enter(&mut ui);
        let (send_id, request) = requests.try_recv().unwrap();
        assert_eq!(request["method"], "questions.send");
        assert_eq!(
            request["params"]["answers"],
            json!([{"key":"attend","value":"yes"}])
        );
        received(
            &mut ui.state,
            send_id,
            "questions.send",
            Ok(json!({"kind":"followup","status":"admitted"})),
        );
        let (get, _) = requests
            .try_iter()
            .find(|(_, request)| request["method"] == "questions.get")
            .unwrap();
        received(
            &mut ui.state,
            get,
            "questions.get",
            Ok(
                json!({"revision":1,"disposition":"open","answers":[{"key":"attend","value":"yes","status":"admitted"}]}),
            ),
        );
        assert_eq!(editor(&ui).fields["attend"].picks, ["yes"]);
        assert!(!can_send(ui.state.selected_row().unwrap(), editor(&ui)));
        assert!(!controls(ui.state.selected_row().unwrap(), editor(&ui))
            .iter()
            .any(|control| control.key.starts_with("card-field-0") || control.key == "reply-test"));
        ui.frame(1. / 60.);
        if ui.presented_focus_key() == Some("reader-scroll") {
            press(&mut ui, rune::Key::Escape);
        }
        key(&mut ui, "l");
        if ui.presented_focus_key() == Some("reader-pane") {
            key(&mut ui, "l");
        }
        assert_eq!(ui.presented_focus_key(), Some("card-field-1"));
        key(&mut ui, "i");
        key(&mut ui, "Captain and crew");
        assert_eq!(editor(&ui).fields["topic"].custom.text, "Captain and crew");
        command_enter(&mut ui);
        let (_, request) = requests
            .try_iter()
            .find(|(_, request)| request["method"] == "questions.send")
            .expect("custom answer submission");
        assert_eq!(
            request["params"]["answers"],
            json!([{"key":"topic","value":"Captain and crew","custom":true}])
        );
    }

    #[test]
    fn empty_questions_ack_followup_and_disabled_send() {
        for kind in ["question", "fyi"] {
            let mut s = basic(kind, "async");
            if kind == "fyi" {
                s.rows[0]["disposition"] = json!("answered");
            }
            let mut ui = runtime(s);
            key(&mut ui, "s");
            assert!(editor(&ui).status.is_empty());
            key(&mut ui, "i");
            key(&mut ui, "s");
            key(&mut ui, "s");
            press(&mut ui, rune::Key::Enter);
            assert_eq!(editor(&ui).text.text, "ss\n");
            assert!(editor(&ui).status.is_empty());
            assert!(!editor(&ui).settled);
            press(&mut ui, rune::Key::Escape);
            key(&mut ui, "s");
            assert!(
                editor(&ui).status.is_empty(),
                "bare s must not send a ready reply"
            );
            command_enter(&mut ui);
            assert!(
                editor(&ui).status.contains("Preview only"),
                "focus {:?}, status {}",
                ui.presented_focus_key(),
                editor(&ui).status
            );
        }
        let mut ui = runtime(basic("review", "ack"));
        key(&mut ui, "s");
        assert!(editor(&ui).status.is_empty(), "bare s must not acknowledge");
        assert!(!key_hints(&ui.state).iter().any(|(k, _)| *k == "s"));
        command_enter(&mut ui);
        assert!(editor(&ui).status.contains("Preview only"));
        let id = ui.state.selected.clone().unwrap();
        for flag in ["busy", "settled", "uncertain"] {
            let e = entry(&mut ui.state, &id);
            e.busy = flag == "busy";
            e.settled = flag == "settled";
            e.uncertain = flag == "uncertain";
            e.status.clear();
            assert!(!can_send(ui.state.selected_row().unwrap(), editor(&ui)));
        }
    }

    #[test]
    fn evidence_review_recovery_and_annotation_have_explicit_actions() {
        let mut s = basic("review", "async");
        s.rows[0]["body"] = json!("Card body");
        s.rows[0]["card"]["evidence"] = json!((0..30)
            .map(|i| json!({"caption":format!("Evidence {i}"),"kind":"image","source":"file.png"}))
            .collect::<Vec<_>>());
        let mut ui = runtime(s);
        let keys = key_hints(&ui.state);
        assert!(!keys.iter().any(|(key, _)| matches!(*key, "e" | "v")));
        for action in ["e", "v"] {
            key(&mut ui, action);
            assert!(editor(&ui).status.is_empty());
        }
        key(&mut ui, "l");
        assert_eq!(ui.presented_focus_key(), Some("card-evidence-0"));
        press(&mut ui, rune::Key::Enter);
        assert!(editor(&ui).status.contains("Preview only"));
        let id = ui.state.selected.clone().unwrap();
        entry(&mut ui.state, &id).status.clear();
        ui.state.rows[0]["revision"] = json!(2);
        key(&mut ui, "=");
        assert_eq!(editor(&ui).revision, 2);
        key(&mut ui, "a");
        assert!(editor(&ui).status.contains("Preview only"));
        entry(&mut ui.state, &id).read_error = Some("draft.get".into());
        assert!(key_hints(&ui.state).iter().any(|(k, _)| *k == "Ctrl-X r"));
        ui.key(rune::KeyEvent {
            key: rune::Key::Text("x".into()),
            mods: rune::Mods {
                ctrl: true,
                ..Default::default()
            },
        });
        ui.frame(1. / 60.);
        key(&mut ui, "r");
        assert!(editor(&ui).status.contains("Preview only"));
    }

    #[test]
    fn queue_navigation_is_not_consumed_and_arbitrary_controls_have_unique_keys() {
        let mut s = basic("decision", "async");
        s.demo = true;
        s.rows[0]["card"]["choices"] = json!((0..200)
            .map(|i| json!({"label":format!("Choice {i}")}))
            .collect::<Vec<_>>());
        select(&mut s);
        for input in ["j", "k", "g", "G", "w", "d"] {
            assert!(!keyboard(&mut s, input, &mut rune::Tx::default()));
        }
        let e = &s.cards.entries["test"];
        let keys = controls(&s.rows[0], e);
        let unique: std::collections::HashSet<_> = keys.iter().map(|c| &c.key).collect();
        assert_eq!(keys.len(), unique.len());
        assert!(keys.iter().any(|c| c.key == "choice-199"));
    }

    #[test]
    fn markdown_links_are_keyboard_accessible_and_preview_only() {
        let mut s = basic("question", "async");
        s.rows[0]["card"]["brief"] = json!("Read [documentation](https://example.com/docs).");
        let mut ui = runtime(s);
        for _ in 0..40 {
            if ui
                .presented_focus_key()
                .is_some_and(|k| k.contains("https://example.com/docs"))
            {
                break;
            }
            press(&mut ui, rune::Key::Tab);
        }
        press(&mut ui, rune::Key::Enter);
        assert_eq!(ui.state.notice, "Preview link: https://example.com/docs");
        for url in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "opencode://session",
            "/local",
        ] {
            open_markdown_link(&mut ui.state, Some("test"), url, &mut rune::Tx::default());
            assert!(ui.state.notice.starts_with("Link not opened:"));
        }
    }

    #[test]
    fn ready_summary_revision_guard_and_retry_availability() {
        let mut s = State::default();
        crate::ui::fixture_checklist(&mut s);
        let mut ui = runtime(s);
        let id = ui.state.selected.clone().unwrap();
        for step in &mut entry(&mut ui.state, &id).steps {
            step.state = "done".into();
            step.dirty = false;
        }
        assert!(can_send(ui.state.selected_row().unwrap(), editor(&ui)));
        let before = editor(&ui).status.clone();
        key(&mut ui, "s");
        assert_eq!(
            editor(&ui).status,
            before,
            "bare s must not send a ready checklist"
        );
        command_enter(&mut ui);
        assert!(editor(&ui).status.contains("Preview only"));
        let row = ui
            .state
            .rows
            .iter_mut()
            .find(|row| row["id"] == id)
            .unwrap();
        row["revision"] = json!(2);
        assert!(!can_send(ui.state.selected_row().unwrap(), editor(&ui)));
        key(&mut ui, "=");
        assert_eq!(editor(&ui).revision, 2);
        let mut ui = runtime(basic("question", "async"));
        let e = entry(&mut ui.state, "test");
        e.generation = 1;
        assert!(key_hints(&ui.state).iter().any(|(k, _)| *k == "Ctrl-X w"));
        entry(&mut ui.state, "test").uncertain = true;
        let hints = key_hints(&ui.state);
        assert!(hints.iter().any(|(k, _)| *k == "I"));
        assert!(!hints.iter().any(|(k, _)| *k == "Ctrl-X w"));
    }
}
