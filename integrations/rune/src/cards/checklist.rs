use super::*;
use crate::graphite::{CLEAR, OK, SIGNAL};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Intent {
    Progress,
    Final,
}

impl Intent {
    pub(super) fn wire(self) -> &'static str {
        match self {
            Self::Progress => "progress",
            Self::Final => "final",
        }
    }

    fn heading(self) -> &'static str {
        match self {
            Self::Progress => "Checklist progress (not finished):",
            Self::Final => "Checklist finished:",
        }
    }
}

pub(super) fn open(row: &Value, e: &Editor) -> bool {
    str_at(&row["card"], "kind") == "checklist" && !e.followup
}

fn counts(e: &Editor) -> (usize, usize) {
    let done = e.steps.iter().filter(|step| step.state == "done").count();
    let unable = e.steps.iter().filter(|step| step.state == "unable").count();
    (done, unable)
}

pub(super) fn intent(e: &Editor) -> Intent {
    let (done, unable) = counts(e);
    if done + unable > 0 && done + unable == e.steps.len() {
        Intent::Final
    } else {
        Intent::Progress
    }
}

pub(super) fn fingerprint(e: &Editor) -> String {
    // Same UTF-8 JSON tuples as checklistFingerprint on the service; IDs may
    // be source-qualified by the bridge and aren't part of the delivered text.
    let steps: Vec<_> = e
        .steps
        .iter()
        .map(|step| {
            (
                &step.label,
                &step.state,
                checklist_writes::trim_note(&step.note.text),
            )
        })
        .collect();
    format!("{:x}", Sha256::digest(serde_json::to_vec(&steps).unwrap()))
}

fn matches_last_progress(e: &Editor) -> bool {
    e.last_progress
        .as_ref()
        .is_some_and(|last| *last == fingerprint(e))
}

pub(super) fn has_progress(e: &Editor) -> bool {
    if !e.text.text.trim().is_empty() {
        return true;
    }
    if e.last_progress.is_some() {
        return !matches_last_progress(e);
    }
    e.steps.iter().any(|step| {
        step.state != "open" || !checklist_writes::trim_note(&step.note.text).is_empty()
    })
}

pub(super) fn summary(e: &Editor, intent: Intent, message: &str) -> String {
    let mut result = intent.heading().to_owned();
    for step in &e.steps {
        let state = match step.state.as_str() {
            "done" => "Done",
            "unable" => "Unable",
            _ => "Open",
        };
        result.push_str(&format!("\n- {state}: {}", step.label));
        let note = checklist_writes::trim_note(&step.note.text);
        if !note.is_empty() {
            result.push_str(" — ");
            result.push_str(note);
        }
    }
    if !message.trim().is_empty() {
        result.push_str("\n\n");
        result.push_str(message);
    }
    result
}

pub(crate) fn reply_intent(reply: &Value) -> Option<&'static str> {
    let body = str_at(reply, "text");
    match str_at(reply, "kind") {
        "answer" if body.starts_with(Intent::Final.heading()) => Some("final"),
        "followup" if body.starts_with(Intent::Progress.heading()) => Some("progress"),
        _ => None,
    }
}

