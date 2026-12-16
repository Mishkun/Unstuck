//! Card-owned editing state. IDs are opaque: never strip a federation owner.
//! Mutations are explicit, single-shot, and fenced by item + edit generation.
use std::collections::{BTreeMap, HashMap};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::graphite::{
    self as g, caption, mono, paint, ACCENT, BODY, DANGER, DISABLED, HAIR, LINE, META, OFF, PANEL,
    PRIMARY, SECONDARY, SEGMENT, SELECTED, TITLE, WELL,
};
use crate::ui::State;
use rune::{col, row, text, text_input, Color, Cx, El, TextEdit, TextStyle, Tx};
use serde_json::{json, Value};
pub(crate) mod annotation;
mod bundle_questions;
mod checklist;
mod checklist_writes;
pub(crate) mod composer;
mod goal;
mod keyboard;
use checklist::checklist_view;
pub(crate) use checklist::reply_intent as checklist_reply_intent;
mod selection;
pub(crate) use composer::{
    history_preview, history_thumbnail, preview_focus, reader_paste, reader_zone,
};
pub(crate) use selection::reader_selection;
#[cfg(test)]
mod delivery_tests;
#[cfg(test)]
mod image_tests;
#[cfg(test)]
mod render_tests;
pub use keyboard::{key_hints, keyboard};

#[derive(Default)]
pub struct Cards {
    entries: HashMap<String, Editor>,
    pending: HashMap<u64, Pending>,
    reader_quote: Option<(String, String)>,
    submitted: Vec<Value>,
    editor_target: Option<String>,
    preview: Option<(String, Vec<String>)>,
    focus_reply: Option<String>,
    sent_snapshots: composer::SentSnapshots,
}

/// Only explicit submissions enter this display cache. Never expose editor drafts.
pub(crate) fn submitted_history(cards: &Cards, thread: &str) -> Vec<Value> {
    cards
        .submitted
        .iter()
        .filter(|row| str_at(row, "threadID") == thread)
        .cloned()
        .collect()
}

fn submitted(s: &mut State, target: &str, payload: &Value) {
    let Some(row) = s.rows.iter().find(|row| str_at(row, "id") == target) else {
        return;
    };
    let at = s.now().timestamp_millis();
    let images: Vec<_> = payload["images"]
        .as_array()
        .into_iter()
        .flatten()
        .take(4)
        .map(composer::metadata)
        .collect();
    let text = str_at(payload, "text");
    let preview: String = text.chars().take(4096).collect();
    let value = json!({"messageID":row["messageID"],"threadID":row["threadID"],"revision":row["revision"],
        "createdAt":at,"activity":{"type":"reply","reply":{
            "id":format!("local:{}",str_at(payload,"requestID")),"requestID":payload["requestID"],
            "text":preview,"truncated":text.chars().count()>4096,"kind":payload["kind"],
            "choice":payload["choice"],"images":images,"at":at,"status":"sending"}}});
    s.cards.submitted.retain(|entry| {
        !(entry["messageID"] == value["messageID"]
            && entry["activity"]["reply"]["requestID"] == payload["requestID"])
    });
    s.cards.submitted.push(value);
    let excess = s.cards.submitted.len().saturating_sub(128);
    s.cards.submitted.drain(..excess);
    if let Some(e) = s.cards.entries.get(target) {
        s.cards.sent_snapshots.remember(e);
    }
    s.refresh_display_history();
}

fn reconcile_submission(
    s: &mut State,
    target: &str,
    request_id: &str,
    result: &Result<Value, String>,
    not_started: bool,
) {
    if let Some(entry) = s.cards.submitted.iter_mut().find(|row| {
        str_at(row, "messageID") == target
            && str_at(&row["activity"]["reply"], "requestID") == request_id
    }) {
        let reply = &mut entry["activity"]["reply"];
        match result {
            Ok(value) => {
                // Explicit allowlist: replies can contain base64 images.
                for key in ["id", "status", "at", "revision", "deliveredAt"] {
                    if !value[key].is_null() {
                        reply[key] = value[key].clone();
                    }
                }
                if let Some(text) = value["text"].as_str() {
                    reply["text"] = json!(text.chars().take(4096).collect::<String>());
                    reply["truncated"] = json!(text.chars().count() > 4096);
                }
                if value["status"].is_null() {
                    reply["status"] = json!("unknown");
                }
            }
            Err(_) => reply["status"] = json!(if not_started { "not_sent" } else { "unknown" }),
        }
    }
    s.refresh_display_history();
}

#[derive(Default)]
struct Editor {
    revision: u64,
    generation: u64,
    text: TextEdit,
    composer: composer::Composer,
    choice: Option<String>,
    submitting_reply: Option<ReplyDraft>,
    request_id: String,
    followup: bool,
    checklist: bool,
    persistent: bool,
    loaded: bool,
    autosaving: bool,
    saved_generation: u64,
    annotation: Option<annotation::Review>,
    busy: bool,
    settled: bool,
    uncertain: bool,
    status: String,
    failed: bool,
    delivery: Option<String>,
    failed_step: Option<String>,
    checklist_writes: checklist_writes::Writes,
    read_error: Option<String>,
    steps: Vec<Step>,
    fields: BTreeMap<String, Field>,
    bundle: bundle_questions::Progress,
    focused_step: Option<usize>,
    selected_step: usize,
    step_note_open: bool,
    last_progress: Option<String>,
    checklist_intent: Option<checklist::Intent>,
    uncertain_send: bool,
    checking_delivery: bool,
    recovering_failure: bool,
    edit_origin: Option<String>,
    goal_details: bool,
}

struct ReplyDraft {
    text: TextEdit,
    composer: composer::Composer,
    choice: Option<String>,
}

impl Editor {
    fn clear_submitted_reply(&mut self) {
        self.submitting_reply = Some(ReplyDraft {
            text: std::mem::take(&mut self.text),
            composer: std::mem::take(&mut self.composer),
            choice: self.choice.take(),
        });
    }

    fn finish_reply_submission(&mut self, restore: bool) {
        let Some(snapshot) = self.submitting_reply.take().filter(|_| restore) else {
            return;
        };
        let feedback = std::mem::replace(&mut self.text, snapshot.text);
        self.composer = snapshot.composer;
        self.choice = snapshot.choice;
        if !feedback.text.is_empty() {
            let end = self.text.text.len();
            self.text.set_selection(end, end);
            if end > 0 {
                self.text.insert("\n\n");
            }
            self.text.insert(&feedback.text);
        }
    }
}

struct Step {
    id: String,
    label: String,
    state: String,
    note: TextEdit,
    state_dirty: bool,
    dirty: bool,
}

impl Step {
    fn is_dirty(&self) -> bool {
        self.state_dirty || self.dirty
    }
}

#[derive(Default)]
struct Field {
    picks: Vec<String>,
    custom: TextEdit,
}

struct Pending {
    target: String,
    draft_id: String,
    generation: u64,
    revision: u64,
    mutation: bool,
    step: Option<String>,
}

fn str_at<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}
fn revision(row: &Value) -> u64 {
    row["revision"].as_u64().unwrap_or(1)
}
fn native(row: &Value) -> bool {
    str_at(row, "source") == "native"
}
/// Applies an OpenCode form field's `when` conditions to the current picks.
/// Hidden fields are neither shown, focused nor sent.
fn field_visible(spec: &Value, e: &Editor) -> bool {
    spec["when"].as_array().into_iter().flatten().all(|rule| {
        let picks = e
            .fields
            .get(str_at(rule, "key"))
            .map(|f| f.picks.as_slice())
            .unwrap_or_default();
        let value = rule["value"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| rule["value"].to_string());
        picks.contains(&value) != (str_at(rule, "op") == "neq")
    })
}
fn answerable(row: &Value) -> bool {
    str_at(row, "disposition") == "open" && matches!(str_at(row, "priority"), "blocking" | "async")
}
fn retryable_answer(row: &Value) -> bool {
    answerable(row) && matches!(str_at(&row["card"], "kind"), "" | "question" | "decision")
}
fn request_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "rune:{}:{}:{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}
fn edit(value: &str) -> TextEdit {
    let mut result = TextEdit::default();
    result.text = value.to_owned();
    result
}

pub fn select(s: &mut State) {
    s.editing = false;
    if s.cards.editor_target != s.selected {
        if let Some(previous) = s.cards.editor_target.take() {
            if let Some(e) = s.cards.entries.get_mut(&previous) {
                if !e.recovering_failure {
                    e.checking_delivery = false;
                }
                composer::clear_undo(e);
            }
        }
        s.cards.editor_target = s.selected.clone();
    }
    let Some(row) = s.selected_row().cloned() else {
        return;
    };
    if native(&row) && row["permission"].is_object() {
        return;
    }
    let id = str_at(&row, "id").to_owned();
    if s.cards.entries.contains_key(&id) {
        refresh_checklist(s);
        return;
    }
    let mut editor = Editor {
        revision: revision(&row),
        request_id: request_id(),
        followup: !answerable(&row),
        checklist: str_at(&row["card"], "kind") == "checklist" && answerable(&row),
        persistent: !question_controls(&row),
        ..Default::default()
    };
    for field in question_fields(&row) {
        editor
            .fields
            .insert(str_at(field, "key").to_owned(), Field::default());
    }
    if s.demo {
        editor.loaded = true;
        editor.steps = row["card"]["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|step| Step {
                id: str_at(step, "id").into(),
                label: str_at(step, "label").into(),
                state: step["state"].as_str().unwrap_or("open").into(),
                note: edit(str_at(step, "note")),
                state_dirty: false,
                dirty: false,
            })
            .collect();
        s.cards.entries.insert(id, editor);
        return;
    }
    s.cards.entries.insert(id, editor);
    if native(&row) {
        dispatch(
            s,
            "form.get",
            json!({"id": row["id"], "sessionID": row["sessionID"]}),
            false,
        );
    } else if bundle_questions::is_bundle(&row) {
        bundle_questions::refresh(s, str_at(&row, "id"));
    } else {
        dispatch(s, "draft.get", json!({"messageID": row["id"]}), false);
        if str_at(&row["card"], "kind") == "checklist" {
            dispatch(s, "checklist.get", json!({"messageID": row["id"]}), false);
        }
    }
}

pub(crate) fn retains_delivery_draft(s: &State, row: &Value) -> bool {
    str_at(row, "disposition") == "answered"
        && s.cards
            .entries
            .get(str_at(row, "id"))
            .is_some_and(|e| e.recovering_failure || e.uncertain_send)
}

fn restore_failed_reply(e: &mut Editor, saved: Option<&Value>) {
    let restored_id = saved
        .and_then(|draft| draft["requestID"].as_str())
        .filter(|id| !id.is_empty() && *id != e.request_id);
    if let Some(draft) = saved.filter(|draft| draft.is_object()) {
        composer::restore(e, draft);
        e.choice = draft["choice"].as_str().map(str::to_owned);
        e.followup = draft["kind"] == "followup";
    }
    e.request_id = restored_id.map_or_else(request_id, str::to_owned);
    e.settled = false;
    e.uncertain = false;
    e.uncertain_send = false;
    e.checking_delivery = false;
    e.autosaving = false;
    e.recovering_failure = false;
    e.loaded = true;
    e.read_error = None;
    e.failed = false;
    e.delivery = Some("undeliverable".into());
    e.status = "Draft restored".into();
    e.generation += 1;
    if restored_id.is_some() {
        e.saved_generation = e.generation;
    }
}

fn restore_failed_answer(s: &mut State, target: &str) {
    let demo = s.demo;
    let editor = entry(s, target);
    if editor.checking_delivery {
        return;
    }
    if !editor.recovering_failure {
        editor.generation += 1;
    }
    editor.recovering_failure = true;
    editor.uncertain_send = false;
    editor.uncertain = true;
    if !demo {
        let requested = try_dispatch_to(s, target, "draft.get", json!({"messageID":target}), false);
        entry(s, target).checking_delivery = requested;
    }
}

