use super::*;
use crate::{sidekick_browser as browser, ui::sidekick};
use rune::Tx;
use std::{
    env, fs,
    fs::File,
    io::{self, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const START_TIMEOUT: Duration = Duration::from_secs(12);
const WINDOW_CLOSE_GRACE: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const MAX_OUTPUT: u64 = 1024 * 1024;

pub(super) struct Review {
    child: Child,
    directory: tempfile::TempDir,
    target: Option<browser::Target>,
    started: Instant,
    engine_closed_at: Option<Instant>,
}

impl Review {
    fn start(body: &str) -> io::Result<Self> {
        let cli = env::var_os("INBOX_PLANNOTATOR").unwrap_or_else(|| {
            env::home_dir()
                .map(|home| home.join(".local/bin/plannotator"))
                .filter(|path| path.is_file())
                .map_or_else(|| "plannotator".into(), |path| path.into_os_string())
        });
        Self::spawn(&mut Command::new(cli), body)
    }

    fn spawn(command: &mut Command, body: &str) -> io::Result<Self> {
        let mut builder = tempfile::Builder::new();
        builder.prefix("inbox-card-annotation-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let directory = builder.tempdir()?;
        let root = directory.path();
        let card = root.join("card.md");
        let mut options = File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(&card)?.write_all(body.as_bytes())?;
        let child = command
            .args(["annotate"])
            .arg(&card)
            .args([
                "--browser",
                "none",
                "--json",
                "--title",
                "Annotate Inbox card",
            ])
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .env("TMPDIR", root)
            .env("PATH", env::var_os("PATH").unwrap_or_default())
            .env("PLANNOTATOR_BROWSER", "none")
            .env("PLANNOTATOR_SKIP_BROWSER_OPEN", "1")
            .env("PLANNOTATOR_AUTO_UPDATE", "0")
            .env("PLANNOTATOR_DATA_DIR", root.join("data"))
            .env("PLANNOTATOR_READY_FILE", root.join("ready.json"))
            .stdin(Stdio::null())
            .stdout(File::create(root.join("result"))?)
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self {
            child,
            directory,
            target: None,
            started: Instant::now(),
            engine_closed_at: None,
        })
    }

    fn poll(&mut self, now: Instant, engine_closed: bool) -> io::Result<Event> {
        let root = self.directory.path();
        if fs::metadata(root.join("result"))?.len() > MAX_OUTPUT {
            return Err(io::Error::other(
                "Plannotator output exceeds its size limit",
            ));
        }
        if let Some(exit) = self.child.try_wait()? {
            if !exit.success() {
                return Err(io::Error::other("Plannotator exited unsuccessfully"));
            }
            return Ok(Event::Finished(result(&read(root, "result")?)?));
        }
        if self.target.is_none() {
            match read(root, "ready.json") {
                Ok(data) => {
                    if let Some(url) = ready_url(&data) {
                        return Ok(Event::Ready(url));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            if now.saturating_duration_since(self.started) >= START_TIMEOUT {
                return Err(io::Error::other("Plannotator startup timed out"));
            }
        }
        if engine_closed {
            // Plannotator may close its own browser after posting the decision,
            // just before the CLI exits. Keep that result eligible briefly.
            let closed = *self.engine_closed_at.get_or_insert(now);
            if now.saturating_duration_since(closed) >= WINDOW_CLOSE_GRACE {
                return Ok(Event::Finished(None));
            }
        }
        Ok(Event::Waiting)
    }
}

impl Drop for Review {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        // The private directory is dropped only after its CLI has been reaped.
    }
}

fn read(root: &Path, file: &str) -> io::Result<String> {
    let mut text = String::new();
    File::open(root.join(file))?
        .take(MAX_OUTPUT + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > MAX_OUTPUT {
        return Err(io::Error::other(
            "Plannotator output exceeds its size limit",
        ));
    }
    Ok(text)
}

fn ready_url(text: &str) -> Option<String> {
    let details: Value = serde_json::from_str(text).ok()?;
    if details["isRemote"] != false {
        return None;
    }
    let url = details["url"].as_str()?;
    let address = url
        .strip_prefix("http://localhost:")
        .or_else(|| url.strip_prefix("http://127.0.0.1:"))?;
    let port = address.strip_suffix('/').unwrap_or(address);
    if !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let port = port.parse::<u16>().ok()?;
    (port != 0 && details["port"] == port).then(|| url.to_owned())
}

fn result(text: &str) -> io::Result<Option<String>> {
    let value: Value = serde_json::from_str(text)?;
    let Some(decision) = value["decision"].as_str() else {
        return Err(io::Error::other("Plannotator returned no decision"));
    };
    Ok((decision == "annotated")
        .then(|| value["feedback"].as_str().unwrap_or_default())
        .filter(|feedback| !feedback.trim().is_empty())
        .map(str::to_owned))
}

enum Event {
    Waiting,
    Ready(String),
    Finished(Option<String>),
}

pub(super) fn available(row: &Value, editor: &Editor) -> bool {
    str_at(row, "source") == "message"
        && row["body"].is_string()
        && has_reply_field(row, editor)
        && editor.loaded
        && !editor.busy
        && !editor.settled
        && !editor.uncertain
        && !editor.checklist_writes.reloading
        && editor.annotation.is_none()
}

pub(super) fn control(row: &Value, editor: &Editor) -> El {
    if editor.annotation.is_some() {
        let id = str_at(row, "id").to_owned();
        return icon_tool_face("Cancel annotation", "M4 4l8 8m0-8-8 8", false)
            .key("card-cancel-annotation")
            .help("Cancel annotation (c)")
            .on_press(move |s: &mut State, tx: &mut Tx| cancel(s, &id, tx));
    }
    let disabled = !available(row, editor);
    let button = icon_tool_face("Annotate in Plannotator", PENCIL, disabled)
        .key("card-annotate")
        .help("Annotate in Plannotator (a)")
        .disabled(disabled);
    if disabled {
        button
    } else {
        button.on_press(start)
    }
}

// Read the current reader snapshot at activation. The editor can still belong to
// a previous revision, and the queue body alone may be only a short introduction.
fn document(row: &Value) -> String {
    let card = &row["card"];
    let mut sections = Vec::new();
    let mut add = |text: &str| {
        if !text.trim().is_empty() && !sections.iter().any(|s: &String| s == text) {
            sections.push(text.to_owned());
        }
    };
    add(str_at(row, "body"));
    add(str_at(card, "brief"));
    add(str_at(card, "recommendation"));
    for item in card["evidence"].as_array().into_iter().flatten() {
        add(str_at(item, "caption"));
    }
    for choice in card["choices"].as_array().into_iter().flatten() {
        add(&format!(
            "- {}: {}",
            str_at(choice, "label"),
            str_at(choice, "consequence")
        ));
    }
    for step in card["steps"].as_array().into_iter().flatten() {
        add(&format!("- {}", str_at(step, "label")));
    }
    if card["kind"] == "goal" {
        let outcome = &card["outcome"];
        add(str_at(outcome, "headline"));
        for key in ["criterion", "needed", "from"] {
            add(str_at(&outcome["blocking"], key));
        }
        for (key, title) in [("verified", "Verified"), ("unconfirmed", "Unconfirmed")] {
            for fact in outcome[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                add(&format!("- {title}: {fact}"));
            }
        }
        add(str_at(card, "objective"));
        add(str_at(card, "reason"));
    }
    sections.join("\n\n")
}

pub(super) fn start(s: &mut State, tx: &mut Tx) {
    let Some(row) = s.selected_row() else {
        return;
    };
    let id = str_at(row, "id").to_owned();
    if !s
        .cards
        .entries
        .get(&id)
        .is_some_and(|editor| available(row, editor))
    {
        return;
    }
    if s.demo {
        entry(s, &id).status = "Preview only: annotate in Plannotator.".into();
        return;
    }
    let review = Review::start(&document(row));
    let e = entry(s, &id);
    match review {
        Ok(review) => {
            e.annotation = Some(review);
            e.status = "Opening Plannotator…".into();
            tx.wake_after(POLL_INTERVAL);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            e.status =
                "Plannotator is unavailable. Set INBOX_PLANNOTATOR to its executable.".into();
        }
        Err(_) => e.status = "Could not start Plannotator.".into(),
    }
}

pub(crate) fn target(s: &State, id: &str) -> Option<browser::Target> {
    s.cards.entries.get(id)?.annotation.as_ref()?.target.clone()
}

pub(crate) fn cancel(s: &mut State, id: &str, tx: &mut Tx) {
    finish(s, id, Ok(None), tx);
}

pub(crate) fn cancel_all(s: &mut State) {
    for editor in s.cards.entries.values_mut() {
        editor.annotation = None;
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx, now: Instant) -> bool {
    let ids: Vec<_> = s
        .cards
        .entries
        .iter()
        .filter(|(_, editor)| editor.annotation.is_some())
        .map(|(id, _)| id.clone())
        .collect();
    let mut changed = false;
    for id in ids {
        let engine_closed = target(s, &id).is_some_and(|target| browser::engine_closed(s, &target));
        let review = entry(s, &id).annotation.as_mut().unwrap();
        match review.poll(now, engine_closed) {
            Ok(Event::Waiting) => {}
            Ok(Event::Ready(url)) => {
                let target = browser::annotation_target(&id, url);
                review.target = Some(target);
                entry(s, &id).status = "Plannotator feedback will be added to your draft.".into();
                sidekick::show_annotation(s, &id, tx);
                changed = true;
            }
            Ok(Event::Finished(feedback)) => {
                finish(s, &id, Ok(feedback), tx);
                changed = true;
            }
            Err(_) => {
                finish(s, &id, Err(()), tx);
                changed = true;
            }
        }
        if s.cards.entries[&id].annotation.is_some() {
            tx.wake_after(POLL_INTERVAL);
        }
    }
    changed
}

fn finish(s: &mut State, id: &str, feedback: Result<Option<String>, ()>, tx: &mut Tx) {
    let Some(review) = s
        .cards
        .entries
        .get_mut(id)
        .and_then(|e| e.annotation.take())
    else {
        return; // A user cancellation has already consumed ownership of this result.
    };
    let target = review.target.clone();
    drop(review);
    let e = entry(s, id);
    let appended = match feedback {
        Ok(Some(text)) => {
            let end = e.text.text.len();
            e.text.set_selection(end, end);
            if end > 0 {
                e.text.insert("\n\n");
            }
            e.text.insert(&text);
            changed(s, id);
            let e = entry(s, id);
            if e.status.is_empty() {
                e.status = "Plannotator feedback added to your draft.".into();
            }
            true
        }
        Ok(None) => {
            e.status = "No Plannotator feedback added.".into();
            false
        }
        Err(()) => {
            e.status = "Plannotator ended without a result.".into();
            false
        }
    };
    sidekick::finish_annotation(s, id, target.as_ref(), appended, tx);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn test_review(script: &str, body: &str) -> Review {
        Review::spawn(Command::new("/bin/sh").arg("-c").arg(script), body).unwrap()
    }

    const CARD_A: &str = r#"["remote","message","a"]"#;
    const CARD_B: &str = r#"["remote","message","b"]"#;

    fn two_cards() -> State {
        let session = r#"["remote","session","one-session"]"#;
        let mut s = State::default();
        s.demo = true;
        s.rows = [CARD_A, CARD_B]
            .map(|id| {
                json!({
                    "id": id, "source": "message", "sourceID": "remote",
                    "sessionID": session, "title": id, "priority": "async",
                    "revision": 1, "disposition": "open", "body": "Exact message body",
                    "card": {"kind": "decision", "brief": "Different brief"}
                })
            })
            .into();
        s.rows[1]["card"] = json!({
            "kind": "review", "brief": "Different brief", "url": "https://example.test/review"
        });
        s.selected = Some(CARD_A.into());
        select(&mut s);
        s.selected = Some(CARD_B.into());
        select(&mut s);
        s.selected = Some(CARD_A.into());
        select(&mut s);
        s
    }

    fn install_review(s: &mut State, tx: &mut Tx, id: &str, port: u16) -> browser::Target {
        let target = browser::annotation_target(id, format!("http://localhost:{port}"));
        let mut review = test_review("exec /bin/sleep 30", "Exact message body");
        review.target = Some(target.clone());
        entry(s, id).annotation = Some(review);
        sidekick::show_annotation(s, id, tx);
        target
    }

    #[test]
    #[ignore = "requires installed Plannotator; reads its private loopback document without a browser"]
    fn plannotator_serves_the_selected_message_and_returns_feedback() {
        fn api(url: &str, feedback: Option<&str>) -> Value {
            let mut curl = Command::new("/usr/bin/curl");
            curl.args(["-q", "--noproxy", "*", "--max-time", "3", "-fsS"]);
            let base = url.trim_end_matches('/');
            if let Some(text) = feedback {
                curl.arg(format!("{base}/api/feedback")).arg("--json").arg(json!({
                    "feedback":text, "annotations":[{"type":"COMMENT","text":text,"originalText":"Привет"}]
                }).to_string());
            } else {
                curl.arg(format!("{base}/api/plan"));
            }
            let response = curl.output().unwrap();
            assert!(response.status.success());
            serde_json::from_slice(&response.stdout).unwrap()
        }
        let mut s = two_cards();
        let mut tx = Tx::default();
        let local = r#"["local","message","a"]"#;
        let mut later = s.rows[1].clone();
        later["threadID"] = json!("same-thread");
        later["body"] = json!("Later update");
        s.rows.push(later);
        s.rows[0]["threadID"] = json!("same-thread");
        s.rows[1]["id"] = json!(local);
        s.rows[1]["sourceID"] = json!("local");
        s.rows[1]["sessionID"] = json!(r#"["local","session","one-session"]"#);
        s.rows[1]["body"] = json!("Local");
        s.rows[1]["card"]["brief"] = json!("Только здесь");
        s.rows[0]["body"] = json!("Remote");
        s.rows[0]["card"]["brief"] = json!("Old");
        s.selected = Some(local.into());
        select(&mut s);
        let explicit = browser::target(&s, s.selected_row().unwrap()).unwrap();
        s.rows[0]["revision"] = json!(2);
        s.rows[0]["card"]["brief"] = json!("Привет **мир**\n\n```rs\nlet x = 2;\n```\n");
        let mut urls = Vec::new();
        for id in [CARD_A, local] {
            s.selected = Some(id.into());
            select(&mut s);
            entry(&mut s, id).text = edit("existing");
            s.demo = false;
            start(&mut s, &mut tx);
            s.demo = true;
            let review = entry(&mut s, id).annotation.as_mut().unwrap();
            let url = loop {
                match review.poll(Instant::now(), false).unwrap() {
                    Event::Ready(url) => break url,
                    Event::Waiting => std::thread::sleep(POLL_INTERVAL),
                    _ => panic!("early exit"),
                }
            };
            urls.push(url);
        }
        poll(&mut s, &mut tx, Instant::now());
        for ((id, expected), url) in [
            (
                CARD_A,
                "Remote\n\nПривет **мир**\n\n```rs\nlet x = 2;\n```\n",
            ),
            (local, "Local\n\nТолько здесь"),
        ]
        .into_iter()
        .zip(&urls)
        {
            assert_eq!(
                target(&s, id),
                Some(browser::annotation_target(id, url.clone()))
            );
            let served = api(url, None);
            eprintln!("{id} /api/plan: {}", served["plan"]);
            assert_eq!(served["plan"], expected);
        }
        assert_eq!(api(&urls[0], Some("комментарий"))["ok"], true);
        let deadline = Instant::now() + START_TIMEOUT;
        while entry(&mut s, CARD_A).annotation.is_some() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(POLL_INTERVAL);
            poll(&mut s, &mut tx, Instant::now());
        }
        assert_eq!(entry(&mut s, CARD_A).text.text, "existing\n\nкомментарий");
        assert_eq!(entry(&mut s, local).text.text, "existing");
        cancel(&mut s, local, &mut tx);
        assert_eq!(
            browser::target(&s, s.selected_row().unwrap()),
            Some(explicit)
        );
    }

    #[test]
    fn annotation_keeps_markdown_once_and_omits_review_destination() {
        let body = "\n# Привет\n\n    code\r\n";
        let mut row = json!({"body":body, "card":{"kind":"review","brief":body,"url":"https://example.test"}});
        assert_eq!(document(&row), body);
        row["card"]["brief"] = json!("Подробности");
        assert_eq!(document(&row), format!("{body}\n\nПодробности"));
        assert_eq!(
            document(&json!({"body":"text", "card":{"brief":"    text"}})),
            "text\n\n    text"
        );
        row["card"]["evidence"] = json!([{"caption":"Результат", "source":"private.png"}]);
        assert_eq!(
            document(&row),
            format!("{body}\n\nПодробности\n\nРезультат")
        );
        row["card"] = Value::Null;
        assert_eq!(document(&row), body);
    }

    #[test]
    fn annotation_includes_the_request_beyond_the_intro() {
        let row = json!({"body":"Summary", "card":{"kind":"decision", "brief":"Details",
            "recommendation":"Choose A", "choices":[{"label":"A","consequence":"Works"}]}});
        assert_eq!(
            document(&row),
            "Summary\n\nDetails\n\nChoose A\n\n- A: Works"
        );
        let row = json!({"body":"Steps", "card":{"kind":"checklist","steps":[{"label":"Check"}]}});
        assert_eq!(document(&row), "Steps\n\n- Check");
        let row = json!({"body":"Done", "card":{"kind":"goal","objective":"Try","outcome":{"headline":"Done","verified":["Works"]}}});
        assert_eq!(document(&row), "Done\n\n- Verified: Works\n\nTry");
    }

    #[test]
    fn exact_markdown_and_private_cli_environment() {
        let body = "\n# Exact body\n\n  indented ©\r\n";
        let mut review = test_review(
            r#"test "$PLANNOTATOR_BROWSER" = none &&
               test "$PLANNOTATOR_SKIP_BROWSER_OPEN" = 1 &&
               test "$PLANNOTATOR_AUTO_UPDATE" = 0 &&
               test "$HOME" = "$TMPDIR" &&
               test "$HOME/data" = "$PLANNOTATOR_DATA_DIR" &&
               test "$4" = "--json" &&
               printf '%s' '{"decision":"annotated","feedback":"  exact feedback\n"}'"#,
            body,
        );
        let root = review.directory.path().to_owned();
        assert_eq!(fs::read(root.join("card.md")).unwrap(), body.as_bytes());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&root).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert!(review.child.wait().unwrap().success());
        assert!(matches!(
            review.poll(Instant::now(), false).unwrap(),
            Event::Finished(Some(text)) if text == "  exact feedback\n"
        ));
        drop(review);
        assert!(!root.exists());
    }

    #[test]
    fn readiness_requires_local_protocol_and_engine_close_leaves_result_grace() {
        let accepted = r#"{"url":"http://127.0.0.1:1234/","port":1234,"isRemote":false}"#;
        assert_eq!(
            ready_url(accepted).as_deref(),
            Some("http://127.0.0.1:1234/")
        );
        for url in [
            "https://127.0.0.1:1234/",
            "http://localhost:1234/extra",
            "http://localhost:1234@outside.example",
            "http://localhost:5678",
        ] {
            assert!(ready_url(&accepted.replace("http://127.0.0.1:1234/", url)).is_none());
        }
        assert!(ready_url(&accepted.replace("false", "true")).is_none());
        let mut review = test_review("exec /bin/sleep 30", "body");
        let now = review.started;
        assert!(matches!(review.poll(now, false).unwrap(), Event::Waiting));
        assert!(review.poll(now + START_TIMEOUT, false).is_err());
        fs::write(review.directory.path().join("ready.json"), accepted).unwrap();
        assert!(matches!(review.poll(now, false).unwrap(), Event::Ready(_)));
        review.target = Some(browser::annotation_target(
            "a",
            ready_url(accepted).unwrap(),
        ));
        assert!(matches!(review.poll(now, true).unwrap(), Event::Waiting));
        assert!(matches!(
            review.poll(now + WINDOW_CLOSE_GRACE, true).unwrap(),
            Event::Finished(None)
        ));
    }

    #[test]
    fn switched_cards_keep_separate_targets_and_only_owner_draft_is_appended() {
        let mut ui = Runtime::new(two_cards(), crate::ui::view, (1080., 760.), Env::default());
        ui.frame(0.);
        assert!(
            ui.elements()
                .iter()
                .any(|e| { e.path.contains("keyboard-legend") && e.text.as_deref() == Some("a") })
        );
        let mut target_a = None;
        ui.update(|s, tx| {
            target_a = Some(install_review(s, tx, CARD_A, 3210));
            entry(s, CARD_A).text = edit("existing A");
            s.selected = Some(CARD_B.into());
            select(s);
            install_review(s, tx, CARD_B, 3211);
            entry(s, CARD_B).text = edit("existing B");
        });
        ui.frame(0.);
        assert_eq!(ui.presented_focus_key(), Some(browser::SURFACE_KEY));
        ui.update(|s, tx| {
            // A real engine close on the background A tab must leave B mounted.
            browser::fixture_engine_close(s, target_a.as_ref().unwrap());
            finish(s, CARD_A, Ok(Some("feedback A".into())), tx);
        });
        ui.frame(0.);
        assert_eq!(ui.presented_focus_key(), Some(browser::SURFACE_KEY));
        assert!(ui.find("sidekick-browser-body").is_some());
        assert_eq!(
            entry(&mut ui.state, CARD_A).text.text,
            "existing A\n\nfeedback A"
        );
        assert_eq!(entry(&mut ui.state, CARD_B).text.text, "existing B");
        ui.update(|s, tx| finish(s, CARD_B, Ok(Some("feedback B".into())), tx));
        ui.frame(0.);
        assert_eq!(
            ui.presented_focus_key(),
            Some(format!("reply-{CARD_B}").as_str())
        );
        assert!(ui.find("sidekick-browser-body").is_none());
        assert_eq!(
            entry(&mut ui.state, CARD_B).text.text,
            "existing B\n\nfeedback B"
        );
        assert!(ui.state.cards.pending.is_empty());
    }

    #[test]
    fn active_checklist_supports_annotation_without_attachment_controls() {
        let mut state = State::default();
        crate::ui::fixture_checklist(&mut state);
        let id = state.selected.clone().unwrap();
        let mut ui = Runtime::new(state, crate::ui::view, (1080., 760.), Env::default());
        ui.frame(0.);
        let [x, y, w, h] = ui.presented("card-annotate").unwrap().0;
        assert!(ui.find("card-attach-images").is_none());
        assert!(key_hints(&ui.state).iter().any(|(key, _)| *key == "a"));
        ui.pointer_down(x + w / 2., y + h / 2.);
        ui.pointer_up(x + w / 2., y + h / 2.);
        ui.frame(0.);
        assert!(entry(&mut ui.state, &id).status.contains("Preview only"));
    }

    #[test]
    fn dismissed_review_cannot_append_late_and_empty_results_do_not_edit() {
        let mut s = two_cards();
        let mut tx = Tx::default();
        for remote_result in [
            r#"{"decision":"dismissed","feedback":"ignore"}"#,
            r#"{"decision":"annotated","feedback":" \n  "}"#,
        ] {
            assert_eq!(result(remote_result).unwrap(), None);
            install_review(&mut s, &mut tx, CARD_A, 3210);
            let root = entry(&mut s, CARD_A)
                .annotation
                .as_ref()
                .unwrap()
                .directory
                .path()
                .to_owned();
            entry(&mut s, CARD_A).text = edit("keep this");
            cancel(&mut s, CARD_A, &mut tx);
            finish(&mut s, CARD_A, Ok(Some("late feedback".into())), &mut tx);
            assert!(!root.exists());
            let e = entry(&mut s, CARD_A);
            assert_eq!(e.text.text, "keep this");
            assert_eq!(e.generation, 0);
        }
    }
}
