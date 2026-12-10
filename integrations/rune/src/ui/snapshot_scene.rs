use super::*;
use std::{env, io, path::Path};

const SNAPSHOT_FILE: &str = "ASYNC_INBOX_SCENE_SNAPSHOT";

fn load(s: &mut State, path: &Path) -> io::Result<()> {
    let saved = cache::SavedQueue::read(path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("cannot read queue snapshot {}: {error}", path.display()),
        )
    })?;
    s.demo = true;
    s.scene_now = Some(saved.at);
    s.restore_queue(saved);
    Ok(())
}

fn setup(s: &mut State) {
    let result = env::var_os(SNAPSHOT_FILE)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| format!("{SNAPSHOT_FILE} must point to a saved queue JSON file"))
        .and_then(|path| load(s, Path::new(&path)).map_err(|error| error.to_string()));
    if let Err(error) = result {
        eprintln!("Snapshot scene: {error}");
        std::process::exit(1);
    }
}

fn select_first(s: &mut State, preferred: impl Fn(&Value) -> bool) {
    let queue = s.queue();
    if let Some(row) = queue
        .iter()
        .copied()
        .find(|row| preferred(row))
        .or_else(|| queue.first().copied())
    {
        s.select(field(row, "id").into());
    }
}

pub fn snapshot_queue(s: &mut State) {
    setup(s);
    select_first(s, |_| true);
    s.compact_reader = false;
    if let Some(id) = &s.selected {
        rune::scene_focus(format!("row-{id}"), true);
    }
}

pub fn snapshot_reader(s: &mut State) {
    setup(s);
    select_first(s, |row| {
        field(row, "source") == "message" && !field(row, "threadID").is_empty()
    });
}

fn has_reply_editor(row: &Value) -> bool {
    // The active queue only shows open posts and native forms. Forms and
    // acknowledgment requests have their own controls in place of a reply.
    field(row, "source") == "message" && field(row, "priority") != "ack"
}

pub fn snapshot_composer(s: &mut State) {
    setup(s);
    select_first(s, has_reply_editor);
    if let Some(row) = s.selected_row().filter(|row| has_reply_editor(row)) {
        rune::scene_focus(format!("reply-{}", field(row, "id")), true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn loads_saved_rows_and_uses_snapshot_time_for_snoozes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let at = fixtures::fixture_time();
        let saved = cache::SavedQueue {
            at,
            snapshot: json!({
                "messages": [
                    {"messageID":"m", "threadID":"t", "revision":1, "disposition":"open"},
                    {"messageID":"hidden", "revision":1, "disposition":"open"}
                ],
                "forms": [{"id":"f", "sessionTitle":"A native form"}],
                "triage": [{"id":"hidden", "revision":1, "until":at.timestamp_millis()+60000}]
            }),
        };
        fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();

        let mut state = State::default();
        load(&mut state, &path).unwrap();
        assert!(state.demo && state.loaded && state.showing_saved);
        assert_eq!(state.now(), at);
        assert_eq!(state.synced, Some(at));
        assert_eq!(state.rows.len(), 3);
        assert_eq!(state.rows[0]["id"], "m");
        assert_eq!(state.rows[0]["source"], "message");
        assert_eq!(state.rows[2]["source"], "native");
        assert_eq!(state.queue().len(), 2);
    }

    #[test]
    fn missing_snapshot_reports_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.json");
        let error = load(&mut State::default(), &path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(error.to_string().contains("cannot read queue snapshot"));
        assert!(error.to_string().contains("missing.json"));
    }

    #[test]
    fn corrupt_snapshot_reports_invalid_data_without_loading_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("corrupt.json");
        let mut state = State::default();
        for (contents, expected) in [
            ("{", "EOF"),
            (
                r#"{"at":"2026-01-15T20:00:00Z","snapshot":{"messages":[42],"forms":[],"triage":[]}}"#,
                "snapshot.messages must be an array of objects",
            ),
        ] {
            fs::write(&path, contents).unwrap();
            let error = load(&mut state, &path).unwrap_err();
            assert!(error.to_string().contains("corrupt.json"));
            assert!(error.to_string().contains(expected));
            assert!(!state.demo && !state.loaded);
            assert!(state.rows.is_empty());
        }
    }
}
