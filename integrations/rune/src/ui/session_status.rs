//! Read-only session liveness for the selected thread. Queue rows never request it.
use super::*;

const REFRESH: Duration = Duration::from_secs(5);
const UNKNOWN: &str = "Unknown";

impl State {
    fn current_session_id(&self) -> Option<String> {
        let id = field(self.selected_row()?, "sessionID");
        (!id.is_empty()).then(|| id.to_owned())
    }

    /// A different session starts at Unknown; the same session keeps its last
    /// confirmed value until the next non-blocking refresh.
    pub(super) fn reset_session_status(&mut self) {
        let key = self.current_session_id().unwrap_or_default();
        if self.session_key != key {
            self.session_key = key;
            self.session_status = "unknown".into();
            self.session_status_next = None;
            self.session_status_request = None;
        }
    }

    pub(super) fn ensure_session_status(&mut self) {
        if self.demo || self.show_projects || self.show_sessions {
            return;
        }
        let key = self.current_session_id().unwrap_or_default();
        if key.is_empty() {
            if !self.session_key.is_empty() {
                self.session_key.clear();
                self.session_status = "unknown".into();
                self.session_status_next = None;
                self.session_status_request = None;
            }
            return;
        }
        if self.session_key != key {
            self.reset_session_status();
        }
        // One request in flight per selected session. A stale receipt cannot
        // clear this flag because the handler only accepts its own RPC ID.
        if self
            .session_status_request
            .is_some_and(|id| self.pending.contains_key(&id))
        {
            return;
        }
        self.session_status_request = None;
        let now = Instant::now();
        if self.session_status_next.is_some_and(|at| at > now) {
            return;
        }
        self.session_status_next = Some(now + REFRESH);
        let Some(backend) = &self.backend else {
            self.session_status = "unknown".into();
            return;
        };
        let params = json!({"sessionID":key});
        match backend.request("session.status", params.clone()) {
            Ok(id) => {
                self.pending.insert(id, ("session.status".into(), params));
                self.session_status_request = Some(id);
            }
            Err(_) => {
                self.session_status = "unknown".into();
                self.session_status_request = None;
            }
        }
    }

    pub(super) fn receive_session_status(
        &mut self,
        id: u64,
        params: &Value,
        result: Result<Value, String>,
    ) {
        // Drop a receipt from an earlier visit while the current request is
        // still in flight, even when the same session was selected again.
        if self.session_status_request != Some(id) {
            return;
        }
        self.session_status_request = None;
        // Drop late receipts for a thread the user already left.
        if field(params, "sessionID") != self.session_key {
            return;
        }
        let status = match result {
            Ok(value) => match field(&value, "status") {
                "working" => "working",
                "waiting" => "waiting",
                "idle" => "idle",
                _ => "unknown",
            },
            Err(_) => "unknown",
        };
        self.session_status = status.into();
        self.session_status_next = Some(Instant::now() + REFRESH);
    }