fn latest_final_reply(s: &State, row: &Value) -> Option<Value> {
    row["replyPreview"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(
            s.history
                .iter()
                .filter(|entry| entry["messageID"] == row["messageID"])
                .map(|entry| &entry["activity"]["reply"]),
        )
        .filter(|reply| {
            reply_intent(reply) == Some("final")
                && matches!(
                    str_at(reply, "status"),
                    "admitted" | "pending" | "undeliverable"
                )
                && reply["revision"] == row["revision"]
        })
        .max_by_key(|reply| reply["at"].as_i64())
        .cloned()
}

fn time(reply: &Value) -> Option<String> {
    let millis = reply["deliveredAt"]
        .as_i64()
        .or_else(|| reply["at"].as_i64())?;
    let at = chrono::DateTime::from_timestamp_millis(millis)?;
    Some(at.with_timezone(&chrono::Local).format("%H:%M").to_string())
}

pub(super) struct Recovery {
    pub(super) token: &'static str,
    lead: &'static str,
    pub(super) link: &'static str,
    tone: crate::graphite::Tone,
}

pub(super) fn recovery(row: &Value, e: &Editor) -> Option<Recovery> {
    if e.busy {
        return None;
    }
    let (token, lead, link, tone) = if e.uncertain_send {
        ("inspect", "May not have arrived.", "Check again", SIGNAL)
    } else if e.read_error.is_some() {
        (
            "retry-load",
            "Could not load the checklist.",
            "Retry",
            DANGER,
        )
    } else if e.failed_step.is_some() && revision(row) == e.revision {
        ("retry-steps", "A step was not saved.", "Retry", DANGER)
    } else if e.checklist_writes.draft_failed && !e.autosaving {
        ("retry-save", "The draft was not saved.", "Retry", DANGER)
    } else {
        return None;
    };
    Some(Recovery {
        token,
        lead,
        link,
        tone,
    })
}

pub(super) fn recovery_ready(e: &Editor) -> bool {
    !e.checklist_writes.reading && !e.checking_delivery
}

pub(super) fn recovery_view(row: &Value, e: &Editor) -> Option<El> {
    let recovery = recovery(row, e)?;
    Some(
        rune::row()
            .key("composer-feedback")
            .center_y()
            .min_w(0.)
            .gap(4.)
            .child(
                text(recovery.lead)
                    .role("status")
                    .font(TextStyle::new(12., 400.).lh(16.))
                    .color(paint(recovery.tone))
                    .truncate(),
            )
            .child(
                rune::row()
                    .key("checklist-recovery-link")
                    .center_y()
                    .h(18.)
                    .child(
                        rune::rich(
                            recovery.link,
                            vec![rune::Span::new(0, recovery.link.len())
                                .underline(paint(recovery.tone))],
                        )
                        .font(TextStyle::new(12., 400.).lh(16.))
                        .color(paint(recovery.tone)),
                    )
                    .role("link")
                    .label(recovery.link)
                    .help(g::system_copy(&e.status))
                    .focusable(true)
                    .press_on_return()
                    .focus_ring(g::FOCUS_WIDTH, 2., g::paint(g::FOCUS))
                    .disabled(!recovery_ready(e))
                    .on_press(move |s: &mut State| keyboard::action(s, recovery.token)),
            ),
    )
}

/// Selection survives focus changes; switching notes never discards drafts.
pub(super) fn select_step(s: &mut State, id: &str, index: usize) {
    let e = entry(s, id);
    if index < e.steps.len() {
        e.selected_step = index;
    }
}

pub(super) fn checklist_view(
    mut body: El,
    s: &State,
    value: &Value,
    e: &Editor,
    id: &str,
    disabled: bool,
) -> El {
    let card = &value["card"];
    let closed = value["disposition"] != "open" && !e.uncertain_send || e.followup;
    let loading = e.steps.is_empty();
    let disabled = disabled || loading;
    let placeholders;
    let steps = if loading {
        placeholders = card["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|step| Step {
                id: str_at(step, "id").into(),
                label: str_at(step, "label").into(),
                state: String::new(),
                note: TextEdit::default(),
                state_dirty: false,
                dirty: false,
            })
            .collect::<Vec<_>>();
        placeholders.as_slice()
    } else {
        &e.steps
    };
    let selected = e.selected_step.min(steps.len().saturating_sub(1));
    let (done, unable) = counts(e);
    let resolved = done + unable;
    let result = closed.then(|| latest_final_reply(s, value)).flatten();
    let result_label = result.as_ref().map(|reply| match str_at(reply, "status") {
        "admitted" => time(reply).map_or_else(
            || "✓ Result sent".into(),
            |at| format!("✓ Result sent · {at}"),
        ),
        "pending" => "Result queued".into(),
        _ => "Result not delivered".into(),
    });
    body = body.child(
        row()
            .w_full()
            .center_y()
            .mt(14.)
            .gap(8.)
            .child(
                caption(
                    result_label.as_deref().unwrap_or(""),
                    match result.as_ref().map(|reply| str_at(reply, "status")) {
                        Some("admitted") => OK,
                        Some("pending") => SIGNAL,
                        Some(_) => DANGER,
                        None => META,
                    },
                )
                .h(15.)
                .key("checklist-result"),
            )
            .child(rune::el().grow(1.))
            .child(
                caption(
                    if loading {
                        "Loading…".to_owned()
                    } else {
                        format!("{resolved}/{}", steps.len())
                    },
                    META,
                )
                .h(15.)
                .key("checklist-count")
                .role("status")
                .label(if loading {
                    "Loading checklist progress".to_owned()
                } else {
                    format!("{resolved} of {} steps resolved", steps.len())
                })
                .help(if loading {
                    "Loading checklist progress"
                } else {
                    "Resolved steps: Done or Unable"
                }),
            ),
    );
    let mut progress = row().key("checklist-progress").w_full().gap(3.).h(3.);
    for step in steps {
        progress = progress.child(rune::el().grow(1.).h(3.).radius(1.5).fill(paint(
            match step.state.as_str() {
                "done" => OK,
                "unable" => SIGNAL,
                _ => HAIR,
            },
        )));
    }
    body = body.child(progress);
    let mut list = col()
        .key("checklist-steps")
        .w_full()
        .border(1., paint(HAIR))
        .radius(4.)
        .clip_rounded(4.)
        .fill(paint(PANEL));
    for (i, step) in steps.iter().enumerate() {
        let target = id.to_owned();
        let focus = id.to_owned();
        let (icon, state, tone) = match step.state.as_str() {
            "done" => ("M2.8 8.4 6.4 12 13.2 3.8", "Done", OK),
            "unable" => (
                "M3.2 3.2 12.8 12.8M8 1.8a6.2 6.2 0 1 0 0 12.4 6.2 6.2 0 1 0 0-12.4",
                "Unable",
                SIGNAL,
            ),
            "open" => (
                "M8 2.2a5.8 5.8 0 1 0 0 11.6 5.8 5.8 0 1 0 0-11.6",
                "Open",
                SECONDARY,
            ),
            _ => ("M8 2.5v3", "Loading", META),
        };
        let toggle = id.to_owned();
        let toggle_step = step.id.clone();
        let next = if step.state == "done" { "open" } else { "done" };
        let note = id.to_owned();
        let unable = id.to_owned();
        let unable_step = step.id.clone();
        let undo_unable = step.state == "unable";
        if i > 0 {
            list = list.child(rune::el().h(1.).ml(44.).mr(12.).fill(paint(HAIR)));
        }
        if closed {
            let glyph = rune::el()
                .size(16., 16.)
                .shape(rune::Shape::new().stroke_svg(icon, 1.5, rune::LineCap::Round, paint(tone)));
            let mut labels = col().grow(1.).min_w(0.).pl(2.).gap(2.).child(
                text(&step.label)
                    .font(TextStyle::new(13., 500.))
                    .color(ink())
                    .wrap(),
            );
            if !step.note.text.is_empty() {
                labels = labels.child(
                    text(&step.note.text)
                        .font(TextStyle::new(12., 400.))
                        .color(paint(SECONDARY))
                        .wrap()
                        .selectable(true),
                );
            }
            list = list.child(
                row()
                    .key(format!("checklist-result-step-{}", step.id))
                    .w_full()
                    .min_h(44.)
                    .px(10.)
                    .py(8.)
                    .gap(6.)
                    .center_y()
                    .child(rune::el().size(28., 28.).center().child(glyph))
                    .child(labels)
                    .child(caption(state, tone)),
            );
            continue;
        }
        let mut step_face = col().w_full().min_w(0.).gap(2.).child(
            text(&step.label)
                .font(TextStyle::new(13., 500.).lh(20.))
                .color(ink())
                .wrap()
                .w_full(),
        );
        if step.state == "unable"
            && !step.note.text.is_empty()
            && !(selected == i && e.step_note_open)
        {
            step_face = step_face.child(
                text(&step.note.text)
                    .font(TextStyle::new(12., 400.))
                    .color(paint(SECONDARY))
                    .wrap(),
            );
        }
        list = list.child(
            row()
                .w_full()
                .min_h(44.)
                .center_y()
                .px(10.)
                .gap(6.)
                .fill(paint(if i == selected { SEGMENT } else { CLEAR }))
                .child(
                    icon_button(
                        &format!("{state}; mark {next}"),
                        icon,
                        tone,
                        disabled,
                        move |s| {
                            toggle_state(s, &toggle, &toggle_step, "done");
                        },
                    )
                    .key(format!("step-toggle-{}", step.id)),
                )
                .child(
                    button_face(
                        &format!("{}: {state}", step.label),
                        step_face,
                        disabled,
                        move |s| select_step(s, &target, i),
                    )
                    .key(format!("step-{}", step.id))
                    .grow(1.)
                    .min_w(0.)
                    .min_h(44.)
                    .px(2.)
                    .py(8.)
                    .radius(0.)
                    .border(0., line())
                    .fill(paint(CLEAR))
                    .role("radio")
                    .checked(i == selected)
                    .on_focus_change(move |s: &mut State, focused, _| {
                        if focused {
                            select_step(s, &focus, i);
                        }
                        entry(s, &focus).focused_step = focused.then_some(i);
                    }),
                )
                .child(
                    mono(
                        if checklist_writes::needs_save(e, step) { "•" } else { "" },
                        12.,
                        META,
                    )
                    .w(8.),
                )
                .child(
                    icon_button(
                        &format!("Edit note for {}", step.label),
                        "M2.5 13.5 3.3 10 10.9 2.4a1.9 1.9 0 0 1 2.7 2.7L6 12.7l-3.5.8ZM9.5 3.8l2.7 2.7",
                        if step.note.text.is_empty() {
                            META
                        } else {
                            ACCENT
                        },
                        disabled,
                        move |s| {
                            let e = entry(s, &note);
                            e.step_note_open = !(e.selected_step == i && e.step_note_open);
                            e.selected_step = i;
                        },
                    )
                    .key(format!("step-edit-{}", step.id)),
                )
                .child(
                    icon_button(
                        &format!(
                            "{} unable: {}",
                            if undo_unable { "Clear" } else { "Mark" },
                            step.label
                        ),
                        "M3.2 3.2 12.8 12.8M8 1.8a6.2 6.2 0 1 0 0 12.4 6.2 6.2 0 1 0 0-12.4",
                        if undo_unable { SIGNAL } else { META },
                        disabled,
                        move |s| {
                            toggle_state(s, &unable, &unable_step, "unable");
                        },
                    )
                    .key(format!("step-unable-{}", step.id)),
                ),
        );
        if selected == i && e.step_note_open {
            list = list.child(note_view(step, e, id, i, loading, disabled));
        }
    }
    body = body.child(list);
    for step in &e.checklist_writes.removed_notes {
        body = body.child(prose(&format!(
            "Private draft for removed step “{}”: {}",
            step.label, step.note.text
        )));
    }
    body
}