pub(crate) fn checked_reply_delivery(s: &mut State, thread: &str, rows: Option<&[Value]>) {
    let Some(row) = s.selected_row().filter(|row| row["threadID"] == thread) else {
        return;
    };
    let target = str_at(row, "id").to_owned();
    let message = row["messageID"].clone();
    let current_revision = revision(row);
    let can_reopen = str_at(row, "disposition") != "expired"
        && !row["replyPreview"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|reply| {
                reply["kind"] == "answer"
                    && reply["status"] == "admitted"
                    && reply["revision"] == current_revision
            });
    let Some(e) = s
        .cards
        .entries
        .get_mut(&target)
        .filter(|e| e.uncertain_send)
    else {
        return;
    };
    e.checking_delivery = false;
    let Some((authority, reply)) = rows.into_iter().flatten().find_map(|row| {
        let reply = &row["activity"]["reply"];
        (row["threadID"] == thread
            && row["messageID"] == message
            && row["activity"]["type"] == "reply"
            && reply["requestID"] == e.request_id
            && reply["revision"] == e.revision
            && (matches!(str_at(reply, "status"), "admitted" | "undeliverable")
                || e.checklist && reply["status"] == "pending"))
            .then_some((row, reply))
    }) else {
        return;
    };
    let was_answer = !e.followup;
    let checked_id = e.request_id.clone();
    if e.checklist {
        let generation = e.generation;
        accept_checklist_send(s, &target, generation, reply);
        reconcile_submission(s, &target, &checked_id, &Ok(reply.clone()), false);
        return;
    }
    let admitted = reply["status"] == "admitted";
    let reopen = !admitted
        && was_answer
        && can_reopen
        && retryable_answer(authority)
        && revision(authority) == current_revision
        && e.revision == current_revision;
    if !reopen {
        e.uncertain = false;
        e.uncertain_send = false;
        e.failed = false;
        e.settled = was_answer;
        e.status.clear();
        if admitted || !was_answer {
            e.delivery = reply["status"].as_str().map(str::to_owned);
            e.request_id = request_id();
            e.saved_generation = e.generation;
            e.text = TextEdit::default();
            e.composer = Default::default();
            e.choice = None;
        }
    }
    if (reopen || was_answer && admitted)
        && let Some(row) = s.rows.iter_mut().find(|r| r["id"] == target)
    {
        row["disposition"] = json!(if reopen { "open" } else { "answered" });
    }
    reconcile_submission(s, &target, &checked_id, &Ok(reply.clone()), false);
    if reopen {
        restore_failed_answer(s, &target);
    }
}

pub(crate) fn clear_delivery_check(s: &mut State) {
    if let Some(editor) = s
        .selected
        .as_ref()
        .and_then(|id| s.cards.entries.get_mut(id))
    {
        if !editor.recovering_failure {
            editor.checking_delivery = false;
        }
    }
}

fn dispatch(s: &mut State, method: &str, params: Value, mutation: bool) {
    let Some(target) = s.selected.clone() else {
        return;
    };
    dispatch_to(s, &target, method, params, mutation);
}

fn dispatch_to(s: &mut State, target: &str, method: &str, params: Value, mutation: bool) {
    try_dispatch_to(s, target, method, params, mutation);
}

pub fn refresh_checklist(s: &mut State) {
    let Some(row) = s.selected_row() else { return };
    if bundle_questions::is_bundle(row) {
        let id = str_at(row, "id").to_owned();
        bundle_questions::refresh(s, &id);
        return;
    }
    if str_at(&row["card"], "kind") != "checklist" {
        return;
    }
    let id = str_at(row, "id").to_owned();
    let open = answerable(row);
    let revision = revision(row);
    let Some(e) = s.cards.entries.get_mut(&id) else {
        return;
    };
    if e.busy || e.settled || e.uncertain || !e.checklist_writes.can_refresh() {
        return;
    }
    if e.checklist != open && (revision > e.revision || !open) {
        e.followup = !open;
        e.checklist = open;
        e.focused_step = None;
    }
    e.checklist_writes.reloading |= revision > e.revision;
    let reloading = e.checklist_writes.reloading;
    if (revision == e.revision || reloading)
        && !try_dispatch_to(s, &id, "checklist.get", json!({"messageID":id}), false)
        && reloading
    {
        entry(s, &id).read_error = Some("checklist.get".into());
    }
}

fn try_dispatch_to(
    s: &mut State,
    target: &str,
    method: &str,
    mut params: Value,
    mutation: bool,
) -> bool {
    if s.demo {
        entry(s, target).status = "Preview only — nothing saved or sent.".into();
        return false;
    }
    let Some(e) = s.cards.entries.get(target) else {
        return false;
    };
    if (mutation && e.busy && method != "checklist.set")
        || (method == "checklist.get" && e.checklist_writes.reading)
    {
        return false;
    }
    let pending = Pending {
        target: target.to_owned(),
        draft_id: e.request_id.clone(),
        generation: if method == "checklist.get" {
            e.checklist_writes.version
        } else if method == "questions.get" {
            e.bundle.version
        } else {
            e.generation
        },
        revision: e.revision,
        mutation,
        step: params["stepID"].as_str().map(str::to_owned),
    };
    if matches!(
        method,
        "reply" | "acknowledge" | "checklist.set" | "evidence.open"
    ) {
        params["expectedRevision"] = json!(e.revision);
    }
    let checklist_intent = (method == "checklist.send").then(|| {
        if params["expect"] == "final" {
            checklist::Intent::Final
        } else {
            checklist::Intent::Progress
        }
    });
    let submission = match method {
        "reply" => Some(params["draft"].clone()),
        "checklist.send" => {
            let intent = checklist_intent.unwrap();
            let kind = if intent == checklist::Intent::Final {
                "answer"
            } else {
                "followup"
            };
            let text = checklist::summary(e, intent, str_at(&params, "text"));
            Some(json!({"kind":kind,"text":text,"requestID":params["requestID"]}))
        }
        _ => None,
    };
    if let Some(id) = s.request(method, params) {
        s.cards.pending.insert(id, pending);
        if mutation && method != "checklist.set" {
            let e = s.cards.entries.get_mut(target).unwrap();
            e.busy = true;
            e.checklist_intent = checklist_intent;
            if checklist_intent.is_some() {
                e.checklist_writes.version += 1;
            }
            e.status = "Working…".into();
        }
        if method == "checklist.get" {
            entry(s, target).checklist_writes.reading = true;
        }
        if let Some(payload) = submission {
            submitted(s, target, &payload);
        }
        if method == "reply" {
            entry(s, target).clear_submitted_reply();
        }
        true
    } else {
        s.cards.entries.get_mut(target).unwrap().status =
            "Could not dispatch. Your edits are still here.".into();
        false
    }
}

fn changed(s: &mut State, id: &str) {
    let e = entry(s, id);
    e.generation += 1;
    if e.failed_step.is_none() {
        e.status.clear();
        e.failed = false;
    }
    autosave(s, id);
}

fn autosave(s: &mut State, id: &str) {
    if s.demo {
        return;
    }
    let e = entry(s, id);
    if e.autosaving
        || e.busy && !e.checklist_writes.waiting_to_send()
        || e.settled
        || e.uncertain && e.failed_step.is_none()
        || e.generation == e.saved_generation
    {
        return;
    }
    let payload = draft(e);
    if e.failed && e.failed_step.is_none() {
        e.status.clear();
        e.failed = false;
    }
    e.autosaving = true;
    let before = s.cards.pending.len();
    dispatch_to(
        s,
        id,
        "draft.save",
        json!({"messageID":id,"draft":payload}),
        false,
    );
    if s.cards.pending.len() == before {
        let e = entry(s, id);
        e.autosaving = false;
        let checklist = e.checklist;
        e.failed = true;
        e.status = "Draft not saved: connection unavailable. Keep this window open.".into();
        if checklist {
            checklist_writes::draft_received(s, id, false);
        }
    }
}

/// Warn before closing if a draft write has not been confirmed.
pub fn has_unsaved(s: &State) -> bool {
    !s.demo
        && s.cards.entries.values().any(|e| {
            e.persistent
                && !e.settled
                && (e.autosaving
                    || e.generation > e.saved_generation
                    || e.steps.iter().any(Step::is_dirty)
                    || !e.checklist_writes.removed_notes.is_empty())
        })
}

fn draft(e: &Editor) -> Value {
    let (text, images) = composer::wire(e);
    let mut result = json!({
        "kind": if e.followup || e.checklist { "followup" } else { "answer" },
        "text": text, "requestID": e.request_id,
    });
    if !e.followup && !e.checklist {
        if let Some(choice) = &e.choice {
            result["choice"] = json!(choice);
        }
    }
    if !images.is_empty() {
        result["images"] = json!(images);
    }
    result
}

fn attach_images(s: &mut State) {
    let Some(row) = s.selected_row().cloned() else {
        return;
    };
    let id = str_at(&row, "id");
    let Some(e) = s.cards.entries.get(id) else {
        return;
    };
    if !composer::available(&row, e) {
        return;
    }
    #[cfg(target_os = "macos")]
    if let Some(paths) = opencode_inbox::image_picker::pick() {
        composer::import(
            s,
            id,
            paths.into_iter().map(Into::into).collect(),
            None,
            None,
        );
    }
}

fn ready(s: &mut State) -> Option<Value> {
    let row = s.selected_row()?.clone();
    let e = s.cards.entries.get_mut(str_at(&row, "id"))?;
    if e.busy || e.settled || e.checklist_writes.reloading {
        return None;
    }
    if revision(&row) != e.revision && str_at(&row["card"], "kind") == "checklist" {
        e.status =
            "This request changed. Read the updated request, then accept its revision below."
                .into();
        return None;
    }
    if e.uncertain {
        e.status = "Previous action outcome is unknown. Refresh and inspect delivery before another action.".into();
        return None;
    }
    Some(row)
}

/// Explicit discard through the same guarded backend as the former button.
/// Returns false when this selection has no safely discardable private draft.
pub fn discard_current(s: &mut State) -> bool {
    let Some(row) = s.selected_row().cloned() else {
        return false;
    };
    let id = str_at(&row, "id");
    let Some(e) = s.cards.entries.get(id) else {
        return false;
    };
    if question_controls(&row) || !can_discard(e) {
        return false;
    }
    dispatch(s, "draft.discard", json!({"messageID":id}), true);
    true
}

pub fn send(s: &mut State) {
    let Some(row) = s.selected_row().cloned() else {
        return;
    };
    let id = str_at(&row, "id");
    let Some(e) = s.cards.entries.get(id) else {
        return;
    };
    if e.annotation.is_some() {
        return;
    }
    if checklist::open(&row, e) && str_at(&row, "priority") != "ack" {
        if can_send(&row, e) {
            let params = json!({
                "messageID":id, "requestID":e.request_id, "text":e.text.text,
                "expect":checklist::intent(e).wire(), "revision":e.revision,
            });
            checklist_writes::submit(s, id, params);
        }
        return;
    }
    if ready(s).is_none() {
        return;
    }
    if str_at(&row, "priority") == "ack" && str_at(&row, "disposition") == "open" {
        dispatch(s, "acknowledge", json!({"messageID":id}), true);
        return;
    }
    let e = &s.cards.entries[id];
    if bundle_questions::is_bundle(&row) {
        bundle_questions::send(s, &row);
    } else if native(&row) {
        if !e.loaded {
            entry(s, id).status = "Wait for the current question status before submitting.".into();
            return;
        }
        match native_answer(&row, e) {
            Ok(answer) => dispatch(
                s,
                "form.reply",
                json!({"id": id, "sessionID": row["sessionID"], "answer": answer}),
                true,
            ),
            Err(message) => s.cards.entries.get_mut(id).unwrap().status = message,
        }
    } else {
        if !e.followup && !answerable(&row) {
            return;
        }
        if e.text.text.trim().is_empty() && (e.followup || e.choice.is_none()) {
            s.cards.entries.get_mut(id).unwrap().status =
                "Choose an option or write a reply first.".into();
            return;
        }
        let payload = draft(e);
        dispatch(s, "reply", json!({"messageID": id, "draft": payload}), true);
    }
}

