use super::*;
use rune::{Key, KeyEvent, TextEdit, Tx};

pub(super) const NOTE: &str = "approval-reject-note";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Rest,
    Always,
    Reject,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Decision {
    Once,
    Always,
    Reject,
}

impl Decision {
    fn wire(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Always => "always",
            Self::Reject => "reject",
        }
    }

    pub fn status(self) -> &'static str {
        match self {
            Self::Once => "allowed",
            Self::Always => "saved",
            Self::Reject => "rejected",
        }
    }
}

struct Reply {
    row: Value,
    decision: Decision,
    selection: u64,
}

pub(super) struct Receipt {
    row: Value,
    pub decision: Decision,
    pub time: DateTime<Local>,
}

#[derive(Default)]
pub(super) struct Approvals {
    armed: Option<(String, Mode)>,
    pub note: TextEdit,
    selection: u64,
    replies: HashMap<u64, Reply>,
    receipts: HashMap<String, Receipt>,
    dismissed: HashSet<String>,
    unconfirmed: HashSet<String>,
}

pub(super) fn is_approval(row: &Value) -> bool {
    field(row, "source") == "native" && row["permission"].is_object()
}

pub(super) fn is_form_id(id: &str) -> bool {
    serde_json::from_str::<[String; 3]>(id)
        .is_ok_and(|[_, kind, id]| kind == "native" && id.starts_with("permission:"))
}