fn toggle_state(s: &mut State, id: &str, step_id: &str, state: &str) {
    let steps = &s.cards.entries[id].steps;
    if let Some(i) = steps.iter().position(|step| step.id == step_id) {
        let next = if steps[i].state == state {
            "open"
        } else {
            state
        };
        select_step(s, id, i);
        set_step(s, id, i, next);
    }
}

fn icon_button(
    label: &str,
    path: &str,
    tone: crate::graphite::Tone,
    disabled: bool,
    action: impl Fn(&mut State) + 'static,
) -> El {
    let glyph = rune::el()
        .size(16., 16.)
        .shape(rune::Shape::new().stroke_svg(path, 1.5, rune::LineCap::Round, paint(tone)));
    button_face(label, glyph, disabled, action)
        .w(28.)
        .min_h(28.)
        .padding(3.)
        .center()
        .border(0., line())
        .fill(paint(CLEAR))
        .hover_fill(paint(SELECTED))
}

fn note_view(step: &Step, e: &Editor, id: &str, i: usize, loading: bool, disabled: bool) -> El {
    let save = id.to_owned();
    let failed = e.failed && e.failed_step.as_deref() == Some(step.id.as_str());
    let actions = row()
        .w_full()
        .center_y()
        .gap(6.)
        .child(
            text(if failed {
                "Save failed — your note is still here."
            } else {
                "Private until you send."
            })
            .font(TextStyle::new(11., 400.).lh(16.))
            .color(paint(if failed { DANGER } else { META }))
            .grow(1.)
            .min_w(0.)
            .wrap(),
        )
        .child(
            button(
                if failed { "Retry save" } else { "Save step" },
                disabled || !checklist_writes::needs_save(e, step),
                move |s| save_step(s, &save, i),
            )
            .key(format!("save-step-{}", step.id))
            .w(90.)
            .help(if failed {
                g::system_copy(&e.status)
            } else {
                "Save this step privately; nothing is sent.".to_owned()
            }),
        );
    let target = id.to_owned();
    let changed = id.to_owned();
    let enter = id.to_owned();
    let note_focus = id.to_owned();
    col()
        .key("checklist-inspector")
        .w_full()
        .min_w(0.)
        .gap(8.)
        .px(12.)
        .pb(10.)
        .fill(paint(PANEL))
        .child(
            text_input(&step.note, TextStyle::new(13., 400.).lh(20.))
                .key(format!("step-note-{}", step.id))
                .on_key_preview(keyboard::field_key)
                .on_focus_change(move |s: &mut State, focused, _| {
                    s.editing = focused;
                    entry(s, &note_focus).focused_step = focused.then_some(i);
                })
                .label(format!("Note for {}", step.label))
                .placeholder(
                    if loading {
                        "Loading saved progress…"
                    } else {
                        "Why couldn't you verify this?"
                    },
                    paint(META),
                )
                .w_full()
                .h(80.)
                .wrap()
                .scroll(rune::ScrollSpec::default())
                .px(12.)
                .py(8.)
                .border(1., line())
                .radius(4.)
                .fill(paint(WELL))
                .color(ink())
                .caret_color(accent())
                .selection_color(accent().alpha(0.26))
                .focus_ring(g::FOCUS_WIDTH, 2., g::paint(g::FOCUS))
                .disabled(disabled)
                .read_only(disabled)
                .on_edit(move |s: &mut State| &mut entry(s, &target).steps[i].note)
                .on_input_change(move |s: &mut State, _| {
                    let e = entry(s, &changed);
                    e.steps[i].dirty = true;
                })
                .on_submit(move |s: &mut State, _| {
                    let e = entry(s, &enter);
                    e.steps[i].note.insert("\n");
                    e.steps[i].dirty = true;
                }),
        )
        .child(actions)
}