fn accept_checklist_send(s: &mut State, target: &str, generation: u64, result: &Value) {
    let current_revision = s.rows.iter().find(|row| row["id"] == target).map(revision);
    let e = entry(s, target);
    let Some(intent) = e.checklist_intent.take() else {
        return;
    };
    let is_final = intent == checklist::Intent::Final;
    let replaced = current_revision.is_some_and(|revision| revision != e.revision);
    if is_final && !replaced {
        e.followup = true;
        e.checklist = false;
        e.focused_step = None;
    } else if !is_final {
        e.last_progress = Some(checklist::fingerprint(e));
    }
    e.uncertain = false;
    e.uncertain_send = false;
    e.failed = false;
    e.status.clear();
    e.delivery = result["status"].as_str().map(str::to_owned);
    e.request_id = request_id();
    e.autosaving = false;
    e.saved_generation = generation;
    if e.generation == generation {
        e.text = TextEdit::default();
        e.composer = Default::default();
    }
    if replaced {
        reload_changed_checklist(s, target);
        return;
    }
    if is_final && let Some(row) = s.rows.iter_mut().find(|row| row["id"] == target) {
        row["disposition"] = json!("answered");
    }
    autosave(s, target);
}

pub fn checklist_changed(s: &mut State, id: u64) {
    let Some(p) = s.cards.pending.remove(&id) else {
        return;
    };
    s.cards.submitted.retain(|row| {
        row["messageID"] != p.target || row["activity"]["reply"]["requestID"] != p.draft_id
    });
    s.refresh_display_history();
    reload_changed_checklist(s, &p.target);
}

fn reload_changed_checklist(s: &mut State, target: &str) {
    let e = entry(s, target);
    e.busy = false;
    e.checklist_intent = None;
    e.checklist_writes.reloading = true;
    e.status.clear();
    let reading = e.checklist_writes.reading;
    s.refresh();
    if !reading
        && !try_dispatch_to(
            s,
            target,
            "checklist.get",
            json!({"messageID":target}),
            false,
        )
    {
        entry(s, target).read_error = Some("checklist.get".into());
    }
    autosave(s, target);
}

fn native_answer(row: &Value, e: &Editor) -> Result<Value, String> {
    let mut answer = serde_json::Map::new();
    for spec in question_fields(row) {
        if !field_visible(spec, e) {
            continue;
        }
        let key = str_at(spec, "key");
        let Some(field) = e.fields.get(key) else {
            return Err("Question fields are unavailable.".into());
        };
        let mut picks = field.picks.clone();
        if spec["custom"].as_bool().unwrap_or(false)
            || spec["options"].as_array().is_none_or(|a| a.is_empty())
        {
            if !field.custom.text.trim().is_empty() {
                picks.push(field.custom.text.clone());
            }
        }
        if picks.is_empty() {
            if spec["required"] == json!(false) {
                continue;
            }
            return Err(format!(
                "Answer “{}” before submitting.",
                str_at(spec, "title")
            ));
        }
        answer.insert(
            key.to_owned(),
            if str_at(spec, "type") == "multiselect" {
                json!(picks)
            } else {
                json!(picks.last().unwrap())
            },
        );
    }
    if answer.is_empty() {
        return Err("Question fields are unavailable.".into());
    }
    Ok(Value::Object(answer))
}

pub fn received(s: &mut State, id: u64, method: &str, result: Result<Value, String>) {
    let Some(mut p) = s.cards.pending.remove(&id) else {
        return;
    };
    if matches!(method, "questions.get" | "questions.send") {
        bundle_questions::received(s, p, method, result);
        return;
    }
    if method == "checklist.set" {
        checklist_writes::received(s, &p, result);
        return;
    }
    if matches!(method, "reply" | "checklist.send") {
        reconcile_submission(s, &p.target, &p.draft_id, &result, !p.mutation);
    }
    let Some(e) = s.cards.entries.get_mut(&p.target) else {
        return;
    };
    let was_answer = !e.followup;
    let same_open_answer = method == "draft.get"
        && e.recovering_failure
        && s.rows.iter().any(|row| {
            str_at(row, "id") == p.target && revision(row) == p.revision && retryable_answer(row)
        });
    if matches!(method, "draft.get" | "draft.save") && e.request_id != p.draft_id {
        return;
    }
    if method == "draft.get" && e.recovering_failure && e.generation != p.generation {
        return;
    }
    if method == "checklist.get" {
        e.checklist_writes.reading = false;
        if e.checklist_writes.version != p.generation {
            if e.checklist_writes.reloading && s.selected.as_deref() == Some(p.target.as_str()) {
                refresh_checklist(s);
            }
            return;
        }
        let visible_revision = s
            .rows
            .iter()
            .find(|row| row["id"] == p.target)
            .map(revision);
        if e.checklist_writes.reloading {
            if let Ok(value) = &result {
                let refreshed = value["revision"]
                    .as_u64()
                    .or(visible_revision)
                    .unwrap_or(p.revision);
                if refreshed < e.revision || visible_revision.is_some_and(|v| refreshed < v) {
                    if s.selected.as_deref() == Some(p.target.as_str()) {
                        refresh_checklist(s);
                    }
                    return;
                }
                e.revision = refreshed;
                p.revision = refreshed;
            }
        } else if visible_revision != Some(p.revision) {
            if s.selected.as_deref() == Some(p.target.as_str()) {
                refresh_checklist(s);
            }
            return;
        }
    }
    if p.mutation {
        e.busy = false;
    }
    if method == "draft.save" {
        e.autosaving = false;
    }
    if method == "reply" {
        // Restore the exact editor for failure and delivery checks.
        let restore = match &result {
            Err(_) => true,
            Ok(value) => {
                value["status"] == "undeliverable" || was_answer && value["status"] == "pending"
            }
        };
        e.finish_reply_submission(restore);
    }
    let result = match result {
        Ok(value) => value,
        Err(error) => {
            if method == "draft.get" && e.recovering_failure {
                e.checking_delivery = false;
            }
            if method != "draft.save" || e.failed_step.is_none() {
                e.status = error;
            }
            e.failed = true;
            if matches!(method, "draft.get" | "checklist.get" | "form.get") {
                e.read_error = Some(method.to_owned());
            }
            if p.mutation
                && !matches!(
                    method,
                    "review.open"
                        | "evidence.open"
                        | "draft.save"
                        | "images.import"
                        | "images.open"
                )
            {
                e.uncertain = true;
                e.uncertain_send = matches!(method, "reply" | "checklist.send");
            } else if method == "draft.save" && e.checklist {
                checklist_writes::draft_received(s, &p.target, false);
            } else if method == "checklist.send" {
                e.checklist_intent = None;
                autosave(s, &p.target);
            } else if method == "reply" {
                restore_failed_reply(e, None);
                e.status = "Draft preserved".into();
                autosave(s, &p.target);
            }
            return;
        }
    };
    e.failed = e.failed_step.is_some() || e.uncertain && e.uncertain_send;
    match method {
        "draft.get" if e.recovering_failure => {
            if same_open_answer
                && result["requestID"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty() && id != e.request_id)
            {
                restore_failed_reply(e, Some(&result));
            } else if same_open_answer {
                e.checking_delivery = false;
                e.status = "Could not load the restored draft.".into();
            } else {
                e.recovering_failure = false;
                e.checking_delivery = false;
                e.uncertain_send = true;
            }
        }
        "draft.get"
            if e.submitting_reply.is_none()
                && e.generation == 0
                && e.generation == p.generation
                && e.revision == p.revision =>
        {
            e.read_error = None;
            if result.is_object() {
                composer::restore(e, &result);
                e.choice = result["choice"].as_str().map(str::to_owned);
                if let Some(id) = result["requestID"].as_str() {
                    e.request_id = id.into();
                }
                // Checklist updates use followup on the wire, but the live
                // checklist remains the editor until explicit completion.
                e.followup = !e.checklist && str_at(&result, "kind") == "followup";
            }
            e.loaded = true;
        }
        "checklist.get" => checklist_writes::merge_read(e, &p, &result),
        "draft.save" => {
            e.saved_generation = p.generation;
            if e.checklist {
                checklist_writes::draft_received(s, &p.target, true);
                return;
            }
        }
        "draft.discard" if e.generation == p.generation => {
            e.text = TextEdit::default();
            e.composer = Default::default();
            e.choice = None;
            e.request_id = request_id();
            e.saved_generation = e.generation;
            e.status = "Draft discarded.".into();
        }
        "reply" if result["status"] == "pending" && was_answer => {
            e.delivery = Some("pending".into());
            e.uncertain = true;
            e.uncertain_send = true;
            e.status = "Queued for delivery".into();
        }
        "reply" if result["status"] == "undeliverable" && was_answer => {
            e.delivery = Some("undeliverable".into());
            e.uncertain = true;
            e.uncertain_send = true;
        }
        "reply" if result["status"] == "undeliverable" => {
            // The previous request is terminal; replaying it can't deliver it.
            restore_failed_reply(e, None);
        }
        "checklist.send" => {
            accept_checklist_send(s, &p.target, p.generation, &result);
            s.refresh();
            if s.selected.as_deref() == Some(p.target.as_str()) {
                s.show_thread();
            }
            return;
        }
        "reply" => {
            e.settled = !e.followup;
            e.delivery = result["status"].as_str().map(str::to_owned);
            e.failed = str_at(&result, "status") == "undeliverable";
            e.status = match str_at(&result, "status") {
                "pending" if !e.settled => "Previous follow-up saved; delivery pending.",
                "admitted" if !e.settled => "Follow-up queued. You can write another.",
                "undeliverable" if !e.settled => "Previous follow-up saved but not delivered. See thread history.",
                "pending" => "Saved; delivery pending. Do not send again.",
                "admitted" => "Delivered to the session queue.",
                "undeliverable" => "Reply saved but could not be delivered. Inspect the conversation; do not send a duplicate.",
                _ => "Reply accepted. Check delivery in the conversation.",
            }
            .into();
            if !e.settled {
                // A receipt settles this submission, not the conversation.
                // A new ID keeps the next explicit Send distinct from a retry.
                e.request_id = request_id();
                e.autosaving = false;
                e.saved_generation = p.generation;
                if e.generation == p.generation {
                    e.text = TextEdit::default();
                    e.composer = Default::default();
                    e.choice = None;
                }
            }
        }
        "acknowledge" => {
            e.settled = true;
            e.status = "Acknowledged.".into();
        }
        "form.get" => {
            e.read_error = None;
            e.loaded = true;
            e.uncertain = false;
            if str_at(&result, "status") != "pending" {
                e.settled = true;
                e.status = "This question is already settled.".into();
            }
        }
        "form.reply" => {
            let settlement = str_at(&result, "settlement");
            e.settled = matches!(settlement, "submitted" | "already-settled");
            e.uncertain = settlement == "unknown";
            e.status = match settlement {
                "submitted" => "Answer submitted.",
                "already-settled" => "This question is already settled.",
                "pending" => {
                    "Answer was not accepted; question is still pending. You can submit again."
                }
                _ => "Submission outcome unknown. Refresh and inspect before another action.",
            }
            .into();
        }
        "images.import" if e.generation == p.generation => {
            if composer::imported(e, &result) {
                e.generation += 1;
                e.status.clear();
                s.cards.focus_reply = Some(p.target.clone());
            }
        }
        "images.open" => e.status = "Image preview opened.".into(),
        "review.open" => e.status = "Review opened in your browser.".into(),
        "evidence.open" if result["revealed"] == true => e.status = "Selected in Finder.".into(),
        "evidence.open" => e.status = "Evidence opened in its viewer.".into(),
        "draft.get" => {
            e.loaded = true;
            e.read_error = None;
        }
        _ => {}
    }
    // The service has confirmed these dispositions; do not fabricate read state or receipts.
    let disposition = if method == "acknowledge" {
        Some("acknowledged")
    } else if was_answer
        && method == "reply"
        && matches!(str_at(&result, "status"), "admitted" | "pending")
    {
        Some("answered")
    } else {
        None
    };
    if let Some(disposition) = disposition {
        if let Some(row) = s.rows.iter_mut().find(|row| str_at(row, "id") == p.target) {
            row["disposition"] = json!(disposition);
        }
    }
    if matches!(method, "draft.save" | "images.import") || (method == "reply" && !e.settled) {
        autosave(s, &p.target);
    }
    if p.mutation
        && !matches!(
            method,
            "draft.save" | "draft.discard" | "review.open" | "images.import" | "images.open"
        )
    {
        s.refresh();
        if s.selected.as_deref() == Some(p.target.as_str()) {
            s.show_thread();
        }
    }
}

