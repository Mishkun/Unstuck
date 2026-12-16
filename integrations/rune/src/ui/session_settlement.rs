use super::{HashMap, HashSet, State, Value, cache::PrivateCache, field};

type Publications = HashMap<String, HashSet<String>>;

#[derive(Default)]
pub(super) struct Settlements {
    store: Option<PrivateCache>,
    settled: Publications,
    observed: Publications,
    ready: HashSet<String>,
}

impl Settlements {
    pub(super) fn load(store: Option<PrivateCache>) -> Self {
        Self {
            settled: store
                .as_ref()
                .and_then(|store| store.load())
                .unwrap_or_default(),
            store,
            ..Self::default()
        }
    }

    fn save(&self) -> bool {
        self.store
            .as_ref()
            .is_some_and(|store| store.save(&self.settled).is_ok())
    }
}

fn host(id: &str, expected: &str) -> Option<String> {
    let [source, kind, raw] = serde_json::from_str::<[String; 3]>(id).ok()?;
    (kind == expected && !matches!(source.as_str(), "" | "unknown") && !raw.is_empty())
        .then_some(source)
}

impl State {
    pub(crate) fn session_settled(&self, id: &str) -> bool {
        self.settlements.settled.contains_key(id)
    }

    pub(crate) fn session_action(&self, id: &str) -> Option<&'static str> {
        host(id, "session")?;
        Some(if self.session_settled(id) {
            "Restore"
        } else {
            "Settle"
        })
    }

    pub(crate) fn toggle_session_settled(&mut self, id: &str) {
        let Some(source) = host(id, "session") else {
            return;
        };
        let state = &mut self.settlements;
        if !state.settled.contains_key(id) && !state.ready.contains(&source) {
            self.notice = "Refresh Inbox to load this host’s messages, questions and approvals before settling.".into();
            return;
        }
        let previous = state.settled.remove(id);
        if previous.is_none() {
            state.settled.insert(
                id.into(),
                state.observed.get(id).cloned().unwrap_or_default(),
            );
        }
        if !state.save() {
            state.settled.remove(id);
            if let Some(baseline) = previous {
                state.settled.insert(id.into(), baseline);
            }
            self.notice = "Could not save session preference.".into();
        }
    }

    // A native first-seen timestamp changes on bridge restart. Publication IDs
    // survive restarts, revisions, read receipts, triage and attribution changes.
    pub(super) fn observe_publications(&mut self, data: &Value, partial: bool) {
        let state = &mut self.settlements;
        if !partial {
            state.ready.clear();
            for source in data["completeMessageSources"]
                .as_array()
                .into_iter()
                .flatten()
            {
                if let Some(name) = source.as_str()
                    && ["completeFormSources", "completePermissionSources"]
                        .iter()
                        .all(|key| {
                            data[*key]
                                .as_array()
                                .is_some_and(|sources| sources.contains(source))
                        })
                {
                    state.ready.insert(name.into());
                }
            }
        }
        let mut changed = false;
        for (rows, key, kind) in [
            ("messages", "messageID", "message"),
            ("forms", "id", "native"),
        ] {
            for row in data[rows].as_array().into_iter().flatten() {
                let session = field(row, "sessionID");
                let publication = field(row, key);
                let Some(source) = host(publication, kind) else {
                    continue;
                };
                if host(session, "session").as_ref() != Some(&source)
                    || [row, data].iter().any(|v| {
                        v.get("sourceID")
                            .is_some_and(|id| id.as_str() != Some(source.as_str()))
                    })
                {
                    continue;
                }
                state
                    .observed
                    .entry(session.into())
                    .or_default()
                    .insert(publication.into());
                if state
                    .settled
                    .get(session)
                    .is_some_and(|baseline| !baseline.contains(publication))
                {
                    state.settled.remove(session);
                    changed = true;
                }
            }
        }
        if changed && !state.save() {
            self.notice = "Session restored, but the preference could not be saved.".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const LOCAL: &str = r#"["local","session","ses_A"]"#;
    const HOME: &str = r#"["ssh:home","session","ses_A"]"#;

    fn start(dir: &tempfile::TempDir) -> State {
        let mut s = State::default();
        s.settlements =
            Settlements::load(Some(PrivateCache::at(dir.path().join("prefs/state.json"))));
        s
    }

    fn snapshot() -> Value {
        let sources = ["local", "ssh:home"];
        json!({
            "messages":[{"sessionID": LOCAL, "messageID": r#"["local","message","old"]"#, "revision":1}],
            "forms":[{"sessionID": LOCAL, "id": r#"["local","native","q"]"#, "createdAt":1}],
            "completeMessageSources":sources, "completeFormSources":sources,
            "completePermissionSources":sources, "sourceIDs":sources
        })
    }

    #[test]
    fn session_settlement_persists_until_a_new_publication_on_the_right_host() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = start(&dir);
        s.apply_live(snapshot(), false);
        s.toggle_session_settled(LOCAL);
        s.toggle_session_settled(HOME);
        let mut s = start(&dir);
        let mut reload = snapshot();
        reload["messages"][0]["revision"] = json!(2);
        reload["forms"][0]["createdAt"] = json!(9999);
        s.apply_live(reload, false);
        assert!(s.session_settled(LOCAL) && s.session_settled(HOME));

        let id = r#"["local","message","new"]"#;
        s.apply_live(
            json!({
                "sourceID":"local",
                "messages":[{"sessionID":LOCAL,"messageID":id,"priority":"info",
                    "card":{"kind":"fyi"},"revision":1,"createdAt":1}],
                "read":[{"id":id,"revision":1}],
                "triage":[{"id":id,"revision":1,"until":null}]
            }),
            true,
        );
        let mut s = start(&dir);
        assert!(!s.session_settled(LOCAL) && s.session_settled(HOME));
        s.toggle_session_settled(HOME);
        assert!(!start(&dir).session_settled(HOME));
    }

    #[test]
    fn session_settlement_ignores_unverified_sources_and_wakes_on_native_requests() {
        for raw in ["q2", "permission:per_1"] {
            let dir = tempfile::tempdir().unwrap();
            let mut s = start(&dir);
            s.toggle_session_settled(LOCAL);
            assert!(!s.session_settled(LOCAL));
            s.apply_live(snapshot(), false);
            s.toggle_session_settled(LOCAL);
            let mut update = json!({"sourceID":"local", "forms":[{
                "id":json!(["local","native",raw]).to_string(), "sourceID":"ssh:home",
                "sessionID":LOCAL
            }]});
            if raw.starts_with("permission:") {
                update["forms"][0]["permission"] = json!({"action":"read"});
            }
            s.apply_live(update.clone(), true);
            assert!(s.session_settled(LOCAL));
            update["forms"][0]["sourceID"] = json!("local");
            s.apply_live(update, true);
            assert!(!start(&dir).session_settled(LOCAL));
        }
    }

    #[test]
    fn bitcount_sections_align_settled_sessions_with_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = start(&dir);
        crate::projects::fixture_sidekick_sessions(&mut s, LOCAL);
        s.apply_live(snapshot(), false);
        s.toggle_session_settled(LOCAL);
        s.sidebar_width = Some(267.);
        let mut rt = rune::Runtime::new(s, crate::ui::view, (1080., 860.), Default::default());
        rt.add_font(&include_bytes!("../../assets/BitcountGridSingle.ttf")[..]);
        rt.frame(0.);
        let elements = rt.elements();
        let label = elements
            .iter()
            .find(|e| e.text.as_deref() == Some("SETTLED"))
            .unwrap();
        let count = elements
            .iter()
            .find(|e| e.text.as_deref() == Some("01") && e.rect[1] == label.rect[1])
            .unwrap();
        assert_eq!(count.rect[0] + count.rect[2], 1080. - 16.);
        for item in [label, count] {
            assert_eq!(item.text_style.as_ref().unwrap().size, 15.);
        }
    }

    #[test]
    fn session_settlement_chord_preserves_recipient_and_reverses() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = start(&dir);
        crate::projects::fixture_sidekick_sessions(&mut s, LOCAL);
        s.apply_live(snapshot(), false);
        let mut rt = rune::Runtime::new(s, crate::ui::view, (1080., 860.), Default::default());
        rt.frame(0.);
        let control = format!("session-settlement-{LOCAL}");
        let (x, y) = rt.find(&control).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.);
        assert!(rt.state.session_settled(LOCAL));
        for settled in [false, true] {
            rt.key(rune::KeyEvent {
                key: rune::Key::Text("S".into()),
                mods: rune::Mods {
                    cmd: true,
                    shift: true,
                    ..Default::default()
                },
            });
            rt.frame(0.);
            assert_eq!(rt.state.session_settled(LOCAL), settled);
            assert_eq!(
                crate::projects::sidekick_session(&rt.state).unwrap().0,
                LOCAL
            );
            assert!(rt.find(&format!("session-settlement-{LOCAL}")).is_some());
        }
    }
}
