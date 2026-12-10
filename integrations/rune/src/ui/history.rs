//! Snapshot-first read-only history. Never seed cards, drafts or receipts from
//! a preview; every completion is fenced by both request ID and qualified thread.
use super::*;

pub(super) struct Prefetch {
    id: u64,
    thread: String,
    valid: bool,
}

impl State {
    pub(crate) fn recheck_history(&mut self) -> bool {
        self.invalidate_history_prefetch();
        self.history_request = None;
        self.load_history();
        self.history_request.is_some()
    }

    pub(super) fn invalidate_history_prefetch(&mut self) {
        if let Some(read) = &mut self.history_prefetch {
            read.valid = false;
        }
    }

    fn warm_neighbor(&mut self) {
        if !self.window_visible || self.show_projects || self.history_prefetch.is_some() {
            return;
        }
        let queue = self.queue();
        let Some(index) = queue
            .iter()
            .position(|row| Some(field(row, "id")) == self.selected.as_deref())
        else {
            return;
        };
        let current = field(queue[index], "threadID");
        let different = |row: &&&Value| field(row, "threadID") != current;
        let next = queue[index + 1..].iter().find(different);
        let previous = queue[..index].iter().rev().find(different);
        let Some(row) = (if self.browse_up {
            previous.or(next)
        } else {
            next.or(previous)
        }) else {
            return;
        };
        let thread = field(row, "threadID").to_owned();
        if field(row, "source") != "message"
            || thread.is_empty()
            || self.history_cache.contains_key(&thread)
        {
            return;
        }
        let params = json!({"threadID":thread});
        // A dropped speculative read is never a user-visible connection error.
        if let Some(id) = self
            .backend
            .as_ref()
            .and_then(|b| b.request("history", params.clone()).ok())
        {
            self.pending.insert(id, ("history".into(), params));
            self.history_prefetch = Some(Prefetch {
                id,
                thread,
                valid: true,
            });
        }
    }