/// Preserve bridge outcome metadata: only a confirmed not-started write permits Retry.
pub fn received_failure(s: &mut State, id: u64, method: &str, message: String, outcome: &str) {
    if outcome == "not_started" {
        if let Some(p) = s.cards.pending.get_mut(&id) {
            let was_mutation = p.mutation;
            p.mutation = false;
            if let Some(e) = s.cards.entries.get_mut(&p.target) {
                if was_mutation && method != "checklist.set" {
                    e.busy = false;
                }
            }
        }
    }
    received(s, id, method, Err(message));
}

fn ink() -> Color {
    paint(BODY)
}
fn accent() -> Color {
    paint(ACCENT)
}
fn line() -> Color {
    paint(LINE)
}
fn prose(value: &str) -> El {
    text(value)
        .w_full()
        .font(TextStyle::new(14.0, 400.0).lh(22.0))
        .color(ink())
        .wrap()
        .selectable(true)
}
mod markdown;
#[cfg(test)]
use markdown::open_markdown_link;
pub(crate) use markdown::{markdown, markdown_title, message_target};
fn recommended_index(card: &Value) -> Option<usize> {
    let wording = str_at(card, "recommendation");
    let choices = card["choices"].as_array()?;
    // A choice named before the rationale is explicit. Preserve the older
    // exact-label and build-reference matching for ordinary decision cards.
    if let Some((label, _)) = wording.split_once(" — ")
        && let Some(index) = choices
            .iter()
            .position(|choice| str_at(choice, "label") == label)
    {
        return Some(index);
    }
    let tokens = |s: &str| {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
    };
    let recommendation = tokens(wording);
    let matches: Vec<_> = choices
        .iter()
        .enumerate()
        .filter_map(|(i, choice)| {
            let label = tokens(str_at(choice, "label"));
            let exact = label.len() >= 2 && label == recommendation;
            let build = label.windows(2).any(|pair| {
                pair[0] == "build"
                    && pair[1].chars().any(|c| c.is_ascii_digit())
                    && recommendation.windows(2).any(|candidate| candidate == pair)
            });
            (exact || build).then_some(i)
        })
        .collect();
    if matches.len() == 1 {
        Some(matches[0])
    } else {
        None
    }
}
fn heading(value: &str) -> El {
    text(value)
        .w_full()
        .font(TextStyle::new(14.0, 600.0).lh(20.0))
        .color(paint(TITLE))
        .wrap()
}
fn can_reveal(row: &Value, evidence: &Value) -> bool {
    matches!(str_at(evidence, "kind"), "image" | "video")
        && str_at(evidence, "source").starts_with('/')
        && serde_json::from_str::<[String; 3]>(str_at(row, "id"))
            .is_ok_and(|[host, kind, _]| host == "local" && kind == "message")
}

fn evidence_view(owner: &Value, index: usize, evidence: &Value, disabled: bool) -> El {
    let panel = col()
        .key(format!("evidence-{index}"))
        .w_full()
        .min_w(0.)
        .gap(6.)
        .padding(12.)
        .fill(paint(PANEL))
        .border(1., paint(HAIR))
        .radius(4.)
        .child(heading(str_at(evidence, "caption")))
        .child(caption(str_at(evidence, "kind").to_uppercase(), META))
        .child(
            mono(str_at(evidence, "source"), 12., SECONDARY)
                .wrap_anywhere()
                .selectable(true),
        )
        .child(open_evidence_button(index, disabled).key(format!("card-evidence-{index}")));
    if !can_reveal(owner, evidence) {
        return panel;
    }
    panel.child(button("Show in Finder", disabled, move |s| {
        if let Some(row) = s.selected_row() {
            dispatch(s, "evidence.open", json!({"messageID":row["id"], "index":index, "reveal":true}), true);
        }
    }).key(format!("card-finder-{index}")))
}

fn open_evidence_button(index: usize, disabled: bool) -> El {
    button_style(
        "Open evidence",
        text("Open evidence")
            .font(TextStyle::new(12.5, 500.))
            .color(paint(if disabled { OFF } else { ACCENT })),
    )
    .hover_fill(paint(SELECTED))
    .disabled(disabled)
    .on_press(move |s: &mut State, tx: &mut Tx| {
        if !crate::ui::sidekick::open_evidence(s, index, tx)
            && let Some(row) = s.selected_row()
        {
            dispatch(
                s,
                "evidence.open",
                json!({"messageID": row["id"], "index":index}),
                true,
            );
        }
    })
}
fn button(label: &str, disabled: bool, action: impl Fn(&mut State) + 'static) -> El {
    let face = text(label)
        .font(TextStyle::new(12.5, 500.).lh(16.))
        .color(paint(if disabled { OFF } else { BODY }));
    button_face(label, face, disabled, action)
}
// 16 pt grid, 1.5 pt round strokes, same family as the window toolbar.
const PAPERCLIP: &str = "M14.3 7.4 8.2 13.5a4 4 0 0 1-5.7-5.7l6.1-6.1a2.7 2.7 0 0 1 3.8 3.8L6.3 11.6a1.3 1.3 0 0 1-1.9-1.9l5.7-5.7";
const PENCIL: &str =
    "M2.5 13.5 3.3 10 10.9 2.4a1.9 1.9 0 0 1 2.7 2.7L6 12.7l-3.5.8ZM9.5 3.8l2.7 2.7";

fn outline(path: &str, tone: crate::graphite::Tone) -> El {
    rune::el()
        .size(16., 16.)
        .shape(rune::Shape::new().stroke_svg(path, 1.5, rune::LineCap::Round, paint(tone)))
}

fn icon_tool(label: &str, path: &str, disabled: bool, action: impl Fn(&mut State) + 'static) -> El {
    let control = icon_tool_face(label, path, disabled).disabled(disabled);
    if disabled {
        control
    } else {
        control.on_press(action)
    }
}

fn icon_tool_face(label: &str, path: &str, disabled: bool) -> El {
    let control = button_style(label, outline(path, if disabled { OFF } else { SECONDARY }))
        .w(30.)
        .min_h(32.)
        .px(0.)
        .py(0.)
        .center()
        .border(0., paint(crate::graphite::CLEAR))
        .radius(4.);
    if disabled {
        control
    } else {
        control.hover_fill(paint(SELECTED)).press_fill(line())
    }
}

/// Shared with the project session composer so both attachment controls read
/// and behave the same way.
pub(crate) fn attachment_control(
    key: &str,
    shortcut: Option<&str>,
    count: usize,
    disabled: bool,
    action: impl Fn(&mut State) + 'static,
) -> El {
    let name = if count == 0 {
        "Attach images".to_owned()
    } else {
        format!("Attach images, {count} of 4 attached")
    };
    let shortcut = shortcut.map_or(String::new(), |key| format!(" ({key})"));
    let help = format!("Attach images{shortcut}. {count} of 4 attached.");
    let mut control = icon_tool_face(&name, PAPERCLIP, disabled)
        .aria_disabled(disabled)
        .key(key)
        .help(&help);
    if !disabled {
        control = control.on_press(action);
    }
    if count > 0 {
        control = control.child(
            rune::el()
                .absolute(17., 1.)
                .size(11., 11.)
                .radius(3.)
                .center()
                .fill(paint(SEGMENT))
                .child(
                    text(count.to_string())
                        .font(TextStyle::new(8.5, 600.))
                        .color(paint(ACCENT)),
                ),
        );
    }
    control
}

fn has_draft(e: &Editor) -> bool {
    !e.text.text.is_empty() || e.choice.is_some()
}
fn can_discard(e: &Editor) -> bool {
    // Autosave is background persistence, not a semantic availability change.
    // The bridge executes draft.save and draft.discard in FIFO order.
    !e.busy && !e.settled && !e.uncertain && e.annotation.is_none() && has_draft(e)
}
pub(crate) fn send_face(label: &str, ink: crate::graphite::Tone, shortcut: bool) -> El {
    let face = if shortcut {
        let title = format!("{label}  ⌘↩");
        let hint = rune::Span::new(label.len() + 2, title.len()).color(paint(ink).alpha(0.90));
        rune::rich(title, vec![hint]).nowrap()
    } else {
        text(label)
    };
    row().grow(1.).center().child(
        face.font(TextStyle::new(12.5, 500.).lh(16.))
            .color(paint(ink)),
    )
}

fn button_face(label: &str, face: El, disabled: bool, action: impl Fn(&mut State) + 'static) -> El {
    let control = button_style(label, face).disabled(disabled);
    if disabled {
        control
    } else {
        control.on_press(action)
    }
}

pub(crate) fn button_style(label: &str, face: El) -> El {
    row()
        .center_y()
        .child(face)
        .px(12.0)
        .py(7.0)
        .min_h(32.0)
        .border(1.0, line())
        .radius(4.)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .focus_ring(g::FOCUS_WIDTH, 2.0, g::paint(g::FOCUS))
}

pub(crate) fn primary_button(button: El, enabled: bool) -> El {
    if enabled {
        button
            .fill(paint(PRIMARY))
            .hover_fill(paint(PRIMARY).mix(paint(g::ON_PRIMARY), 0.02))
            .press_fill(paint(PRIMARY).mix(paint(g::ON_PRIMARY), 0.04))
            .border(0., Color::TRANSPARENT)
    } else {
        button.fill(paint(DISABLED)).border(1., line())
    }
}

fn choice_mark(selected: bool, multiple: bool) -> El {
    let tone = if selected { ACCENT } else { META };
    let mark = rune::el()
        .size(12., 12.)
        .radius(if multiple { 3. } else { 6. })
        .border(1., paint(tone))
        .center();
    let mark = match (selected, multiple) {
        (true, true) => mark.shape(rune::Shape::new().stroke_svg(
            "M2.8 6 5 8.2 9.2 4",
            1.25,
            rune::LineCap::Round,
            paint(tone),
        )),
        (true, false) => mark.child(rune::el().size(5., 5.).radius(2.5).fill(paint(tone))),
        (false, _) => mark,
    };
    rune::el().size(14., 16.).center().a11y_hidden().child(mark)
}

fn entry<'a>(s: &'a mut State, id: &str) -> &'a mut Editor {
    s.cards.entries.get_mut(id).unwrap()
}

