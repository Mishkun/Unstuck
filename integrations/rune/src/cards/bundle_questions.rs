use super::*;

#[derive(Default)]
pub(super) struct Progress {
    pub(super) status: BTreeMap<String, String>,
    pub(super) delivered_at: BTreeMap<String, i64>,
    pub(super) version: u64,
    reading: bool,
}

impl Progress {
    pub(super) fn answered(&self, key: &str) -> bool {
        self.status
            .get(key)
            .is_some_and(|status| matches!(status.as_str(), "pending" | "admitted"))
    }
}

pub(super) fn is_bundle(row: &Value) -> bool {
    row["card"]["kind"] == "decision" && row["card"]["questions"].is_array()
}

pub(super) fn locked(row: &Value, e: &Editor) -> bool {
    is_bundle(row)
        && (!e.loaded
            || !answerable(row)
            || revision(row) != e.revision
            || e.bundle.status.values().any(|status| status == "pending"))
}

fn answers(row: &Value, e: &Editor) -> Vec<Value> {
    question_fields(row)
        .filter_map(|spec| {
            let key = str_at(spec, "key");
            let field = e.fields.get(key)?;
            if e.bundle.answered(key) {
                return None;
            }
            if !field.custom.text.trim().is_empty() {
                return Some(json!({"key":key, "value":field.custom.text, "custom":true}));
            }
            field
                .picks
                .first()
                .map(|value| json!({"key":key, "value":value}))
        })
        .collect()
}

pub(super) fn can_send(row: &Value, e: &Editor) -> bool {
    !locked(row, e) && !answers(row, e).is_empty()
}

pub(super) fn send(s: &mut State, row: &Value) {
    let id = str_at(row, "id");
    let e = &s.cards.entries[id];
    if can_send(row, e)
        && try_dispatch_to(
            s,
            id,
            "questions.send",
            json!({"messageID":id,"revision":e.revision,"requestID":e.request_id,"answers":answers(row,e)}),
            true,
        )
    {
        entry(s, id).bundle.version += 1;
    }
}

pub(super) fn refresh(s: &mut State, id: &str) {
    let Some(e) = s.cards.entries.get(id) else {
        return;
    };
    if s.demo || e.busy || e.bundle.reading {
        return;
    }
    if try_dispatch_to(s, id, "questions.get", json!({"messageID":id}), false) {
        entry(s, id).bundle.reading = true;
    } else {
        entry(s, id).read_error = Some("questions.get".into());
    }
}

pub(super) fn adopt(s: &mut State, row: &Value) {
    let id = str_at(row, "id");
    let demo = s.demo;
    let e = entry(s, id);
    e.fields = question_fields(row)
        .map(|field| (str_at(field, "key").to_owned(), Field::default()))
        .collect();
    e.loaded = demo;
    e.bundle.status.clear();
    e.bundle.delivered_at.clear();
    refresh(s, id);
}

pub(super) fn received(s: &mut State, p: Pending, method: &str, result: Result<Value, String>) {
    let Some(e) = s.cards.entries.get_mut(&p.target) else {
        return;
    };
    if method == "questions.send" {
        e.busy = false;
        e.loaded = false;
        e.failed = match &result {
            Ok(reply) => reply["status"] == "undeliverable",
            Err(_) => true,
        };
        e.status = match &result {
            Err(message) => message.clone(),
            Ok(reply) if reply["status"] == "pending" => "Answers queued for delivery.".into(),
            Ok(reply) if reply["status"] == "undeliverable" => {
                "Answers weren’t delivered. You can try again.".into()
            }
            Ok(_) => String::new(),
        };
        e.uncertain = p.mutation && result.is_err();
        if result.is_ok() {
            e.request_id = request_id();
        }
        refresh(s, &p.target);
        s.refresh();
        if s.selected.as_deref() == Some(p.target.as_str()) {
            s.show_thread();
        }
        return;
    }
    e.bundle.reading = false;
    if e.busy {
        return;
    }
    if p.revision != e.revision || p.generation != e.bundle.version {
        refresh(s, &p.target);
        return;
    }
    match result {
        Ok(view) if view["revision"].as_u64() == Some(e.revision) => {
            e.loaded = true;
            if e.read_error.take().is_some() {
                e.failed = false;
                e.status.clear();
            }
            if e.uncertain {
                e.request_id = request_id();
                e.uncertain = false;
                e.failed = false;
                e.status.clear();
            }
            e.settled = view["disposition"] != "open";
            let mut status = BTreeMap::new();
            let mut delivered_at = BTreeMap::new();
            for answer in view["answers"].as_array().into_iter().flatten() {
                let key = str_at(answer, "key");
                let state = str_at(answer, "status");
                let Some(field) = e.fields.get_mut(key) else {
                    continue;
                };
                let value = str_at(answer, "value");
                if state != "undeliverable"
                    || (field.picks.is_empty() && field.custom.text.is_empty())
                {
                    if answer["custom"] == true {
                        field.picks.clear();
                        field.custom = edit(value);
                    } else {
                        field.picks = vec![value.into()];
                        field.custom = TextEdit::default();
                    }
                }
                status.insert(key.to_owned(), state.to_owned());
                if state == "admitted"
                    && let Some(at) = answer["deliveredAt"].as_i64()
                {
                    delivered_at.insert(key.to_owned(), at);
                }
            }
            if status.values().any(|state| state == "pending") {
                e.status = "Answers queued for delivery.".into();
            } else if e.status == "Answers queued for delivery." {
                e.status.clear();
            }
            e.bundle.status = status;
            e.bundle.delivered_at = delivered_at;
        }
        Ok(_) => {
            e.loaded = false;
            e.status = "The question card changed. Refresh and use its current revision.".into();
        }
        Err(message) => {
            e.loaded = false;
            e.failed = true;
            e.read_error = Some("questions.get".into());
            e.status = message;
        }
    }
}