    fn cache_history(&mut self, thread: &str, data: Value) {
        let mut rows: Vec<_> = data
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| field(r, "threadID") == thread)
            .cloned()
            .collect();
        rows.drain(..rows.len().saturating_sub(1000));
        if self.history_cache.len() >= 32
            && !self.history_cache.contains_key(thread)
            && let Some(key) = self
                .history_cache
                .keys()
                .find(|k| {
                    self.selected_row()
                        .is_none_or(|r| field(r, "threadID") != k.as_str())
                })
                .cloned()
        {
            self.history_cache.remove(&key);
        }
        self.history_cache.insert(thread.to_owned(), rows);
    }
    #[cfg(test)]
    pub(crate) fn test_history_backend(&mut self, backend: Backend) {
        self.backend = Some(backend);
    }

    pub(crate) fn refresh_display_history(&mut self) {
        self.history = self
            .selected_row()
            .filter(|row| field(row, "source") == "message")
            .map(|row| self.preview_history(field(row, "threadID")))
            .unwrap_or_default();
    }

    pub(super) fn preview_selected_history(&mut self) {
        cards::clear_delivery_check(self);
        self.history_request = None;
        self.history = self
            .selected_row()
            .filter(|row| field(row, "source") == "message")
            .map(|row| self.preview_history(field(row, "threadID")))
            .unwrap_or_default();
    }

    fn preview_history(&self, thread: &str) -> Vec<Value> {
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .filter(|row| field(row, "source") == "message" && field(row, "threadID") == thread)
            // Snapshot posts are display-only; saved reply previews are merged below.
            .map(|row| {
                json!({
                    "messageID": row["messageID"], "threadID": row["threadID"],
                    "body": row["body"], "brief": row["card"]["brief"], "createdAt": row["createdAt"], "revision": row["revision"]
                })
            })
            .collect();
        // Only immutable display activity may survive revalidation. A revised
        // snapshot message always wins, and cached rows never reach card state
        // or read receipts. Step edits stay valid across message revisions.
        if let Some(cached) = self.history_cache.get(thread) {
            let posts: HashMap<_, _> = cached
                .iter()
                .filter(|e| !e["activity"].is_object())
                .map(|e| (field(e, "messageID"), e))
                .collect();
            for row in &mut rows {
                if let Some(fresh) = posts.get(field(row, "messageID")).filter(|entry| {
                    entry["revision"]
                        .as_i64()
                        .is_some_and(|revision| revision >= row["revision"].as_i64().unwrap_or(0))
                }) {
                    row["body"] = fresh["body"].clone();
                    row["brief"] = fresh["card"]["brief"].clone();
                    row["revision"] = fresh["revision"].clone();
                    row["createdAt"] = fresh["createdAt"].clone();
                }
            }
            // History can include a just-published post before the next queue
            // snapshot. Keep it as display-only context, never a queue action.
            let mut revisions: HashMap<String, Option<i64>> = rows
                .iter()
                .map(|e| (field(e, "messageID").to_string(), e["revision"].as_i64()))
                .collect();
            for entry in cached.iter().filter(|e| !e["activity"].is_object()) {
                if let std::collections::hash_map::Entry::Vacant(slot) =
                    revisions.entry(field(entry, "messageID").to_string())
                {
                    slot.insert(entry["revision"].as_i64());
                    rows.push(json!({
                        "messageID": entry["messageID"], "threadID": entry["threadID"],
                        "body": entry["body"], "brief": entry["card"]["brief"], "createdAt": entry["createdAt"], "revision": entry["revision"]
                    }));
                }
            }
            let activity = cached
                .iter()
                .filter(|entry| {
                    let activity = &entry["activity"];
                    activity["type"] == "checklist_steps_updated"
                        || activity.is_object()
                            && entry["revision"].as_i64().is_some_and(|rev| {
                                revisions.get(field(entry, "messageID")) == Some(&Some(rev))
                            })
                })
                .cloned()
                .collect::<Vec<_>>();
            rows.extend(activity);
        }
        // Old sources omit replyPreview and continue using lazy history/cache.
        // Full cached activity wins over a shortened snapshot preview.
        for row in self
            .rows
            .iter()
            .filter(|row| field(row, "source") == "message" && field(row, "threadID") == thread)
        {
            for reply in row["replyPreview"].as_array().into_iter().flatten().take(8) {
                let entry = json!({"messageID":row["messageID"],"threadID":row["threadID"],
                    "revision":row["revision"],"createdAt":reply["at"],
                    "activity":{"type":"reply","reply":reply}});
                merge_reply(&mut rows, entry, false);
            }
        }
        for entry in cards::submitted_history(&self.cards, thread) {
            merge_reply(&mut rows, entry, false);
        }
        rows.sort_by_key(|row| row["createdAt"].as_i64().unwrap_or_default());
        rows
    }

    pub(super) fn load_history(&mut self) {
        let Some(thread) = self
            .selected_row()
            .filter(|row| field(row, "source") == "message")
            .map(|row| field(row, "threadID").to_owned())
            .filter(|thread| !thread.is_empty())
        else {
            return;
        };
        if self
            .history_request
            .as_ref()
            .is_some_and(|(_, current)| current == &thread)
        {
            return;
        }
        self.history = self.preview_history(&thread);
        if let Some(read) = &self.history_prefetch
            && read.valid
            && read.thread == thread
        {
            self.history_request = Some((read.id, thread));
            return;
        }
        if let Some(id) = self.request("history", json!({"threadID": thread})) {
            self.history_request = Some((id, thread));
        }
    }

    pub(super) fn receive_history(
        &mut self,
        id: u64,
        params: &Value,
        result: Result<Value, String>,
    ) {
        let thread = field(params, "threadID");
        let foreground = self
            .history_request
            .as_ref()
            .is_some_and(|(active, target)| *active == id && target == thread)
            && self
                .selected_row()
                .is_some_and(|r| field(r, "source") == "message" && field(r, "threadID") == thread);
        if self.history_prefetch.as_ref().is_some_and(|p| p.id == id) {
            let read = self.history_prefetch.take().unwrap();
            if !read.valid || read.thread != thread {
                return;
            }
            if !foreground {
                if let Ok(value) = result {
                    self.cache_history(thread, value);
                }
                return;
            }
        }
        if !foreground {
            return;
        }
        // Keep the accepted request identity until selection/refresh changes:
        // repeated selection/show calls must not restart a completed read.
        match result {
            Ok(value) => {
                cards::checked_reply_delivery(self, thread, value.as_array().map(Vec::as_slice));
                self.cache_history(thread, value);
                // Snapshot revisions can advance while a read is in flight.
                // Merge authoritative activity against the latest known rows.
                self.history = self.preview_history(thread);
                self.warm_neighbor();
            }
            Err(error) => {
                cards::checked_reply_delivery(self, thread, None);
                self.notice = error;
            }
        }
    }
}