/// Body only: the manager owns selection header, scroll viewport and thread layout.
pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let Some(row_value) = s.selected_row() else {
        return col();
    };
    let id = str_at(row_value, "id").to_owned();
    let Some(e) = s.cards.entries.get(&id) else {
        return prose("Loading card…");
    };
    if str_at(&row_value["card"], "kind") == "goal" {
        return goal::view(row_value, e);
    }
    let mut body = col().w_full().min_w(0.0).gap(10.0);
    let card = &row_value["card"];
    let message = message_target(row_value);
    if !str_at(card, "brief").is_empty() {
        body = body.child(markdown(str_at(card, "brief"), message));
    }
    if !str_at(card, "recommendation").is_empty() {
        body = body.child(
            col()
                .w_full()
                .gap(6.0)
                .mt(if cx.window_size().0 < 740.0 { 0.0 } else { 6.0 })
                .mb(12.0)
                .pl(16.0)
                .border_sides([0., 0., 0., 1.], paint(LINE))
                .child(markdown(str_at(card, "recommendation"), message)),
        );
    }
    for (i, evidence) in card["evidence"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        body = body.child(evidence_view(row_value, i, evidence, e.busy));
    }
    let disabled = e.busy || e.settled || e.uncertain || e.checklist_writes.reloading;
    if revision(row_value) != e.revision && !e.checklist_writes.reloading {
        body = body.child(prose(if bundle_questions::is_bundle(row_value) {
            "Request updated. Review the questions before continuing."
        } else {
            "Request updated. Your draft is preserved; review the new wording before continuing."
        }));
        body = body.child(
            button(
                "Use this revision",
                e.busy || e.checklist_writes.in_flight() || e.checklist_writes.reading,
                |s| {
                    keyboard::action(s, "=");
                },
            )
            .key("card-revision"),
        );
    }
    if question_controls(row_value) {
        body = native_view(
            body,
            row_value,
            e,
            &id,
            disabled || bundle_questions::locked(row_value, e),
        );
    } else if str_at(card, "kind") == "checklist" {
        body = checklist_view(body, s, row_value, e, &id, disabled);
    } else {
        if !e.followup {
            for (i, choice) in card["choices"].as_array().into_iter().flatten().enumerate() {
                let label = str_at(choice, "label").to_owned();
                let selected = e.choice.as_ref() == Some(&label);
                let target = id.clone();
                body = body.child(
                    col()
                        .key(format!("choice-{i}"))
                        .w_full()
                        .gap(0.0)
                        .px(16.0)
                        .py(12.0)
                        .min_h(64.0)
                        .border(1., paint(if selected { ACCENT } else { HAIR }))
                        .fill(paint(if selected { SEGMENT } else { PANEL }))
                        .hover_fill(paint(SELECTED))
                        .radius(4.)
                        .role("radio")
                        .label(&label)
                        .checked(selected)
                        .focusable(true)
                        .press_on_return()
                        .focus_ring(g::FOCUS_WIDTH, 3.0, g::paint(g::FOCUS))
                        .disabled(disabled)
                        .child(
                            row()
                                .w_full()
                                .gap(10.)
                                .center_y()
                                .child(choice_mark(selected, false))
                                .child(
                                    markdown::decision_text(
                                        &label,
                                        message,
                                        TextStyle::new(14., 600.).lh(20.),
                                        paint(TITLE),
                                    )
                                    .grow(1.)
                                    .min_w(0.),
                                )
                                .child(if recommended_index(card) == Some(i) {
                                    caption("Recommended", ACCENT)
                                        .min_w(92.)
                                        .align(rune::Align::Center)
                                        .px(4.)
                                } else {
                                    col()
                                }),
                        )
                        .child(
                            markdown::decision_text(
                                str_at(choice, "consequence"),
                                message,
                                TextStyle::new(13., 400.).lh(20.),
                                paint(SECONDARY),
                            )
                            .w_full()
                            .selectable(true)
                            .pl(24.),
                        )
                        .on_press(move |s: &mut State| {
                            if disabled {
                                return;
                            }
                            entry(s, &target).choice = Some(label.clone());
                            changed(s, &target);
                        }),
                );
            }
        }
    }
    let mut actions = row().gap(8.0);
    if str_at(card, "kind") == "review" {
        body = body.child(prose(str_at(card, "url")));
        actions = actions.child(
            button_style(
                "Open review",
                text("Open review")
                    .font(TextStyle::new(12.5, 500.))
                    .color(paint(if e.busy { OFF } else { ACCENT })),
            )
            .disabled(e.busy)
            .on_press(|s: &mut State, tx: &mut Tx| {
                crate::ui::sidekick::open_browser(s, tx);
            })
            .hover_fill(paint(SELECTED))
            .key("card-review"),
        );
    }
    body = body.child(actions);
    body
}

fn can_send(row: &Value, e: &Editor) -> bool {
    if e.busy || e.settled || e.uncertain || e.annotation.is_some() {
        return false;
    }
    if bundle_questions::is_bundle(row) {
        return bundle_questions::can_send(row, e);
    }
    if native(row) {
        return e.loaded && native_answer(row, e).is_ok();
    }
    if str_at(row, "priority") == "ack" && str_at(row, "disposition") == "open" {
        return true;
    }
    if checklist::open(row, e) {
        return e.loaded
            && str_at(row, "disposition") == "open"
            && !e.steps.is_empty()
            && checklist_writes::can_submit(row, e)
            && (checklist::intent(e) == checklist::Intent::Final || checklist::has_progress(e));
    }
    (e.followup || answerable(row))
        && (!e.text.text.trim().is_empty() || !e.followup && e.choice.is_some())
}

pub fn restore_composer_focus(s: &mut State, tx: &mut rune::Tx) {
    if let Some(id) = s.cards.focus_reply.take() {
        if s.selected.as_deref() == Some(&id) && !s.show_projects {
            tx.focus_when_shown(format!("reply-{id}"), false);
        }
    }
}

fn has_reply_field(row: &Value, e: &Editor) -> bool {
    !question_controls(row)
        && !(str_at(row, "priority") == "ack" && str_at(row, "disposition") == "open")
        && (!e.settled || checklist::open(row, e))
}

/// Mount outside the reader scroll viewport. One primary action, always reachable.
pub fn footer(s: &State, compact: bool, cx: &Cx<State>) -> El {
    let Some(value) = s.selected_row() else {
        return col();
    };
    let id = str_at(value, "id").to_owned();
    let Some(e) = s.cards.entries.get(&id) else {
        return col();
    };
    let checklist = checklist::open(value, e);
    let checklist_card = str_at(&value["card"], "kind") == "checklist";
    let ack = str_at(value, "priority") == "ack" && str_at(value, "disposition") == "open";
    let blocked = e.busy || e.settled || e.uncertain;
    let mut root = col().w_full().min_w(0.0).gap(8.0);
    if let Some(toolbar) = selection::quote_toolbar(s) {
        root = root.child(toolbar.key("quote-slot"));
    }
    let field = has_reply_field(value, e).then(|| {
        let placeholder = if checklist {
            "Ask a question or add a message…"
        } else if e.followup && checklist_card {
            "Follow up…"
        } else if e.followup {
            "Follow up, or drop and paste files here"
        } else {
            "Reply, or drop and paste files here"
        };
        composer::field(e, &id, placeholder, blocked, cx)
    });
    let has_composer = field.is_some();
    let ready_label = if ack { "Acknowledge" } else { "Send" };
    let label = if e.busy {
        "Sending…"
    } else if e.settled {
        match e.delivery.as_deref() {
            Some("pending") => "Saved",
            Some("undeliverable") => "Not delivered",
            _ => "Sent",
        }
    } else {
        ready_label
    };
    let allowed = can_send(value, e);
    let ink = if allowed {
        crate::graphite::ON_PRIMARY
    } else {
        OFF
    };
    let primary_face = send_face(label, ink, !e.settled && !e.busy);
    // Measure both ready and sending faces in the same cell. The live label
    // stays centered without changing the button's hit target.
    let hidden = |label, shortcut| {
        send_face(label, ink, shortcut)
            .a11y_hidden()
            .opacity(0.)
            .grid_cell(0)
    };
    let primary_face = col()
        .equal_columns(1)
        .child(hidden(ready_label, true))
        .child(hidden("Sending…", false))
        .child(primary_face.grid_cell(0));
    let primary = primary_button(button_face(label, primary_face, !allowed, send), allowed)
        .key("card-primary")
        .color(paint(ink))
        .focus_ring(g::FOCUS_WIDTH, 3.0, g::paint(g::FOCUS));
    let mut actions = row()
        .key("reply-actions")
        .w_full()
        .min_w(0.)
        .center_y()
        .gap(6.);
    if checklist && field.is_some() {
        actions = actions.child(annotation::control(value, e));
        if let Some(feedback) = checklist::recovery_view(value, e) {
            actions = actions.child(feedback);
        } else if !e.status.is_empty() {
            let status = g::system_copy(&e.status);
            actions = actions.child(
                mono(&status, 11., if e.failed { DANGER } else { META })
                    .role("status")
                    .min_w(0.)
                    .truncate()
                    .help(status),
            );
        }
        let strip = actions
            .child(rune::el().grow(1.).min_w(0.))
            .child(primary)
            .h(44.);
        return col()
            .key("card-footer")
            .w_full()
            .min_w(0.)
            .fill(paint(PANEL))
            .child(root.child(composer::reply_shell(
                e,
                &id,
                s,
                checklist_card,
                field.unwrap(),
                strip,
                cx,
            )));
    }
    let inline = field.is_some();
    let mut trailing = Some(primary);
    let bundled = bundle_questions::is_bundle(value);
    if !inline && !bundled {
        actions = actions.flex_wrap().child(trailing.take().unwrap());
    }
    let reply_tools = !question_controls(value) && !e.settled;
    if reply_tools {
        if !ack {
            actions = actions.child(
                icon_tool(
                    "Attach images",
                    PAPERCLIP,
                    !composer::available(value, e) || composer::count(e) >= 4,
                    attach_images,
                )
                .key("card-attach-images")
                .help("Attach images (A). PNG, JPEG or WebP only · up to 4 images, 2 MiB total"),
            );
        }
        if has_composer {
            actions = actions.child(annotation::control(value, e));
        }
        if !e.uncertain {
            let retry = if e.read_error.is_some() {
                Some(("Retry loading", "retry-load", "card-retry-load"))
            } else if e.failed && e.generation > e.saved_generation && !e.autosaving && !blocked {
                Some(("Retry private draft save", "retry-save", "card-retry-save"))
            } else {
                None
            };
            if let Some((name, token, key)) = retry {
                actions = actions.child(
                    icon_tool(
                        name,
                        "M13.5 6a5.7 5.7 0 1 0 .1 4M13.5 2.5V6h-3.6",
                        e.busy,
                        move |s| {
                            keyboard::action(s, token);
                        },
                    )
                    .key(key),
                );
            }
        }
        // Discard is keyboard-only now: Ctrl-C on the focused reply editor.
    }
    if !reply_tools && e.read_error.is_some() {
        actions = actions.child(
            button("Retry loading", e.busy, move |s| {
                keyboard::action(s, "retry-load");
            })
            .key("card-retry-load"),
        );
    }
    let check_delivery = || {
        let label = if e.recovering_failure {
            "Restore draft"
        } else {
            "Check delivery"
        };
        button(label, e.busy || e.checking_delivery, |s| {
            keyboard::action(s, "inspect")
        })
        .key("card-inspect")
        .help(format!("{label} (I)"))
    };
    if !inline && e.uncertain {
        actions = actions.child(check_delivery());
    }
    let status = if inline && e.uncertain {
        if e.recovering_failure && e.checking_delivery {
            "Restoring draft…"
        } else if e.recovering_failure {
            "Draft unavailable"
        } else if e.checking_delivery {
            "Checking delivery…"
        } else if e.delivery.as_deref() == Some("pending") {
            "Queued for delivery"
        } else if e.delivery.as_deref() == Some("undeliverable") {
            "Reply not delivered"
        } else {
            "Delivery unconfirmed"
        }
    } else if inline && e.busy {
        ""
    } else if let Some(feedback) = composer::feedback(e) {
        feedback
    } else if !e.status.is_empty() {
        e.status.as_str()
    } else if native(value) {
        "Answers stay in this window until sent."
    } else {
        ""
    };
    let status = g::system_copy(status);
    let status = if e.failed && !reply_tools {
        format!("!  {status}")
    } else {
        status
    };
    // Let long errors wrap below the controls rather than truncate outcome metadata.
    let status_view = text(&status)
        .role("status")
        .grow(1.0)
        .min_w(160.0)
        .font(TextStyle::new(12.0, 400.0).lh(18.0))
        .align(rune::Align::Start)
        .wrap()
        .selectable(true)
        .color(paint(if e.failed { DANGER } else { META }));
    root = if inline {
        let reader_width = crate::ui::reader_width(s, cx.window_size().0, compact);
        // Leave room for both feedback and the recovery action without
        // shifting Send when a delivery needs attention.
        let stacked_feedback = reader_width - 2. * crate::graphite::READER_INSET < 520.;
        let budget = composer::budget(e);
        let feedback = if !status.is_empty() {
            &status
        } else if let Some(budget) = &budget {
            budget
        } else if !s.editing && e.generation > e.saved_generation {
            "Unsaved"
        } else {
            ""
        };
        let detail = if e.uncertain && !e.status.is_empty() {
            g::system_copy(&e.status)
        } else {
            feedback.to_owned()
        };
        let tone = if e.uncertain {
            g::SIGNAL
        } else if e.failed {
            DANGER
        } else {
            META
        };
        let feedback = mono(feedback, 11., tone)
            .key("composer-feedback")
            .role("status")
            .help(detail);
        let spacer = rune::el().grow(1.).min_w(0.);
        let strip = if stacked_feedback {
            let mut recovery = row()
                .w_full()
                .h(32.)
                .gap(8.)
                .center_y()
                .child(feedback.grow(1.).min_w(0.).truncate());
            if e.uncertain {
                recovery = recovery.child(check_delivery());
            }
            col()
                .w_full()
                .child(recovery)
                .child(actions.child(spacer).child(trailing.take().unwrap()).h(44.))
        } else {
            actions = actions.child(
                feedback
                    .w(152.)
                    .min_w(if e.uncertain { 116. } else { 0. })
                    .truncate(),
            );
            if e.uncertain {
                actions = actions.child(check_delivery());
            }
            actions.child(spacer).child(trailing.take().unwrap()).h(44.)
        };
        root.child(composer::reply_shell(
            e,
            &id,
            s,
            checklist_card,
            field.unwrap(),
            strip,
            cx,
        ))
    } else if bundled {
        let strip = actions
            .child(rune::el().grow(1.).min_w(0.))
            .child(trailing.take().unwrap())
            .h(44.);
        if status.is_empty() {
            root.child(strip)
        } else {
            root.child(status_view.w_full()).child(strip)
        }
    } else if reply_tools || status.is_empty() {
        let tone = if e.uncertain {
            crate::graphite::SIGNAL
        } else if e.failed {
            DANGER
        } else {
            META
        };
        let feedback = if e.failed {
            if e.uncertain {
                "Delivery unconfirmed"
            } else {
                "Action failed"
            }
        } else if !status.is_empty() {
            status.as_str()
        } else if !s.editing && e.autosaving {
            "Saving…"
        } else if !s.editing && e.generation > e.saved_generation {
            "Unsaved"
        } else {
            ""
        };
        // Keep feedback in its own stable line. Compact composers always
        // reserve the line so an error cannot move any action target.
        let feedback = text(feedback)
            .role("status")
            .truncate()
            .grow(1.)
            .min_w(0.)
            .font(TextStyle::new(11., 400.))
            .color(paint(tone))
            .help(if status.is_empty() { feedback } else { &status });
        let root = if let Some(field) = field {
            root.child(composer::reply_shell(
                e,
                &id,
                s,
                checklist_card,
                field,
                col(),
                cx,
            ))
        } else {
            root
        };
        if compact {
            root.child(actions).child(feedback.w_full().h(18.))
        } else {
            root.child(actions.child(feedback.h(18.)))
        }
    } else if compact {
        root.child(actions).child(status_view.w_full())
    } else {
        actions = actions.child(status_view);
        root.child(actions)
    };
    let mut footer = col()
        .key("card-footer")
        .w_full()
        .min_w(0.0)
        .fill(paint(PANEL));
    if !has_composer {
        footer = footer.child(
            row()
                .w_full()
                .px(crate::graphite::READER_INSET)
                .child(rune::el().w_full().h(1.).fill(paint(HAIR))),
        );
    }
    // Without a composer shell, the Send row sits on the reader grid.
    footer.child(if has_composer {
        root
    } else if bundled {
        root.px(crate::graphite::READER_INSET).pt(8.).pb(4.)
    } else {
        root.px(crate::graphite::READER_INSET).py(8.)
    })
}

