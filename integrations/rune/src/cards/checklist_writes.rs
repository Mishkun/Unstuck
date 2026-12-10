use super::*;
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Writes {
    queued: VecDeque<StepWrite>,
    active: Option<StepWrite>,
    submission: Option<Value>,
    pub(super) version: u64,
    pub(super) reading: bool,
    pub(super) reloading: bool,
    pub(super) draft_failed: bool,
    pub(super) removed_notes: Vec<Step>,
}

#[derive(PartialEq, Eq)]
struct StepWrite {
    id: String,
    state: Option<String>,
    note: Option<String>,
}

impl StepWrite {
    fn snapshot(step: &Step, note_valid: bool) -> Option<Self> {
        let state = step.state_dirty.then(|| step.state.clone());
        let note = (step.dirty && note_valid).then(|| step.note.text.clone());
        (state.is_some() || note.is_some()).then(|| Self {
            id: step.id.clone(),
            state,
            note,
        })
    }

    fn matches(&self, step: &Step) -> bool {
        (!step.state_dirty || self.state.as_deref() == Some(&step.state))
            && (!step.dirty || self.note.as_deref() == Some(&step.note.text))
    }

    fn confirmed_by(&self, saved: &Value) -> bool {
        self.state
            .as_deref()
            .is_none_or(|state| str_at(saved, "state") == state)
            && self
                .note
                .as_deref()
                .is_none_or(|note| str_at(saved, "note") == trim_note(note))
    }

    fn accept(&self, step: &mut Step, saved: &Value, next: Option<&Self>) {
        if self.state.as_deref() == Some(&step.state)
            && next.is_none_or(|write| write.state.is_none())
        {
            step.state_dirty = false;
        }
        if self.note.as_deref() == Some(&step.note.text)
            && next.is_none_or(|write| write.note.is_none())
        {
            accept_note(step, saved);
            step.dirty = false;
        }
    }
}