// Request IDs are scoped to a qualified message; equal text is never identity.
fn merge_reply(rows: &mut Vec<Value>, incoming: Value, prefer_incoming: bool) {
    let reply = &incoming["activity"]["reply"];
    let existing = rows.iter_mut().find(|row| {
        let other = &row["activity"]["reply"];
        row["messageID"] == incoming["messageID"]
            && row["activity"]["type"] == "reply"
            && ((!field(reply, "id").is_empty() && other["id"] == reply["id"])
                || (!field(reply, "requestID").is_empty()
                    && other["requestID"] == reply["requestID"]))
    });
    if let Some(existing) = existing {
        let old = &existing["activity"]["reply"];
        let rank = |v: &Value| match field(v, "status") {
            "admitted" | "undeliverable" => 2,
            "pending" => 1,
            _ => 0,
        };
        if rank(reply) > rank(old)
            || (rank(reply) == rank(old)
                && (prefer_incoming || (old["truncated"] == true && reply["truncated"] != true)))
        {
            *existing = incoming;
        }
    } else {
        rows.push(incoming);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State {
            demo: true,
            rows: vec![
                json!({"id":"a","messageID":"a","source":"message","threadID":"one","body":"first","createdAt":1,"revision":1,"receipt":{"at":2}}),
                json!({"id":"b","messageID":"b","source":"message","threadID":"one","body":"second","createdAt":2,"revision":1}),
                json!({"id":"c","messageID":"c","source":"message","threadID":"two","body":"other","createdAt":3,"revision":1}),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn adjacent_thread_is_warm_on_selection_without_speculative_receipts_or_drafts() {
        let mut s = state();
        for row in &mut s.rows {
            row["disposition"] = json!("open");
        }
        let (backend, requests, _) = Backend::test_channels();
        s.demo = false;
        s.window_visible = true;
        s.backend = Some(backend);
        s.select("c".into());
        let (id, params) = s.history_request.clone().unwrap();
        let _ = requests.try_iter().count();
        s.receive_history(id, &json!({"threadID":params}), Ok(json!([])));
        let issued = requests.try_iter().collect::<Vec<_>>();
        assert_eq!(issued.len(), 1, "exactly one background read");
        assert_eq!(issued[0].1["method"], "history");
        assert_eq!(issued[0].1["params"]["threadID"], "one");
        let receipt = json!({"messageID":"a","threadID":"one","revision":1,"createdAt":7,
            "activity":{"type":"receipt","receipt":{"at":7}}});
        s.receive_history(issued[0].0, &issued[0].1["params"], Ok(json!([receipt])));
        assert_eq!(s.selected.as_deref(), Some("c"));
        assert!(!s.history.contains(&receipt));
        s.select("b".into());
        assert!(
            s.history.contains(&receipt),
            "full history visible before the foreground RPC returns"
        );
        assert!(s.read.is_empty());
    }

    #[test]
    fn selecting_during_a_prefetch_reuses_it_but_invalidation_forces_a_fresh_read() {
        let mut s = state();
        for row in &mut s.rows {
            row["disposition"] = json!("open");
        }
        let (backend, requests, _) = Backend::test_channels();
        s.backend = Some(backend);
        s.demo = false;
        s.select("c".into());
        let _ = requests.try_iter().count();
        s.warm_neighbor();
        assert!(
            requests.try_recv().is_err(),
            "no speculation for a hidden window"
        );
        s.window_visible = true;
        s.warm_neighbor();
        let (prefetch, request) = requests.try_recv().unwrap();
        s.select("b".into());
        assert_eq!(s.history_request, Some((prefetch, "one".into())));
        assert!(!requests.try_iter().any(|(_, r)| r["method"] == "history"));
        s.invalidate_history_prefetch();
        s.preview_selected_history();
        s.show_thread();
        assert_ne!(s.history_request.as_ref().unwrap().0, prefetch);
        s.receive_history(
            prefetch,
            &request["params"],
            Err("outdated speculative error".into()),
        );
        assert!(s.notice.is_empty() && s.history_prefetch.is_none());
        assert!(!s.history_cache.contains_key("one"));
    }

    #[test]
    fn cold_snapshot_reply_is_immediate_and_full_history_reconciles_once() {
        let mut s = state();
        s.rows[0]["replyPreview"] = json!([{"id":"r","requestID":"send","kind":"answer",
            "text":"preview","truncated":true,"at":2,"status":"admitted"}]);
        s.select("a".into());
        assert_eq!(s.history.len(), 3);
        assert_eq!(s.history[2]["activity"]["reply"]["text"], "preview");
        s.history_request = Some((1, "one".into()));
        s.receive_history(1, &json!({"threadID":"one"}), Ok(json!([
            {"messageID":"a","threadID":"one","revision":1,"createdAt":1,"body":"first"},
            {"messageID":"a","threadID":"one","revision":1,"createdAt":2,"activity":{"type":"reply",
                "reply":{"id":"r","requestID":"send","kind":"answer","text":"full answer","at":2,"status":"admitted"}}}
        ])));
        s.select("c".into());
        s.select("a".into());
        let replies: Vec<_> = s
            .history
            .iter()
            .filter(|row| row["activity"]["type"] == "reply")
            .collect();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["activity"]["reply"]["text"], "full answer");
        assert!(s.read.is_empty());
    }

    #[test]
    fn stale_pending_preview_cannot_downgrade_confirmed_delivery_or_cross_message_identity() {
        let mut rows = vec![json!({"messageID":"a","activity":{"type":"reply",
            "reply":{"id":"r","requestID":"send","status":"admitted","text":"confirmed"}}})];
        merge_reply(
            &mut rows,
            json!({"messageID":"a","activity":{"type":"reply",
            "reply":{"id":"local","requestID":"send","status":"sending","text":"local"}}}),
            false,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["activity"]["reply"]["status"], "admitted");
        merge_reply(
            &mut rows,
            json!({"messageID":"b","activity":{"type":"reply",
            "reply":{"id":"other","requestID":"send","status":"sending"}}}),
            false,
        );
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn selection_displays_snapshot_without_waiting_and_does_not_repeat() {
        let mut s = state();
        s.select("a".into());
        assert_eq!(s.history.len(), 2);
        assert!(s.history[0].get("receipt").is_none());
        assert!(s.history[0].get("card").is_none());
        s.history
            .push(json!({"threadID":"one","activity":{"type":"receipt"}}));
        s.select("a".into());
        assert_eq!(s.history.len(), 3);
        s.select("c".into());
        assert_eq!(s.history.len(), 1);
        assert_eq!(s.history[0]["body"], "other");
    }

    #[test]
    fn late_responses_and_errors_cannot_replace_revisited_thread() {
        let mut s = state();
        s.select("a".into());
        s.history_request = Some((3, "one".into()));
        s.receive_history(1, &json!({"threadID":"one"}), Ok(json!([])));
        s.receive_history(2, &json!({"threadID":"two"}), Err("old failure".into()));
        assert_eq!(s.history.len(), 2);
        assert!(s.notice.is_empty());
        s.receive_history(
            3,
            &json!({"threadID":"one"}),
            Ok(json!([
                {"threadID":"one","messageID":"a","body":"fresh","revision":2,"createdAt":1}, {"threadID":"two","body":"wrong"}
            ])),
        );
        assert_eq!(s.history.len(), 2);
        assert_eq!(s.history[0]["body"], "fresh");
        s.show_thread();
        assert_eq!(s.history[0]["body"], "fresh");
        s.select("b".into());
        assert_eq!(s.history[0]["body"], "fresh");
        assert_eq!(s.history_request, Some((3, "one".into())));
    }

    #[test]
    fn invalidation_discards_receipts_and_fences_old_history() {
        let mut s = state();
        s.select("a".into());
        s.history_request = Some((1, "one".into()));
        s.history
            .push(json!({"threadID":"one","activity":{"type":"receipt"}}));
        s.preview_selected_history();
        s.receive_history(
            1,
            &json!({"threadID":"one"}),
            Ok(json!([
                {"threadID":"one","activity":{"type":"receipt"}}
            ])),
        );
        assert_eq!(s.history.len(), 2);
        assert!(s.history.iter().all(|row| row.get("activity").is_none()));
        assert!(s.read.is_empty());
    }

    #[test]
    fn warm_reopen_keeps_activity_but_new_snapshot_revision_wins() {
        let mut s = state();
        s.select("a".into());
        s.history_request = Some((1, "one".into()));
        s.receive_history(1, &json!({"threadID":"one"}), Ok(json!([
            {"threadID":"one","messageID":"a","body":"first","revision":1,"createdAt":1},
            {"threadID":"one","messageID":"a","revision":1,"createdAt":2,"activity":{"type":"reply","reply":{"text":"cached reply"}}},
            {"threadID":"one","messageID":"a","revision":1,"createdAt":3,"activity":{"type":"receipt"}}
        ])));
        s.select("c".into());
        s.select("a".into());
        assert_eq!(s.history.len(), 4);
        s.preview_selected_history();
        assert_eq!(
            s.history.len(),
            4,
            "unrelated invalidation preserves activity"
        );
        s.history_request = Some((2, "one".into()));
        s.receive_history(2, &json!({"threadID":"one"}), Err("offline".into()));
        assert_eq!(s.history.len(), 4, "failed revalidation preserves preview");
        s.rows[0]["revision"] = json!(2);
        s.rows[0]["body"] = json!("revised snapshot");
        s.preview_selected_history();
        assert_eq!(s.history.len(), 2);
        assert_eq!(s.history[0]["body"], "revised snapshot");
        assert!(
            s.read.is_empty(),
            "display cache cannot manufacture read receipts"
        );
    }

    #[test]
    #[ignore = "synthetic timing experiment; no service or private data"]
    fn snapshot_selection_timing() {
        let mut s = state();
        s.history_cache.insert("one".into(), vec![
            json!({"threadID":"one","messageID":"a","revision":1,"createdAt":2,"activity":{"type":"reply","reply":{"text":"cached reply"}}}),
        ]);
        for i in 0..2000 {
            s.rows
                .push(json!({"id":format!("extra-{i}"),"source":"message","threadID":"other"}));
        }
        let started = Instant::now();
        for i in 0..1000 {
            s.select(if i % 2 == 0 { "a" } else { "c" }.into());
        }
        eprintln!(
            "1000 warm snapshot/cache selections over 2003 synthetic rows: {:?}; no RPC wait",
            started.elapsed()
        );
    }
}