pub(super) fn resources<'a>(row: &'a Value, key: &str) -> impl Iterator<Item = &'a str> {
    row["permission"][key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

pub(super) fn verb(row: &Value) -> &str {
    let ask = &row["permission"];
    match field(ask, "verb") {
        "" => match field(ask, "action") {
            "shell" | "bash" => "$",
            "write" => "edit",
            "webfetch" => "fetch",
            action => action,
        },
        verb => verb,
    }
}

pub(super) fn queue_title(row: &Value) -> (String, String) {
    let verb = match field(&row["permission"], "action") {
        "shell" | "bash" => "$",
        "edit" | "write" => "Edit",
        "read" => "Read",
        "webfetch" => "Fetch",
        action => action,
    };
    let mut resources = resources(row, "resources");
    let preview = match resources.next() {
        Some(first) => format!(
            "{verb} {}",
            first.split_whitespace().collect::<Vec<_>>().join(" ")
        ),
        None => verb.to_owned(),
    };
    let more = resources.count();
    let suffix = if more > 0 {
        format!("+{more} more")
    } else {
        String::new()
    };
    (preview, suffix)
}

impl Approvals {
    pub fn mode(&self, id: &str) -> Mode {
        self.armed
            .as_ref()
            .filter(|(owner, _)| owner == id)
            .map_or(Mode::Rest, |(_, mode)| *mode)
    }

    pub fn arm(&mut self, id: &str, mode: Mode) {
        self.armed = Some((id.into(), mode));
        self.note = TextEdit::default();
    }

    pub fn receipt(&self, id: &str) -> Option<&Receipt> {
        self.receipts.get(id)
    }

    pub fn waiting(&self, row: &Value) -> bool {
        is_approval(row) && self.receipt(field(row, "id")).is_none()
    }

    pub fn busy(&self, id: &str) -> bool {
        self.replies
            .values()
            .any(|reply| field(&reply.row, "id") == id)
    }

    pub fn can_answer(&self, id: &str) -> bool {
        !self.busy(id) && !self.receipts.contains_key(id) && !self.unconfirmed.contains(id)
    }

    fn dismiss(&mut self, id: String, rows: &mut Vec<Value>) {
        rows.retain(|row| field(row, "id") != id);
        self.dismissed.insert(id);
    }

    pub fn cancel(&mut self) {
        self.armed = None;
        self.note = TextEdit::default();
    }

    pub fn selection_changed(&mut self, rows: &mut Vec<Value>) {
        self.selection += 1;
        self.cancel();
        if !self.receipts.is_empty() {
            rows.retain(|row| !self.receipts.contains_key(field(row, "id")));
            self.dismissed
                .extend(std::mem::take(&mut self.receipts).into_keys());
        }
    }

    pub fn merge_snapshot(&mut self, rows: &mut Vec<Value>, complete: &[Value]) {
        // A refresh can start before form.reply finishes. Its old result must
        // neither bring an answered row back nor remove a local receipt.
        self.dismissed.retain(|id| {
            rows.iter().any(|row| field(row, "id") == id) || !covered(&json!({"id": id}), complete)
        });
        rows.retain(|row| !self.dismissed.contains(field(row, "id")));
        self.unconfirmed
            .retain(|id| rows.iter().any(|row| field(row, "id") == id));
        for receipt in self.receipts.values() {
            let id = field(&receipt.row, "id");
            if !rows.iter().any(|row| field(row, "id") == id) {
                rows.push(receipt.row.clone());
            }
        }
        // A snapshot can arrive before an in-flight reply's acknowledgment.
        // Keep its card in place while the same selection is still open.
        for reply in self.replies.values() {
            let id = field(&reply.row, "id");
            if reply.selection == self.selection && !rows.iter().any(|row| field(row, "id") == id) {
                rows.push(reply.row.clone());
            }
        }
    }
}

pub(super) fn waiting_rows(s: &State) -> impl Iterator<Item = &Value> {
    s.queue_for(false)
        .into_iter()
        .filter(|row| s.approvals.waiting(row))
}

pub(super) fn selected(s: &State) -> bool {
    s.selected_row().is_some_and(is_approval)
}

pub(super) fn selected_mode(s: &State) -> Mode {
    s.selected
        .as_deref()
        .map_or(Mode::Rest, |id| s.approvals.mode(id))
}

pub(super) fn answerable(s: &State, id: &str) -> bool {
    !s.hidden && !s.showing_saved && s.approvals.can_answer(id)
}

pub(super) fn activate(s: &mut State, tx: &mut Tx, id: &str, decision: Decision) {
    if !answerable(s, id)
        || !s
            .rows
            .iter()
            .any(|row| field(row, "id") == id && is_approval(row) && s.visible(row))
    {
        return;
    }
    s.select(id.to_owned());
    tx.instant();
    tx.scroll_into_view(format!("approval-card-{id}"));
    let mode = s.approvals.mode(id);
    if decision == Decision::Always && mode != Mode::Always {
        s.approvals.arm(id, Mode::Always);
        tx.focus_when_shown("reader-pane", tx.by_keys());
    } else if decision == Decision::Reject {
        if mode != Mode::Reject {
            s.approvals.arm(id, Mode::Reject);
        }
        tx.focus_when_shown(NOTE, tx.by_keys());
    } else {
        answer(s, id, decision);
    }
}

pub(super) fn cancel(s: &mut State, tx: &mut Tx) {
    reset_mode(s);
    tx.focus_when_shown("reader-pane", tx.by_keys());
}

pub(super) fn focus_card(s: &mut State, id: &str) {
    if s.approvals
        .armed
        .as_ref()
        .is_some_and(|(owner, _)| owner != id)
    {
        reset_mode(s);
    }
}

fn reset_mode(s: &mut State) {
    s.approvals.cancel();
    s.editing = false;
}

pub(super) fn preview_key(s: &mut State, event: &KeyEvent, tx: &mut Tx, compact: bool) -> bool {
    if s.show_projects || s.show_sessions
        || s.hidden
        || s.help
        || s.close_prompt
        || s.leader
        || s.snooze.is_some()
        || !selected(s)
    {
        return false;
    }
    let m = event.mods;
    if event.key == Key::Enter && m.cmd && m.shift && !m.ctrl && !m.alt && !tx.text_focused() {
        if !tx.key_repeat() {
            allow_all(s);
        }
        return true;
    }
    let note_focused = tx.focused() == Some(NOTE);
    let mode = selected_mode(s);
    if compact && !s.compact_reader
        || mode == Mode::Rest
        || tx.text_focused() && !note_focused
        || m.cmd
        || m.ctrl
        || m.alt
        || m.shift
    {
        return false;
    }
    match event.key {
        Key::Escape => cancel(s, tx),
        Key::Enter
            if tx.focused().is_none_or(|key| {
                key == NOTE
                    || key == "reader-pane"
                    || key.strip_prefix("row-") == s.selected.as_deref()
            }) =>
        {
            if !tx.key_repeat() {
                let id = s.selected.clone().unwrap();
                let decision = if mode == Mode::Always {
                    Decision::Always
                } else {
                    Decision::Reject
                };
                answer(s, &id, decision);
            }
        }
        _ => return false,
    }
    true
}

pub(super) fn answer(s: &mut State, id: &str, decision: Decision) {
    let mode = s.approvals.mode(id);
    if !answerable(s, id)
        || decision == Decision::Always && mode != Mode::Always
        || decision == Decision::Reject && mode != Mode::Reject
    {
        return;
    }
    let Some(row) = s
        .rows
        .iter()
        .find(|row| field(row, "id") == id && is_approval(row) && s.visible(row))
        .cloned()
    else {
        return;
    };
    let mut payload = json!({"decision": decision.wire()});
    if decision == Decision::Reject {
        let note = s.approvals.note.text.trim();
        if !note.is_empty() {
            payload["message"] = json!(note);
        }
    }
    if let Some(request) = s.request(
        "form.reply",
        json!({
            "id": row["id"], "sessionID": row["sessionID"], "answer": payload,
        }),
    ) {
        reset_mode(s);
        s.notice.clear();
        s.approvals.replies.insert(
            request,
            Reply {
                row,
                decision,
                selection: s.approvals.selection,
            },
        );
    }
}

pub(super) fn allow_all(s: &mut State) {
    let ids: Vec<_> = waiting_rows(s)
        .map(|row| field(row, "id").to_owned())
        .collect();
    if ids.len() < 2 || !ids.iter().all(|id| answerable(s, id)) {
        return;
    }
    reset_mode(s);
    for id in ids {
        answer(s, &id, Decision::Once);
    }
}

pub(super) fn owns_reply(s: &State, request: u64) -> bool {
    s.approvals.replies.contains_key(&request)
}

pub(super) fn receive_reply(
    s: &mut State,
    request: u64,
    result: Result<Value, String>,
    unknown: bool,
) {
    let Some(reply) = s.approvals.replies.remove(&request) else {
        return;
    };
    let id = field(&reply.row, "id").to_owned();
    let settlement = result
        .as_ref()
        .map_or("", |value| field(value, "settlement"));
    match settlement {
        "submitted" => {
            if reply.selection == s.approvals.selection {
                s.approvals.receipts.insert(
                    id.clone(),
                    Receipt {
                        row: reply.row.clone(),
                        decision: reply.decision,
                        time: Local::now(),
                    },
                );
                if !s.rows.iter().any(|row| field(row, "id") == id) {
                    s.rows.push(reply.row);
                }
            } else {
                s.approvals.dismiss(id.clone(), &mut s.rows);
                // The user may have moved away and then back before the acknowledgment.
                if s.selected.as_deref() == Some(&id) {
                    s.clear_selection();
                }
            }
        }
        "already-settled" => remove_elsewhere(s, id),
        "pending" => {
            s.notice = "The answer was not accepted. The approval is still pending.".into()
        }
        _ if unknown || result.is_ok() => {
            s.approvals.unconfirmed.insert(id);
            s.notice =
                "Approval delivery is unconfirmed. Select the approval and press r to check."
                    .into();
        }
        _ => s.notice = result.unwrap_err(),
    }
}

fn remove_elsewhere(s: &mut State, id: String) {
    s.approvals.dismiss(id.clone(), &mut s.rows);
    if s.selected.as_deref() == Some(&id) {
        s.clear_selection();
    }
}

pub(super) fn check(s: &mut State) -> bool {
    let Some(row) = s.selected_row() else {
        return false;
    };
    if !s.approvals.unconfirmed.contains(field(row, "id")) || s.has_pending("form.get") {
        return false;
    }
    let params = json!({"id": row["id"], "sessionID": row["sessionID"]});
    s.request("form.get", params);
    true
}

pub(super) fn receive_check(s: &mut State, id: &str, result: Result<Value, String>) {
    if !s.approvals.unconfirmed.contains(id) {
        return;
    }
    match result {
        Ok(value) if value["status"] == "pending" => {
            s.approvals.unconfirmed.remove(id);
            s.notice.clear();
        }
        Ok(value) if value["status"] == "answered" => remove_elsewhere(s, id.to_owned()),
        _ => s.notice = "Approval status unavailable. Press r to check again.".into(),
    }
}

pub(super) fn fixture_receipt(s: &mut State, id: &str, time: DateTime<Local>) {
    let row = s
        .rows
        .iter()
        .find(|row| field(row, "id") == id)
        .unwrap()
        .clone();
    s.approvals.receipts.insert(
        id.into(),
        Receipt {
            row,
            decision: Decision::Once,
            time,
        },
    );
}