pub fn fixture_variant(s: &mut State, variant: &str) {
    select(s);
    let Some(id) = s.selected.clone() else { return };
    let first = s
        .selected_row()
        .and_then(|row| row["card"]["choices"].as_array())
        .and_then(|choices| choices.first())
        .map(|choice| str_at(choice, "label").to_owned());
    let e = entry(s, &id);
    e.choice = first;
    if matches!(variant, "sending" | "send-failed" | "reply-not-delivered") {
        e.request_id = format!("fixture-{variant}");
        e.text = edit("Use the tested build after checking the deployment window.");
        e.busy = true;
        let payload = draft(e);
        let pending = Pending {
            target: id.clone(),
            draft_id: e.request_id.clone(),
            generation: e.generation,
            revision: e.revision,
            mutation: true,
            step: None,
        };
        s.cards.pending.insert(1, pending);
        submitted(s, &id, &payload);
        entry(s, &id).clear_submitted_reply();
        match variant {
            "send-failed" => received_failure(
                s,
                1,
                "reply",
                "The connection closed before delivery could be confirmed.".into(),
                "unknown",
            ),
            "reply-not-delivered" => {
                let mut authority = s.selected_row().unwrap().clone();
                let mut reply = payload.clone();
                reply["id"] = json!("fixture-undeliverable");
                reply["status"] = json!("undeliverable");
                reply["revision"] = authority["revision"].clone();
                reply["at"] = json!(s.now().timestamp_millis());
                received(s, 1, "reply", Ok(reply.clone()));
                authority["activity"] = json!({"type":"reply","reply":reply});
                checked_reply_delivery(
                    s,
                    str_at(&authority, "threadID"),
                    Some(std::slice::from_ref(&authority)),
                );
                let editor = entry(s, &id);
                let read = Pending {
                    target: id,
                    draft_id: editor.request_id.clone(),
                    generation: editor.generation,
                    revision: editor.revision,
                    mutation: false,
                    step: None,
                };
                s.cards.pending.insert(2, read);
                let mut restored = payload;
                restored["requestID"] = json!("fixture-fresh-answer");
                received(s, 2, "draft.get", Ok(restored));
            }
            _ => {}
        }
        return;
    }
    match variant {
        "composer-tokens" => composer::restore(
            e,
            &json!({
                "text":"Compare the release candidate with the earlier build \u{fffc}, then review the keyboard and accessibility changes in \u{fffc} before rollout.",
                "images":[
                    {"id":"fixture-before","name":"Earlier build.png","mime":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAADAAAAAgCAIAAADbtmxLAAAAhklEQVR42mMUl1RmGEyAiWGQgVEHEQIsyBx5JfUBccTDezdHo2zUQcPXQYzIJfX165cHxBGamrqjUUZewYgGfjZWk20ue33raC6jf5SRHewjJoROnbtJCyvNjNRHEzWNogx/2A6Ag+4+eE0VO5QVREcLRvpEGUlBPdpiHJAW42gIjTqIDAAAM6cSNxwOlHcAAAAASUVORK5CYII="},
                    {"id":"fixture-long-name","name":"Build 184 accessibility and keyboard preview before rollout.png","mime":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAADAAAAAgCAIAAADbtmxLAAAAhklEQVR42mMUl1RmGEyAiWGQgVEHEQIsyBx5JfUBccTDezdHo2zUQcPXQYzIJfX165cHxBGamrqjUUZewYgGqtZ+J9vctmDO0VxG/ygjO9hHTAidOneTFlaaGamPJmoaRRn+sB0AB9198JoqdigriI4WjPSJMpKCerTFOCAtxtEQGnUQGQAAzzUSDsFAtLwAAAAASUVORK5CYII="}
                ]
            }),
        ),
        "decision-selected" => {
            e.generation = 1;
            e.saved_generation = 1;
        }
        "sent" => {
            e.settled = true;
            e.delivery = Some("admitted".into());
            e.status = "Reply delivered.".into();
        }
        "failed" => {
            e.step_note_open = true;
            e.generation = 1;
            e.failed = true;
            e.status =
                "Draft could not be saved. Your text is preserved; retry when connected.".into();
            if let Some(step) = e.steps.first_mut() {
                step.state = "done".into();
                step.note = edit("Checks passed locally.");
                step.dirty = true;
                e.failed_step = Some(step.id.clone());
                e.status =
                    "Step could not be saved. No changes were sent; retry when connected.".into();
            }
        }
        "checklist-note" => {
            e.step_note_open = true;
            e.steps[0].note = edit("Local checks passed. Where should I check keyboard focus?");
        }
        "checklist-progress" | "checklist-ready" => {
            e.steps[0].state = "done".into();
            e.steps[0].note = edit("Keyboard and focus verified locally.");
            e.text = edit("Is the second Mac available for the remaining check?");
            if variant == "checklist-ready" {
                for step in &mut e.steps {
                    step.state = "done".into();
                }
                e.steps[1].state = "unable".into();
                e.steps[1].note = edit("Second Mac unavailable.");
            }
        }
        _ => {}
    }
    if variant == "sent" {
        if let Some(row) = s.rows.iter_mut().find(|row| str_at(row, "id") == id) {
            row["disposition"] = json!("answered");
        }
    }
}

pub fn fixture_checklist_send(s: &mut State, scene: &str) {
    use chrono::Timelike;
    let id = s.selected.clone().unwrap();
    let now = s.now();
    let e = entry(s, &id);
    let progress = scene.starts_with("progress");
    let unable = scene.starts_with("unable");
    for step in e.steps.iter_mut().take(if progress { 2 } else { 4 }) {
        step.state = "done".into();
    }
    if progress {
        e.selected_step = 2;
        e.text = edit("Is the second Mac available for the remaining checks?");
    } else if unable {
        e.selected_step = 1;
        e.steps[1].state = "unable".into();
        e.steps[1].note = edit("Home server is offline until Thursday.");
        e.text = edit("Send step 2 again as its own checklist on Thursday.");
    }
    if scene.ends_with("-sent") {
        let intent = checklist::intent(e);
        let text = checklist::summary(e, intent, &e.text.text);
        let at = now
            .with_hour(12)
            .unwrap()
            .with_minute(if progress { 7 } else { 31 })
            .unwrap()
            .timestamp_millis();
        let reply = json!({
            "id":"fixture-checklist-reply", "requestID":format!("fixture-checklist-{scene}"), "revision":1,
            "kind":if progress {"followup"} else {"answer"},
            "status":"admitted", "text":text, "at":at, "deliveredAt":at,
        });
        e.checklist_intent = Some(intent);
        accept_checklist_send(s, &id, 0, &reply);
        s.rows.iter_mut().find(|row| row["id"] == id).unwrap()["replyPreview"] = json!([reply]);
        s.refresh_display_history();
    }
}

fn set_step(s: &mut State, id: &str, i: usize, state: &str) {
    if s.selected.as_deref() != Some(id) || !ready(s).as_ref().is_some_and(answerable) {
        return;
    }
    let e = entry(s, id);
    if e.busy || e.settled || e.uncertain {
        return;
    }
    let Some(step) = e.steps.get_mut(i) else {
        return;
    };
    if step.state != state {
        step.state = state.into();
        step.state_dirty = true;
    }
    checklist_writes::queue(s, id, i);
}

fn save_step(s: &mut State, id: &str, i: usize) {
    if s.selected.as_deref() != Some(id) || !ready(s).as_ref().is_some_and(answerable) {
        return;
    }
    if let Some(step) = s.cards.entries[id].steps.get(i) {
        let failed = s.cards.entries[id].failed_step.as_deref() == Some(&step.id);
        if checklist_writes::queue(s, id, i) && failed {
            checklist_writes::retry(s, id);
        }
    }
}

fn native_view(mut body: El, row: &Value, e: &Editor, id: &str, disabled: bool) -> El {
    for (field_index, spec) in question_fields(row).enumerate() {
        if !field_visible(spec, e) {
            continue;
        }
        let key = str_at(spec, "key").to_owned();
        let Some(field) = e.fields.get(&key) else {
            continue;
        };
        let status = e.bundle.status.get(&key).map(String::as_str);
        let disabled = disabled || matches!(status, Some("pending" | "admitted"));
        let short = bundle_questions::is_bundle(row)
            && spec["options"]
                .as_array()
                .is_some_and(|options| !options.is_empty());
        body = body.child(
            markdown::decision_text(
                str_at(spec, "title"),
                message_target(row),
                TextStyle::new(14., 600.).lh(20.),
                paint(TITLE),
            )
            .w_full()
            .key(format!("card-field-{field_index}"))
            .focusable(!disabled && spec["options"].as_array().is_none_or(|a| a.is_empty()))
            .focus_ring(g::FOCUS_WIDTH, 2.0, g::paint(g::FOCUS)),
        );
        if !str_at(spec, "description").is_empty() {
            body = body.child(markdown(str_at(spec, "description"), message_target(row)));
        }
        let multiple = str_at(spec, "type") == "multiselect";
        for (option_index, option) in spec["options"].as_array().into_iter().flatten().enumerate() {
            let value = str_at(option, "value").to_owned();
            let picked = field.picks.contains(&value);
            let target = id.to_owned();
            let field_key = key.clone();
            let label = str_at(option, "label");
            // A description belongs inside its option so it cannot read as
            // part of the next one; the picked option uses the decision style.
            let mut words = col()
                .grow(1.)
                .min_w(0.)
                .gap(2.)
                .child(markdown::decision_text(
                    label,
                    message_target(row),
                    TextStyle::new(13., 500.).lh(16.),
                    paint(if disabled { SECONDARY } else { TITLE }),
                ));
            if !str_at(option, "description").is_empty() {
                words = words.child(markdown::decision_text(
                    str_at(option, "description"),
                    message_target(row),
                    TextStyle::new(12.5, 400.).lh(18.),
                    paint(SECONDARY),
                ));
            }
            let face = rune::row()
                .w_full()
                .min_w(0.)
                .gap(6.)
                .child(choice_mark(picked, multiple))
                .child(words);
            body = body.child(
                button_face(
                    &format!("{} {label}", if picked { "●" } else { "○" }),
                    face,
                    disabled,
                    move |s| {
                        let e = entry(s, &target);
                        let f = e.fields.get_mut(&field_key).unwrap();
                        if multiple {
                            if let Some(i) = f.picks.iter().position(|v| v == &value) {
                                f.picks.remove(i);
                            } else {
                                f.picks.push(value.clone());
                            }
                        } else {
                            f.picks = vec![value.clone()];
                            f.custom = TextEdit::default();
                        }
                        e.generation += 1;
                    },
                )
                .key(format!("card-field-{field_index}-option-{option_index}"))
                .w_full()
                .border(1., paint(if picked { ACCENT } else { HAIR }))
                .fill(paint(if picked { SEGMENT } else { PANEL }))
                .hover_fill(paint(SELECTED))
                .role(if multiple { "checkbox" } else { "radio" })
                .checked(picked),
            );
        }
        if custom_question(row, spec) {
            let target = id.to_owned();
            let k = key.clone();
            let changed = id.to_owned();
            let ck = key.clone();
            let enter = id.to_owned();
            let ek = key.clone();
            let input = text_input(&field.custom, TextStyle::new(15.0, 400.0).lh(23.0))
                .key(format!("native-{id}-{key}"))
                .on_key_preview(keyboard::field_key)
                .on_focus_change(|s: &mut State, focused, _| s.editing = focused)
                .label(format!("Custom answer: {}", str_at(spec, "title")))
                .placeholder(
                    spec["placeholder"].as_str().unwrap_or("Your answer"),
                    paint(META),
                )
                .w_full()
                .min_h(if short || spec["required"] == json!(false) {
                    44.0
                } else {
                    90.0
                })
                .padding(12.0)
                .border(1.0, line())
                .radius(4.)
                .fill(paint(WELL))
                .color(ink())
                .caret_color(accent())
                .selection_color(accent().alpha(0.26))
                .focus_border(accent())
                .disabled(disabled)
                .read_only(disabled)
                .on_edit(move |s: &mut State| {
                    &mut entry(s, &target).fields.get_mut(&k).unwrap().custom
                })
                .on_input_change(move |s: &mut State, _| {
                    let e = entry(s, &changed);
                    if !multiple {
                        e.fields.get_mut(&ck).unwrap().picks.clear();
                    }
                    e.generation += 1;
                });
            body = body.child(if short {
                input.single_line()
            } else {
                input.on_submit(move |s: &mut State, _| {
                    let e = entry(s, &enter);
                    e.fields.get_mut(&ek).unwrap().custom.insert("\n");
                    e.generation += 1;
                })
            });
        }
        match status {
            Some("admitted") => {
                body = body.child(
                    crate::graphite::delivered_receipt(e.bundle.delivered_at.get(&key).copied())
                        .key(format!("card-field-{field_index}-receipt")),
                );
            }
            Some("pending") => body = body.child(caption("Answer queued", g::SIGNAL)),
            Some("undeliverable") => body = body.child(caption("Answer wasn’t delivered", DANGER)),
            _ => {}
        }
    }
    if bundle_questions::is_bundle(row) {
        return body;
    }
    body.child(
        text("Tab moves between controls; typing is never used for list navigation.")
            .font(TextStyle::new(12., 400.).lh(18.))
            .color(paint(SECONDARY))
            .wrap(),
    )
}

fn question_controls(row: &Value) -> bool {
    native(row) || bundle_questions::is_bundle(row)
}

fn question_fields(row: &Value) -> impl Iterator<Item = &Value> {
    let specs = if bundle_questions::is_bundle(row) {
        &row["card"]["questions"]
    } else {
        &row["fields"]
    };
    specs.as_array().into_iter().flatten()
}

fn custom_question(row: &Value, spec: &Value) -> bool {
    bundle_questions::is_bundle(row)
        || spec["custom"].as_bool().unwrap_or(false)
        || spec["options"].as_array().is_none_or(|a| a.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_activates_focused_checklist_and_decision_choices_without_sending() {
        for (setup, key) in [
            (
                crate::ui::fixture_checklist as fn(&mut State),
                "step-toggle-local",
            ),
            (crate::ui::fixture, "choice-1"),
        ] {
            let mut state = State::default();
            setup(&mut state);
            let mut ui = rune::Runtime::new(
                state,
                crate::ui::view,
                (1080., 760.),
                rune::Env::new(false, 1.),
            );
            ui.frame(0.);
            for _ in 0..64 {
                if ui.presented_focus_key() == Some(key) {
                    break;
                }
                ui.key(rune::KeyEvent {
                    key: rune::Key::Tab,
                    mods: Default::default(),
                });
                ui.frame(1. / 60.);
            }
            assert_eq!(ui.presented_focus_key(), Some(key));
            ui.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: Default::default(),
            });
            ui.frame(1. / 60.);
            let editor = &ui.state.cards.entries[ui.state.selected.as_ref().unwrap()];
            if key == "step-toggle-local" {
                assert_eq!(editor.steps[0].state, "done");
                assert!(editor.steps[0].is_dirty());
            } else {
                assert_eq!(editor.choice.as_deref(), Some("Keep build 183"));
            }
            assert!(!editor.settled);
        }
    }

    #[test]
    fn disabled_native_button_has_no_pointer_action() {
        fn controls(_: &State, _: &mut Cx<State>) -> El {
            col()
                .child(button("Disabled", true, |s| s.notice = "incorrect".into()).key("disabled"))
                .child(button("Enabled", false, |s| s.notice = "pressed".into()).key("enabled"))
        }
        let mut ui = rune::Runtime::new(
            State::default(),
            controls,
            (400.0, 200.0),
            rune::Env {
                system_dark: false,
                scale: 1.0,
            },
        );
        ui.frame(0.0);
        for (key, expected) in [("disabled", ""), ("enabled", "pressed")] {
            let (x, y) = ui.find(key).unwrap();
            ui.pointer_down(x, y);
            ui.pointer_up(x, y);
            ui.frame(1.0 / 60.0);
            assert_eq!(ui.state.notice, expected);
        }
    }

    #[test]
    fn recommendation_requires_one_exact_build_reference() {
        let card = json!({"recommendation":"Use build 184","choices":[{"label":"Ship build 184"},{"label":"Keep build 183"}]});
        assert_eq!(recommended_index(&card), Some(0));
        let ambiguous = json!({"recommendation":"Compare build 184 and build 183","choices":[{"label":"Ship build 184"},{"label":"Keep build 183"}]});
        assert_eq!(recommended_index(&ambiguous), None);
        assert_eq!(
            recommended_index(
                &json!({"recommendation":"Keep build 183 — Ship build 184 after another check.","choices":card["choices"]})
            ),
            Some(1)
        );
        assert_eq!(
            recommended_index(
                &json!({"recommendation":"Use the best option","choices":[{"label":"First"},{"label":"Second"}]})
            ),
            None
        );
    }

    #[test]
    fn checklist_updates_keep_open_steps_and_rotate_the_submission_identity() {
        let mut s = State::default();
        crate::ui::fixture_checklist(&mut s);
        let id = s.selected.clone().unwrap();
        entry(&mut s, &id).text = edit("Which machine should I check?");
        let original_id = entry(&mut s, &id).request_id.clone();
        assert!(can_send(s.selected_row().unwrap(), &s.cards.entries[&id]));
        entry(&mut s, &id).checklist_intent = Some(checklist::Intent::Progress);
        pending(&mut s, &id, 0, None);
        received(
            &mut s,
            42,
            "checklist.send",
            Ok(json!({"status":"admitted"})),
        );
        let e = &s.cards.entries[&id];
        assert!(!e.settled);
        assert_eq!(s.selected_row().unwrap()["disposition"], "open");
        assert!(e.text.text.is_empty());
        assert_ne!(e.request_id, original_id);
        assert_eq!(e.steps[0].state, "open");
        assert!(
            !can_send(s.selected_row().unwrap(), e),
            "do not duplicate unchanged snapshots"
        );
        entry(&mut s, &id).text = edit("One more question");
        assert!(can_send(s.selected_row().unwrap(), &s.cards.entries[&id]));
    }

    #[test]
    fn checklist_progress_unknown_is_not_cleared_by_reading_step_state() {
        let mut s = State::default();
        crate::ui::fixture_checklist(&mut s);
        let id = s.selected.clone().unwrap();
        entry(&mut s, &id).text = edit("Question preserved");
        pending(&mut s, &id, 0, None);
        s.cards.pending.get_mut(&42).unwrap().mutation = true;
        received_failure(
            &mut s,
            42,
            "checklist.send",
            "Connection lost".into(),
            "unknown",
        );
        pending(&mut s, &id, 0, None);
        received(&mut s, 42, "checklist.get", Ok(json!({})));
        let e = &s.cards.entries[&id];
        assert!(e.uncertain);
        assert_eq!(e.text.text, "Question preserved");
        assert!(!can_send(s.selected_row().unwrap(), e));
    }

    #[test]
    fn reply_draft_receipt_does_not_hide_unsaved_checklist_notes() {
        let mut s = State::default();
        crate::ui::fixture_checklist(&mut s);
        s.demo = false;
        let id = s.selected.clone().unwrap();
        let e = entry(&mut s, &id);
        e.steps[0].note = edit("Private question about this step");
        e.steps[0].dirty = true;
        e.generation = 1;
        pending(&mut s, &id, 1, None);
        received(&mut s, 42, "draft.save", Ok(json!({})));
        assert!(has_unsaved(&s), "reply draft does not persist step notes");
    }

    #[test]
    fn confirmed_not_started_step_failure_allows_explicit_retry() {
        let mut s = State::default();
        crate::ui::fixture_checklist(&mut s);
        let id = s.selected.clone().unwrap();
        let step = entry(&mut s, &id).steps[0].id.clone();
        let (backend, requests, _) = crate::backend::Backend::test_channels();
        s.test_history_backend(backend);
        s.demo = false;
        set_step(&mut s, &id, 0, "done");
        let (rpc, original) = requests.try_recv().unwrap();
        received_failure(
            &mut s,
            rpc,
            "checklist.set",
            "Could not start bridge".into(),
            "not_started",
        );
        assert!(!s.cards.entries[&id].busy);
        assert!(!s.cards.entries[&id].uncertain);
        assert_eq!(
            s.cards.entries[&id].failed_step.as_deref(),
            Some(step.as_str())
        );
        assert!(requests.try_recv().is_err());
        keyboard::action(&mut s, "retry-steps");
        let (_, retry) = requests.try_recv().unwrap();
        assert_eq!(retry["params"], original["params"]);
    }

    #[test]
    fn confirmed_answer_clears_waiting_but_followup_does_not() {
        let mut s = response_state("owner-a", 0);
        pending(&mut s, "owner-a", 0, None);
        received(&mut s, 42, "reply", Ok(json!({"status":"admitted"})));
        assert_eq!(s.rows[0]["disposition"], "answered");
        let mut s = response_state("owner-a", 0);
        entry(&mut s, "owner-a").followup = true;
        pending(&mut s, "owner-a", 0, None);
        received(&mut s, 42, "reply", Ok(json!({"status":"admitted"})));
        assert_eq!(s.rows[0]["disposition"], "open");
    }

    #[test]
    fn two_followups_have_distinct_ids_and_an_empty_composer_after_each_send() {
        let id = "owner-a";
        let mut s = response_state(id, 1);
        entry(&mut s, id).followup = true;
        let mut sent = std::collections::HashSet::new();
        for (text, status) in [("First note", "pending"), ("Second note", "admitted")] {
            entry(&mut s, id).text = edit(text);
            assert!(can_send(&s.rows[0], &s.cards.entries[id]));
            assert!(sent.insert(s.cards.entries[id].request_id.clone()));
            let generation = s.cards.entries[id].generation;
            pending(&mut s, id, generation, None);
            received(&mut s, 42, "reply", Ok(json!({"status":status})));
            let e = &s.cards.entries[id];
            assert!(!e.settled && e.followup);
            assert!(e.text.text.is_empty());
            assert!(
                !can_send(&s.rows[0], e),
                "a second Send must not repeat the last reply"
            );
        }
    }

    #[test]
    fn late_save_for_the_previous_followup_does_not_touch_the_next_draft() {
        let id = "owner-a";
        let mut s = response_state(id, 1);
        entry(&mut s, id).followup = true;
        pending(&mut s, id, 1, None);
        let previous_write = s.cards.pending.remove(&42).unwrap();
        pending(&mut s, id, 1, None);
        received(&mut s, 42, "reply", Ok(json!({"status":"admitted"})));
        let e = entry(&mut s, id);
        e.text = edit("private second note");
        e.generation += 1;
        e.autosaving = true;
        s.cards.pending.insert(41, previous_write);
        received_failure(&mut s, 41, "draft.save", "old error".into(), "not_started");
        let e = &s.cards.entries[id];
        assert!(e.autosaving && !e.failed && e.generation > e.saved_generation);
        assert_eq!(e.text.text, "private second note");
    }

    fn response_state(id: &str, generation: u64) -> State {
        let mut s = State::default();
        s.demo = true;
        s.selected = Some(id.into());
        s.rows = vec![
            json!({"id":id,"revision":1,"source":"message","priority":"async","disposition":"open"}),
        ];
        s.cards.entries.insert(
            id.into(),
            Editor {
                revision: 1,
                generation,
                persistent: true,
                request_id: "draft-1".into(),
                ..Default::default()
            },
        );
        s
    }

    #[test]
    fn resident_window_still_blocks_close_or_quit_with_unconfirmed_edits() {
        let mut s = response_state("owner", 2);
        s.demo = false;
        s.cards.entries.get_mut("owner").unwrap().text.text = "unsent draft".into();
        assert!(!crate::ui::may_close(&mut s));
        assert_eq!(s.cards.entries["owner"].text.text, "unsent draft");
        s.cards.entries.get_mut("owner").unwrap().saved_generation = 2;
        assert!(crate::ui::may_close(&mut s));
    }

    fn pending(s: &mut State, target: &str, generation: u64, step: Option<&str>) {
        s.cards.pending.insert(
            42,
            Pending {
                target: target.into(),
                draft_id: s.cards.entries[target].request_id.clone(),
                generation,
                revision: 1,
                mutation: false,
                step: step.map(str::to_owned),
            },
        );
    }

    #[test]
    fn delayed_draft_read_never_overwrites_typing() {
        let mut s = response_state("owner-a", 1);
        entry(&mut s, "owner-a").text = edit("new typing");
        pending(&mut s, "owner-a", 0, None);
        received(
            &mut s,
            42,
            "draft.get",
            Ok(json!({"text":"old stored draft","requestID":"old","kind":"answer"})),
        );
        assert_eq!(s.cards.entries["owner-a"].text.text, "new typing");
        assert_eq!(s.cards.entries["owner-a"].request_id, "draft-1");
    }

    #[test]
    fn response_is_routed_to_original_owner_after_selection_changes() {
        let mut s = response_state("owner-a", 0);
        s.cards.entries.insert(
            "owner-b".into(),
            Editor {
                text: edit("B"),
                ..Default::default()
            },
        );
        pending(&mut s, "owner-a", 0, None);
        s.selected = Some("owner-b".into());
        received(
            &mut s,
            42,
            "draft.get",
            Ok(json!({"text":"A","kind":"answer","requestID":"a"})),
        );
        assert_eq!(s.cards.entries["owner-a"].text.text, "A");
        assert_eq!(s.cards.entries["owner-b"].text.text, "B");
    }

    #[test]
    fn saving_one_step_preserves_other_unsaved_notes() {
        let mut s = response_state("owner-a", 2);
        let (backend, requests, _) = crate::backend::Backend::test_channels();
        s.test_history_backend(backend);
        s.demo = false;
        entry(&mut s, "owner-a").steps = vec![
            Step {
                id: "one".into(),
                label: "One".into(),
                state: "done".into(),
                note: edit("first"),
                state_dirty: true,
                dirty: true,
            },
            Step {
                id: "two".into(),
                label: "Two".into(),
                state: "unable".into(),
                note: edit("local unsaved"),
                state_dirty: false,
                dirty: true,
            },
        ];
        save_step(&mut s, "owner-a", 0);
        let (rpc, _) = requests.try_recv().unwrap();
        received(
            &mut s,
            rpc,
            "checklist.set",
            Ok(json!({"steps":[
                {"id":"one","label":"One","state":"done","note":"first"},
                {"id":"two","label":"Two","state":"open","note":""}
            ]})),
        );
        assert!(!s.cards.entries["owner-a"].steps[0].dirty);
        assert!(s.cards.entries["owner-a"].steps[1].dirty);
        assert_eq!(
            s.cards.entries["owner-a"].steps[1].note.text,
            "local unsaved"
        );
    }

    #[test]
    fn draft_failure_is_recoverable_but_reply_failure_never_replays() {
        let mut s = response_state("owner-a", 1);
        entry(&mut s, "owner-a").autosaving = true;
        pending(&mut s, "owner-a", 1, None);
        received(&mut s, 42, "draft.save", Err("offline".into()));
        assert!(!s.cards.entries["owner-a"].autosaving);
        assert!(!s.cards.entries["owner-a"].uncertain);
        pending(&mut s, "owner-a", 1, None);
        s.cards.pending.get_mut(&42).unwrap().mutation = true;
        received(&mut s, 42, "reply", Err("outcome unknown".into()));
        assert!(s.cards.entries["owner-a"].uncertain);
        assert!(!can_send(&s.rows[0], &s.cards.entries["owner-a"]));
    }

    #[test]
    fn incomplete_checklist_and_empty_reply_have_disabled_primary() {
        let e = Editor {
            revision: 1,
            ..Default::default()
        };
        assert!(!can_send(
            &json!({"revision":1,"card":{"kind":"checklist"}}),
            &e
        ));
        assert!(!can_send(&json!({"card":{"kind":"decision"}}), &e));
    }

    #[test]
    fn native_answers_preserve_wire_values_unicode_and_whitespace() {
        let row = json!({"fields":[
            {"key":"target","title":"Target","type":"string","options":[{"label":"Pretty","value":"wire"}]},
            {"key":"regions","title":"Regions","type":"multiselect","custom":true}
        ]});
        let mut e = Editor::default();
        e.fields.insert(
            "target".into(),
            Field {
                picks: vec!["wire".into()],
                ..Default::default()
            },
        );
        e.fields.insert(
            "regions".into(),
            Field {
                picks: vec!["EU".into()],
                custom: edit("  Srbija\n日本  "),
            },
        );
        assert_eq!(
            native_answer(&row, &e).unwrap(),
            json!({"target":"wire","regions":["EU","  Srbija\n日本  "]})
        );
    }

    #[test]
    fn conditional_native_answer_omits_hidden_and_empty_optional_fields() {
        let row = json!({"source":"native","fields":[
            {"key":"decision","type":"string","title":"Decision","options":[
                {"value":"once","label":"Allow once"},{"value":"always","label":"Always allow"},{"value":"reject","label":"Reject"}]},
            {"key":"message","type":"string","title":"Why","required":false,
             "when":[{"key":"decision","op":"eq","value":"reject"}]}
        ]});
        let mut e = Editor::default();
        e.fields.insert("decision".into(), Field::default());
        e.fields.insert(
            "message".into(),
            Field {
                custom: edit("not on main"),
                ..Default::default()
            },
        );
        assert!(native_answer(&row, &e).unwrap_err().contains("Decision"));
        e.fields.get_mut("decision").unwrap().picks = vec!["once".into()];
        assert!(!field_visible(&row["fields"][1], &e));
        assert_eq!(native_answer(&row, &e).unwrap(), json!({"decision":"once"}));
        e.fields.get_mut("decision").unwrap().picks = vec!["reject".into()];
        assert!(field_visible(&row["fields"][1], &e));
        assert_eq!(
            native_answer(&row, &e).unwrap(),
            json!({"decision":"reject","message":"not on main"})
        );
        e.fields.get_mut("message").unwrap().custom = TextEdit::default();
        assert_eq!(
            native_answer(&row, &e).unwrap(),
            json!({"decision":"reject"})
        );
    }

    #[test]
    fn incomplete_native_question_cannot_submit() {
        let row = json!({"fields":[{"key":"q","title":"Target","type":"string"}]});
        let mut e = Editor::default();
        e.fields.insert("q".into(), Field::default());
        assert!(native_answer(&row, &e).unwrap_err().contains("Target"));
        assert!(native_answer(&json!({"fields":[]}), &e).is_err());
    }

    #[test]
    fn followups_never_leak_a_previous_decision_choice() {
        let mut e = Editor {
            text: edit("  exact\nreply "),
            choice: Some("Ship".into()),
            request_id: "stable".into(),
            ..Default::default()
        };
        assert_eq!(draft(&e)["choice"], "Ship");
        e.followup = true;
        assert!(draft(&e).get("choice").is_none());
        assert_eq!(draft(&e)["text"], "  exact\nreply ");
        assert_eq!(draft(&e)["requestID"], "stable");
    }

    #[test]
    fn unique_draft_identity_and_opaque_owner_are_preserved() {
        assert_ne!(request_id(), request_id());
        let id = r#"["host","message","msg_a"]"#;
        let p = json!({"messageID":id,"draft":draft(&Editor::default())});
        assert_eq!(p["messageID"], id);
    }
}