// The service normalizes notes with JavaScript String.trim().
pub(super) fn trim_note(note: &str) -> &str {
    note.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

impl Writes {
    fn desired(&self, id: &str) -> Option<&StepWrite> {
        self.queued
            .iter()
            .find(|write| write.id == id)
            .or_else(|| self.active.as_ref().filter(|write| write.id == id))
    }

    pub(super) fn pending(&self) -> bool {
        self.active.is_some() || !self.queued.is_empty()
    }

    pub(super) fn in_flight(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn can_refresh(&self) -> bool {
        !self.reading && !self.pending()
    }

    pub(super) fn waiting_to_send(&self) -> bool {
        self.submission.is_some()
    }
}

pub(super) fn can_submit(row: &Value, e: &Editor) -> bool {
    revision(row) == e.revision
        && e.failed_step.is_none()
        && e.read_error.is_none()
        && !e.checklist_writes.reloading
        && !e.checklist_writes.draft_failed
        && e.steps
            .iter()
            .all(|step| !step.dirty || step.note.text.encode_utf16().count() <= 2000)
}

pub(super) fn needs_save(e: &Editor, step: &Step) -> bool {
    step.is_dirty()
        && (e.failed_step.as_deref() == Some(&step.id)
            || e.checklist_writes
                .desired(&step.id)
                .is_none_or(|write| !write.matches(step)))
}

pub(super) fn queue(s: &mut State, id: &str, i: usize) -> bool {
    let e = entry(s, id);
    let step = &e.steps[i];
    let note_valid = !step.dirty || step.note.text.encode_utf16().count() <= 2000;
    if !note_valid {
        e.status = "Step notes must be 2,000 characters or fewer.".into();
    }
    let Some(write) = StepWrite::snapshot(step, note_valid) else {
        return false;
    };
    if s.demo {
        entry(s, id).status = "Preview only — nothing saved or sent.".into();
        return false;
    }
    enqueue(&mut entry(s, id).checklist_writes, write);
    pump(s, id);
    true
}

fn enqueue(writes: &mut Writes, write: StepWrite) {
    if let Some(i) = writes
        .queued
        .iter()
        .position(|queued| queued.id == write.id)
    {
        if writes.active.as_ref() == Some(&write) {
            writes.queued.remove(i);
        } else {
            writes.queued[i] = write;
        }
    } else if writes.active.as_ref() != Some(&write) {
        writes.queued.push_back(write);
    }
    writes.version += 1;
}

pub(super) fn retry(s: &mut State, id: &str) {
    let e = entry(s, id);
    if e.busy || e.checklist_writes.reading {
        return;
    }
    if e.uncertain {
        // Verify a write whose receipt was lost before retrying it.
        dispatch_to(s, id, "checklist.get", json!({"messageID":id}), false);
        return;
    }
    e.failed_step = None;
    e.failed = false;
    e.status.clear();
    pump(s, id);
}

pub(super) fn submit(s: &mut State, id: &str, params: Value) {
    if s.demo {
        s.notice = "Preview only — nothing saved or sent.".into();
        entry(s, id).status = s.notice.clone();
        return;
    }
    let e = entry(s, id);
    for step in &e.steps {
        if needs_save(e, step)
            && let Some(write) = StepWrite::snapshot(step, true)
        {
            enqueue(&mut e.checklist_writes, write);
        }
    }
    // Keep the intent and message from the click, even if selection changes
    // while the private writes drain.
    e.checklist_writes.submission = Some(params);
    e.busy = true;
    autosave(s, id);
    pump(s, id);
}

pub(super) fn draft_received(s: &mut State, id: &str, saved: bool) {
    let e = entry(s, id);
    e.checklist_writes.draft_failed = !saved;
    if saved {
        autosave(s, id);
        pump(s, id);
    } else if e.checklist_writes.submission.take().is_some() {
        e.busy = false;
    }
}

fn pump(s: &mut State, id: &str) {
    let e = &s.cards.entries[id];
    if e.checklist_writes.active.is_some() || e.failed_step.is_some() || e.uncertain {
        return;
    }
    let target = s.rows.iter().find(|row| str_at(row, "id") == id);
    if !target.is_some_and(|row| revision(row) == e.revision && answerable(row)) {
        if let Some(write) = entry(s, id).checklist_writes.queued.front() {
            let step = write.id.clone();
            fail(
                s,
                id,
                step,
                "Checklist changed. Review it before retrying.",
                false,
            );
        } else if entry(s, id).checklist_writes.submission.take().is_some() {
            reload_changed_checklist(s, id);
        }
        return;
    }
    let e = entry(s, id);
    if let Some(write) = e.checklist_writes.queued.pop_front() {
        let mut patch = json!({});
        if let Some(state) = &write.state {
            patch["state"] = json!(state);
        }
        if let Some(note) = &write.note {
            patch["note"] = json!(note);
        }
        let params = json!({"messageID":id,"stepID":write.id,"patch":patch});
        let step = write.id.clone();
        e.checklist_writes.active = Some(write);
        if !try_dispatch_to(s, id, "checklist.set", params, true) {
            fail(s, id, step, "Could not start the step save.", false);
        }
    } else if !e.autosaving
        && let Some(params) = e.checklist_writes.submission.take()
    {
        e.busy = false;
        if !try_dispatch_to(s, id, "checklist.send", params, true) {
            autosave(s, id);
        }
    }
}

fn fail(s: &mut State, id: &str, step: String, message: &str, unknown: bool) {
    let e = entry(s, id);
    let writes = &mut e.checklist_writes;
    writes.version += 1;
    if let Some(write) = writes.active.take() {
        if !writes.queued.iter().any(|next| next.id == write.id) {
            writes.queued.push_front(write);
        }
    }
    let cancelled = writes.submission.take().is_some();
    if cancelled {
        e.busy = false;
    }
    e.failed = true;
    e.failed_step = Some(step);
    e.uncertain = unknown;
    if cancelled {
        autosave(s, id);
    }
    entry(s, id).status = if cancelled {
        format!("Your message was not sent. {message}")
    } else {
        message.into()
    };
}

pub(super) fn received(s: &mut State, p: &Pending, result: Result<Value, String>) {
    let Some(e) = s.cards.entries.get_mut(&p.target) else {
        return;
    };
    let Some(write) = e
        .checklist_writes
        .active
        .as_ref()
        .filter(|write| p.step.as_deref() == Some(&write.id))
    else {
        return;
    };
    let saved = match result {
        Ok(value) => value["steps"]
            .as_array()
            .and_then(|steps| steps.iter().find(|step| str_at(step, "id") == write.id))
            .filter(|saved| write.confirmed_by(saved))
            .cloned()
            .ok_or("Step save was not confirmed. Inspect saved progress.".into()),
        Err(error) => Err(error),
    };
    match saved {
        Ok(saved) => {
            let write = e.checklist_writes.active.take().unwrap();
            e.checklist_writes.version += 1;
            let next = e.checklist_writes.desired(&write.id);
            if let Some(step) = e.steps.iter_mut().find(|step| step.id == write.id) {
                write.accept(step, &saved, next);
            }
            pump(s, &p.target);
        }
        Err(error) => {
            let step = write.id.clone();
            fail(s, &p.target, step, &error, p.mutation);
        }
    }
}

fn accept_note(step: &mut Step, saved: &Value) {
    let note = str_at(saved, "note");
    if note != step.note.text {
        step.note = edit(note);
    }
}

pub(super) fn merge_read(e: &mut Editor, p: &Pending, result: &Value) {
    let writes = &mut e.checklist_writes;
    if p.revision != e.revision
        || p.generation != writes.version
        || result["revision"]
            .as_u64()
            .is_some_and(|revision| revision != e.revision)
        || e.busy
    {
        return;
    }
    let Some(steps) = result["steps"].as_array() else {
        return;
    };
    if e.read_error.as_deref() == Some("checklist.get") {
        e.read_error = None;
    }
    e.last_progress = result["lastProgressFingerprint"]
        .as_str()
        .map(str::to_owned);
    writes.reloading = false;
    let selected = e.steps.get(e.selected_step).map(|step| step.id.clone());
    let focused = e
        .focused_step
        .and_then(|i| e.steps.get(i))
        .map(|step| step.id.clone());
    let mut old = std::mem::take(&mut e.steps);
    e.steps = steps
        .iter()
        .map(|saved| {
            let id = str_at(saved, "id");
            let mut step = old
                .iter()
                .position(|step| step.id == id)
                .map(|i| old.remove(i))
                .unwrap_or_else(|| Step {
                    id: id.into(),
                    label: String::new(),
                    state: String::new(),
                    note: TextEdit::default(),
                    state_dirty: false,
                    dirty: false,
                });
            let verified = writes
                .queued
                .iter()
                .position(|write| write.id == id && write.confirmed_by(saved))
                .map(|i| writes.queued.remove(i).unwrap());
            if let Some(write) = verified {
                write.accept(&mut step, saved, None);
            }
            if !step.state_dirty {
                step.state = str_at(saved, "state").into();
            }
            if !step.dirty {
                accept_note(&mut step, saved);
            }
            step.label = str_at(saved, "label").into();
            step
        })
        .collect();
    let mut removed_writes = false;
    for step in old {
        if let Some(i) = writes.queued.iter().position(|write| write.id == step.id) {
            writes.queued.remove(i);
            removed_writes = true;
        }
        if step.dirty && !step.note.text.is_empty() {
            writes.removed_notes.push(step);
        }
    }
    e.selected_step = selected
        .as_ref()
        .and_then(|id| e.steps.iter().position(|step| &step.id == id))
        .unwrap_or_else(|| e.selected_step.min(e.steps.len().saturating_sub(1)));
    e.focused_step = focused.and_then(|id| e.steps.iter().position(|step| step.id == id));
    if e.uncertain_send {
        e.status = "Delivery unconfirmed. Inspect the conversation before another send.".into();
    } else if e.failed_step.is_some() {
        e.uncertain = false;
        e.failed_step = writes.queued.front().map(|write| write.id.clone());
        e.failed = e.failed_step.is_some();
        e.status = if removed_writes {
            "Checklist changed. Removed steps cannot be saved."
        } else if e.failed {
            "Retry the remaining step saves. Send again if needed."
        } else {
            "Step progress confirmed. Send again if needed."
        }
        .into();
    }
}