    pub(super) fn session_status_text(&self) -> &'static str {
        match self.session_status.as_str() {
            "working" => "Working",
            "waiting" => "Waiting",
            "idle" => "Idle",
            _ => UNKNOWN,
        }
    }

    pub(super) fn session_status_tone(&self) -> crate::graphite::Tone {
        match self.session_status.as_str() {
            "working" => crate::graphite::OK,
            "waiting" => crate::graphite::SIGNAL,
            _ => crate::graphite::META,
        }
    }

    pub(super) fn session_status_description(&self) -> String {
        format!(
            "Session status: {}. Updates every 5 seconds.",
            self.session_status_text()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Backend;

    fn live(rows: usize) -> (State, std::sync::mpsc::Receiver<(u64, Value)>) {
        let mut s = State::default();
        crate::ui::fixture(&mut s);
        s.rows.truncate(rows.min(s.rows.len()));
        let (backend, requests, _responses) = Backend::test_channels();
        s.test_history_backend(backend);
        s.demo = false;
        (s, requests)
    }

    fn status_request(requests: &std::sync::mpsc::Receiver<(u64, Value)>) -> (u64, Value) {
        loop {
            let (id, request) = requests.try_recv().expect("session status request");
            if request["method"] == "session.status" {
                return (id, request);
            }
        }
    }

    fn ids(s: &State) -> Vec<String> {
        s.rows.iter().map(|row| field(row, "id").into()).collect()
    }

    #[test]
    fn selecting_one_row_requests_only_that_sessions_status() {
        let (mut s, requests) = live(3);
        let id = ids(&s)[1].clone();
        s.clear_selection();
        while requests.try_recv().is_ok() {}
        s.select(id.clone());
        let (_, request) = status_request(&requests);
        let expected = field(s.selected_row().unwrap(), "sessionID");
        assert_eq!(request["params"]["sessionID"], expected);
        assert!(!expected.is_empty());
        s.ensure_session_status();
        assert!(
            requests.try_recv().is_err(),
            "in-flight status must not be polled twice"
        );
    }

    #[test]
    fn switching_rows_drops_the_previous_sessions_late_receipt() {
        let (mut s, requests) = live(3);
        let first = ids(&s)[0].clone();
        let second = ids(&s)[1].clone();
        s.clear_selection();
        s.select(first.clone());
        let (first_rpc, first_params) = status_request(&requests);
        s.select(second.clone());
        let (second_rpc, second_params) = status_request(&requests);
        assert_ne!(
            first_params["params"]["sessionID"],
            second_params["params"]["sessionID"]
        );
        s.receive_session_status(
            first_rpc,
            &first_params["params"],
            Ok(json!({"status":"working"})),
        );
        assert_eq!(s.session_status_text(), "Unknown");
        s.receive_session_status(
            second_rpc,
            &second_params["params"],
            Ok(json!({"status":"waiting"})),
        );
        assert_eq!(s.session_status_text(), "Waiting");
    }

    #[test]
    fn returning_to_a_session_ignores_its_earlier_late_receipt() {
        let (mut s, requests) = live(3);
        let first = ids(&s)[0].clone();
        let second = ids(&s)[1].clone();
        s.clear_selection();
        s.select(first.clone());
        let (stale_rpc, stale_params) = status_request(&requests);
        s.select(second.clone());
        let _ = status_request(&requests);
        s.session_status_next = None;
        s.select(first);
        let (current_rpc, current_params) = status_request(&requests);
        assert_ne!(stale_rpc, current_rpc);
        s.receive_session_status(
            stale_rpc,
            &stale_params["params"],
            Ok(json!({"status":"working"})),
        );
        assert_eq!(s.session_status_text(), "Unknown");
        s.receive_session_status(
            current_rpc,
            &current_params["params"],
            Ok(json!({"status":"idle"})),
        );
        assert_eq!(s.session_status_text(), "Idle");
        s.receive_session_status(
            stale_rpc,
            &stale_params["params"],
            Ok(json!({"status":"working"})),
        );
        assert_eq!(s.session_status_text(), "Idle");
    }

    #[test]
    fn failure_and_malformed_status_fall_back_to_unknown_without_notice() {
        let (mut s, requests) = live(1);
        s.reset_session_status();
        s.ensure_session_status();
        let (rpc, request) = status_request(&requests);
        s.receive_session_status(rpc, &request["params"], Err("offline".into()));
        assert_eq!(s.session_status_text(), "Unknown");
        assert!(s.notice.is_empty());
        s.session_status_next = Some(Instant::now());
        s.ensure_session_status();
        let (rpc, request) = status_request(&requests);
        s.receive_session_status(rpc, &request["params"], Ok(json!({"status":"sleeping"})));
        assert_eq!(s.session_status_text(), "Unknown");
    }

    #[test]
    fn native_form_rows_request_status_through_the_same_session_id() {
        let (mut s, requests) = live(1);
        s.rows[0]["source"] = json!("native");
        s.rows[0]["sessionID"] = json!(r#"["local","session","ses_native"]"#);
        s.clear_selection();
        s.select(field(&s.rows[0], "id").into());
        let (_, request) = status_request(&requests);
        assert_eq!(
            request["params"]["sessionID"],
            r#"["local","session","ses_native"]"#
        );
    }

    #[test]
    fn status_text_is_compact_and_accessible_beside_the_session_name() {
        let (mut s, requests) = live(1);
        s.reset_session_status();
        s.ensure_session_status();
        let (rpc, request) = status_request(&requests);
        s.receive_session_status(rpc, &request["params"], Ok(json!({"status":"working"})));
        let mut ui = rune::Runtime::new(s, crate::ui::view, (560., 640.), rune::Env::default());
        ui.frame(0.);
        let element = ui
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("reader-session-status"))
            .expect("status beside name");
        assert_eq!(element.text.as_deref(), Some("Working"));
        assert!(element.rect[2] < 70., "compact label");
        let tree = ui.accessibility_json();
        let node = serde_json::to_string(&tree).unwrap();
        assert!(node.contains("Session status: Working. Updates every 5 seconds."));
        assert!(ui.presented("reader-session-name").is_some());
    }

    #[test]
    fn polling_updates_in_place_without_moving_focus() {
        let (mut s, requests) = live(1);
        s.reset_session_status();
        let mut ui = rune::Runtime::new(s, crate::ui::view, (1080., 760.), rune::Env::default());
        ui.frame(0.);
        ui.update(|_, tx| tx.focus("reader-pane", false));
        ui.update(|s, tx| {
            ui_poll_status(s, true, tx);
        });
        let (rpc, request) = status_request(&requests);
        let before = ui.presented("reader-session-name").unwrap().0;
        ui.update(|s, tx| {
            s.receive_session_status(rpc, &request["params"], Ok(json!({"status":"idle"})));
            ui_poll_status(s, true, tx);
        });
        ui.frame(0.);
        assert_eq!(ui.presented_focus_key(), Some("reader-pane"));
        assert_eq!(ui.presented("reader-session-name").unwrap().0, before);
        assert_eq!(ui.state.session_status_text(), "Idle");
        ui.update(|s, tx| ui_poll_status(s, true, tx));
        while let Ok((_, extra)) = requests.try_recv() {
            assert_ne!(
                extra["method"], "session.status",
                "next refresh waits for the five-second interval"
            );
        }
    }

    fn ui_poll_status(s: &mut State, visible: bool, tx: &mut rune::Tx) {
        // The app's poll hook owns cards and queue work; isolate the status
        // cadence so this test does not need a full snapshot backend.
        if visible {
            s.ensure_session_status();
        }
        tx.instant();
    }
}
