use super::*;

// Explicit screenshot scenes only. The Finder launch never seeds the queue.
pub(super) fn fixture_time() -> DateTime<Local> {
    chrono::Utc
        .with_ymd_and_hms(2026, 1, 15, 20, 0, 0)
        .unwrap()
        .with_timezone(&Local)
}

pub(crate) fn begin_fixture(s: &mut State) {
    s.demo = true;
    // Scripted snapshots have no OS window to deliver focus events.
    if rune::is_headless() {
        s.window_visible = true;
        s.window_focused = true;
    }
    s.scene_now = Some(fixture_time());
}

pub fn fixture(s: &mut State) {
    begin_fixture(s);
    s.receipts_known = true;
    s.loaded = true;
    let now = s.now();
    s.synced = Some(now);
    let rows = [
        (
            "release",
            "blocking",
            "Which build should go to staging?",
            "Release checks",
            "Staging rollout",
            "example-host",
            8,
        ),
        (
            "verify",
            "async",
            "Verify the inbox on both machines",
            "Unstuck",
            "Native client",
            "local",
            21,
        ),
        (
            "search",
            "async",
            "Keep the new search ranking?",
            "Search quality",
            "Ranking experiment",
            "example-host",
            43,
        ),
        (
            "review",
            "ack",
            "Review the updated shortcut labels",
            "Unstuck",
            "Keyboard review",
            "local",
            70,
        ),
        (
            "docs",
            "info",
            "The setup guide is ready",
            "Developer tools",
            "Documentation update",
            "local",
            118,
        ),
        (
            "sync",
            "info",
            "Both project catalogs are in sync",
            "Agent Home",
            "Server sync",
            "example-host",
            165,
        ),
    ];
    let now = now.timestamp_millis();
    s.rows = rows.iter().map(|(id,priority,body,project,session,source,minutes)| {
        let host_id = if *source == "local" { "local".into() } else { format!("ssh:{source}") };
        let session_id = json!([host_id, "session", format!("session-{id}")]).to_string();
        json!({"id":id,"messageID":id,"source":"message","threadID":format!("thread-{id}"),"sessionID":session_id,
        "revision":1,"title":format!("[{source}] {session}"),"body":body,"priority":priority,"projects":[{"name":project,"path":match *project {
            "Release checks" => "projects/release-demo", "Unstuck" => "projects/native-demo",
            "Search quality" => "projects/search", "Developer tools" => "projects/docs", _ => "projects/agent-home"
        }}],
        "disposition":"open","createdAt":now-minutes*60000})
    }).collect();
    s.rows[0]["card"] = json!({"kind":"decision","brief":"Build 184 passed the migration and smoke tests. Build 183 is still available if you want to keep staging on the previous release.",
        "recommendation":"Use build 184. It includes the fix for duplicate notifications.",
        "choices":[{"label":"Deploy build 184","consequence":"Run the new build on staging."},{"label":"Keep build 183","consequence":"Leave the current release in place."}]});
    s.rows[1]["card"] = json!({"kind":"checklist","brief":"Check the installed inbox on both Macs before the rollout.",
       "steps":[{"id":"local","label":"Open the local inbox"},{"id":"remote","label":"Check a request from the remote host"},{"id":"restore","label":"Restore a snoozed message"}]});
    s.rows[3]["card"] = json!({"kind":"review","brief":"Check the archive and snooze labels before publishing.","url":"https://example.org/review"});
    s.select("release".into());
    s.read.insert(("docs".into(), 1));
}

pub fn fixture_sidekick(s: &mut State, scene: &str) {
    use crate::{sidekick_browser as browser, sidekick_terminal as terminal};
    use browser_pane::{EngineStatus, Failure, Fault};

    fixture(s);
    let mut tx = rune::Tx::default();
    let installing = EngineStatus::Downloading {
        downloaded_bytes: 56_000_000,
        total_bytes: Some(133_000_000),
    };
    match scene {
        "terminal-wide"
        | "terminal-rail"
        | "other-session-empty"
        | "expanded"
        | "terminal-dark-in-light"
        | "terminal-light-in-dark" => {
            s.select("verify".into());
            match scene {
                "terminal-dark-in-light" => terminal::fixture_start(s, true),
                "terminal-light-in-dark" => terminal::fixture_start(s, false),
                _ => {}
            }
            assert!(sidekick::open(s, &mut tx));
            match scene {
                // Use opposite sides of the fold threshold at both review widths.
                "terminal-wide" | "terminal-dark-in-light" | "terminal-light-in-dark" => {
                    sidekick::resize(s, 1080., Some(330.), &mut tx)
                }
                "terminal-rail" => sidekick::resize(s, 1440., Some(730.), &mut tx),
                "other-session-empty" => {
                    s.select("docs".into());
                    sidekick::reconcile(s, &mut tx);
                    rune::scene_focus("row-docs", true);
                    return;
                }
                "expanded" => sidekick::expand(s, &mut tx),
                _ => unreachable!(),
            }
            rune::scene_focus(terminal::SCREEN_KEY, true);
        }
        "browser" | "engine-installing" | "engine-failed" => {
            let status = match scene {
                "engine-installing" => installing,
                "engine-failed" => EngineStatus::Failed(Failure {
                    fault: Fault::Interrupted {
                        have: 56_000_000,
                        total: 133_000_000,
                    },
                    retry_at: None,
                }),
                _ => EngineStatus::Ready,
            };
            browser::fixture_status(s, status);
            s.select("review".into());
            assert!(sidekick::open(s, &mut tx));
            rune::scene_focus(browser::SURFACE_KEY, true);
        }
        _ => unreachable!(),
    }
}

pub fn fixture_projects_sidekick(s: &mut State) {
    begin_fixture(s);
    let reviewer = json!(["local", "session", "ses_Reviewer"]).to_string();
    projects::fixture_sidekick_sessions(s, &reviewer);
    let mut tx = rune::Tx::default();
    sidekick::reconcile(s, &mut tx);
    assert!(sidekick::open(s, &mut tx));
    rune::scene_focus(crate::sidekick_terminal::SCREEN_KEY, true);
}

/// Two session captures beside the ordinary "docs" FYI: an ask the idle
/// handoff published for the session, and a captured result update.
pub fn fixture_capture(s: &mut State) {
    fixture(s);
    let now = s.now().timestamp_millis();
    let capture = |id: &str, priority: &str, body: &str, kind: &str, brief: &str, minutes: i64| {
        json!({"id":id,"messageID":id,"source":"message","threadID":format!("thread-{id}"),
            "sessionID":json!(["local","session",format!("session-{id}")]).to_string(),"revision":1,
            "title":"[local] Idle handoff","body":body,"priority":priority,
            "projects":[{"name":"Developer tools","path":"projects/docs"}],"disposition":"open",
            "createdAt":now-minutes*60000,"card":{"kind":kind,"brief":brief,"origin":"capture"}})
    };
    s.rows.push(capture("captured-ask", "async", "Should I publish the setup guide now or wait for review?", "question",
        "## Setup guide

Should I publish the setup guide now or wait for review? The draft passed the link check; two screenshots are still from the old theme.", 12));
    s.rows.push(capture("captured-result", "info", "The setup guide passed the link check.", "fyi",
        "The setup guide passed the link check. All 42 links resolve; screenshots still use the old theme.", 95));
    s.select("captured-ask".into());
}
pub fn fixture_offline(s: &mut State) {
    fixture(s);
    s.stale = "example-host offline. Showing local messages.".into();
    s.rows.retain(|v| title_parts(v).0 == "local");
    s.select("verify".into());
}
pub fn fixture_hidden(s: &mut State) {
    fixture(s);
    s.open_snooze(false);
    s.confirm_snooze(1);
    s.hidden_view();
    s.select("release".into());
}
pub fn fixture_sessions(s: &mut State) {
    fixture_projects(s);
    projects::fixture_sessions(s);
}
pub fn fixture_timeline(s: &mut State) {
    fixture(s);
    s.select("docs".into());
    let update = s.rows.iter_mut().find(|row| row["id"] == "docs").unwrap();
    update["body"] = json!("The setup guide is ready. Read the [Graphite style guide](https://example.org/graphite) for the layouts and keyboard shortcuts.");
    let now = update["createdAt"].as_i64().unwrap();
    let mut previous = update.clone();
    previous["messageID"] = json!("draft");
    previous["createdAt"] = json!(now - 3_600_000);
    previous["body"] = json!("I drafted the setup guide. The [first draft](https://example.org/draft) is ready for review.");
    let mut reply = previous.clone();
    reply["createdAt"] = json!(now - 2_400_000);
    reply["activity"] = json!({"type":"reply","reply":{"id":"fixture-reply","kind":"answer","text":"Please include the keyboard shortcuts.","status":"admitted","at":now-2_400_000}});
    let mut receipt = previous.clone();
    receipt["createdAt"] = json!(now - 1_800_000);
    receipt["activity"] = json!({"type":"receipt","receipt":{"at":now-1_800_000}});
    s.history = vec![previous, reply, receipt, update.clone()];
}
pub fn fixture_archive_scope(s: &mut State) {
    fixture(s);
    let current = s
        .rows
        .iter()
        .find(|row| row["id"] == "docs")
        .cloned()
        .unwrap();
    let now = current["createdAt"].as_i64().unwrap();
    let mut archived = current.clone();
    archived["id"] = json!("draft");
    archived["messageID"] = json!("draft");
    archived["createdAt"] = json!(now - 3_600_000);
    archived["body"] = json!("I drafted the setup guide. The first draft is ready for review.");
    let mut inbox = current.clone();
    inbox["id"] = json!("notes");
    inbox["messageID"] = json!("notes");
    inbox["createdAt"] = json!(now - 1_800_000);
    inbox["body"] = json!("Added the missing keyboard shortcut notes.");
    s.rows.push(archived);
    s.rows.push(inbox);
    s.triage.insert(
        "draft".into(),
        json!({"id":"draft","source":"message","revision":1,"until":null}),
    );
    s.select("docs".into());
}
pub fn fixture_reply_not_delivered(s: &mut State) {
    fixture(s);
    cards::fixture_variant(s, "reply-not-delivered");
}
pub fn fixture_selected(s: &mut State) {
    fixture(s);
    cards::fixture_variant(s, "decision-selected");
}
pub fn fixture_composer_tokens(s: &mut State) {
    fixture(s);
    cards::fixture_variant(s, "composer-tokens");
}
pub fn fixture_sending(s: &mut State) {
    fixture(s);
    cards::fixture_variant(s, "sending");
}
pub fn fixture_sent(s: &mut State) {
    fixture(s);
    cards::fixture_variant(s, "sent");
}
pub fn fixture_send_failed(s: &mut State) {
    fixture(s);
    cards::fixture_variant(s, "send-failed");
}
pub fn fixture_failed(s: &mut State) {
    fixture_checklist(s);
    cards::fixture_variant(s, "failed");
}
pub fn fixture_snooze(s: &mut State) {
    fixture(s);
    s.open_snooze(false);
}
pub fn fixture_unselected(s: &mut State) {
    fixture(s);
    s.reset_selection();
}

pub fn fixture_empty(s: &mut State) {
    begin_fixture(s);
    s.loaded = true;
}
pub fn fixture_checklist(s: &mut State) {
    fixture(s);
    s.select("verify".into());
}
pub fn fixture_checklist_note(s: &mut State) {
    fixture_checklist(s);
    cards::fixture_variant(s, "checklist-note");
}
pub fn fixture_checklist_progress(s: &mut State) {
    fixture_checklist(s);
    cards::fixture_variant(s, "checklist-progress");
}
pub fn fixture_checklist_ready(s: &mut State) {
    fixture_checklist(s);
    cards::fixture_variant(s, "checklist-ready");
}
pub(super) const TRAY_EDIT: &str = r#"["local","native","permission:per_edit"]"#;
pub(super) const TRAY_SHELL: &str = r#"["ssh:example-host","native","permission:per_shell"]"#;
pub(super) const TRAY_FETCH: &str = r#"["local","native","permission:per_fetch"]"#;

pub fn fixture_tray(s: &mut State) {
    fixture(s);
    s.rows
        .retain(|row| matches!(field(row, "id"), "release" | "verify" | "docs"));
    let now = s.now().timestamp_millis();
    let rows = [
        (
            TRAY_EDIT,
            "edit",
            "edit",
            "local",
            "Example approval for a workspace edit",
            "~/projects/async-inbox",
            1,
            "verify",
            &["src/permissions/native.ts"][..],
            &["*"][..],
        ),
        (
            TRAY_SHELL,
            "shell",
            "$",
            "example-host",
            "Release worktree",
            "~/worktrees/release-184",
            2,
            "release",
            &[
                "git fetch -q origin",
                "git push --force-with-lease origin release/184",
            ][..],
            &["git fetch *", "git push *"][..],
        ),
        (
            TRAY_FETCH,
            "webfetch",
            "fetch",
            "local",
            "Setup guide",
            "~/projects/dev-docs",
            4,
            "docs",
            &["https://docs.example.org/guide/permissions"][..],
            &["https://docs.example.org", "https://docs.example.org/*"][..],
        ),
    ];
    for (id, action, verb, host, session, directory, minutes, owner, resources, save) in rows {
        let projects = &s.rows.iter().find(|row| row["id"] == owner).unwrap()["projects"];
        let source = if host == "local" {
            host.to_owned()
        } else {
            format!("ssh:{host}")
        };
        let title = format!("[{host}] {session}");
        let at = now - minutes * 60_000;
        s.rows.push(json!({
            "id":id, "source":"native", "priority":"blocking", "revision":1, "sourceID":source,
            "sessionID":json!([source,"session",format!("ses_fixture_{action}")]).to_string(),
            "title":title, "sessionTitle":title, "directory":directory, "createdAt":at,
            "projects":projects, "body":format!("{verb} {}", resources[0]), "metadata":{"kind":"permission"},
            "permission":{"action":action,"verb":verb,"resources":resources,"save":save,
                "hostLabel":host,"sessionName":session,"directory":directory,"firstSeen":at,
                "metadata": if action == "webfetch" { json!({"format":"markdown"}) } else { json!({}) }},
        }));
    }
    s.select(TRAY_SHELL.into());
    s.session_status = "waiting".into();
}

pub fn fixture_tray_always(s: &mut State) {
    fixture_tray(s);
    s.select(TRAY_EDIT.into());
    s.session_status = "waiting".into();
    s.approvals.arm(TRAY_EDIT, approvals::Mode::Always);
}

pub fn fixture_tray_reject(s: &mut State) {
    fixture_tray(s);
    s.select(TRAY_FETCH.into());
    s.session_status = "waiting".into();
    s.approvals.arm(TRAY_FETCH, approvals::Mode::Reject);
    s.approvals.note = rune::TextEdit::new("Use the local copy in docs/permissions.md instead.");
    s.editing = true;
}

pub fn fixture_tray_settled(s: &mut State) {
    fixture_tray(s);
    s.session_status = "working".into();
    let time = Local::now().date_naive().and_hms_opt(10, 44, 0).unwrap();
    approvals::fixture_receipt(s, TRAY_SHELL, Local.from_local_datetime(&time).unwrap());
}
pub fn fixture_checklist_send(s: &mut State, scene: &str) {
    use chrono::Timelike;
    fixture(s);
    s.rows
        .retain(|row| matches!(field(row, "id"), "verify" | "docs"));
    s.rows[0]["card"]["steps"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"archive","label":"Archive a read update"}));
    s.rows[0]["title"] = json!("[local] Native client rollout");
    let several = matches!(scene, "step-edit-several" | "step-edit-several-folded");
    let step_edit = several || matches!(scene, "steps-updated" | "step-edit-one");
    let mut expanded = None;
    if step_edit {
        let at = s
            .now()
            .with_hour(12)
            .unwrap()
            .with_minute(14)
            .unwrap()
            .timestamp_millis();
        let row = &mut s.rows[0];
        row["revision"] = json!(3);
        let mut edit = json!({
            "messageID": row["messageID"], "threadID": row["threadID"], "createdAt": at, "revision": 2,
            "activity": {"type": "checklist_steps_updated", "at": at, "revision": 2},
        });
        if scene == "steps-updated" {
            row["card"]["steps"][3]["label"] = json!("Archive a read update, then restore it");
        } else {
            let label = "Second smoke step — updated by agent";
            row["card"]["steps"][1]["label"] = json!(label);
            let mut changes = vec![json!({
                "kind": "renamed", "index": 2, "from": "Second smoke step", "to": label,
            })];
            if several {
                let added = "Check Send in both themes";
                changes.push(json!({
                    "kind": "removed", "index": 3, "label": row["card"]["steps"][2]["label"],
                }));
                changes.push(json!({"kind": "added", "index": 3, "label": added}));
                row["card"]["steps"][2] = json!({"id": "themes", "label": added});
                if scene == "step-edit-several" {
                    expanded = Some(reader::event_key(&edit));
                }
            }
            edit["activity"]["changes"] = json!(changes);
        }
        s.history_cache
            .insert(field(row, "threadID").to_owned(), vec![edit]);
    }
    s.select("verify".into());
    if let Some(key) = expanded {
        reader::toggle(s, &key);
    }
    cards::fixture_checklist_send(s, if step_edit { "progress-before" } else { scene });
}
pub fn fixture_projects(s: &mut State) {
    begin_fixture(s);
    s.show_projects = true;
    projects::fixture(s);
}

pub fn fixture_projects_empty_tasks(s: &mut State) {
    begin_fixture(s);
    s.show_projects = true;
    projects::fixture_empty_tasks(s);
}

fn goal_fixture(s: &mut State, id: &str, priority: &str, body: &str, card: Value) {
    fixture(s);
    let created = s.now().timestamp_millis() - 8 * 60_000;
    s.rows = vec![json!({
        "id":id,"messageID":id,"source":"message","threadID":format!("thread-{id}"),
        "sessionID":format!("ses_disposable_{id}"),"revision":1,
        "title":"[local] Root: disposable native goal","body":body,"priority":priority,
        "projects":[{"name":"Unstuck","path":"projects/native-demo"}],
        "disposition":"open","createdAt":created,"card":card,
    })];
    s.select(id.into());
}

pub fn fixture_goal_pause(s: &mut State) {
    goal_fixture(
        s,
        "goal-pause",
        "blocking",
        "Choose what happens before PR 17814656 is merged.",
        json!({
            "kind":"goal","status":"paused","goalID":"goal-root-pause-b689",
            "objective":"Publish PR 17814656 only after the disposable Java server check has a recorded result.",
            "reason":"Paused by a disposable reviewer fixture; no real goal was changed.",
            "outcome":{
                "headline":"Choose what happens before PR 17814656 is merged.",
                "verified":[
                    "PR 17814656 is published; auto-merge is disabled.",
                    "17/17 MCP tests passed in the disposable fixture."
                ],
                "unconfirmed":["Separate Java server run has no recorded result."],
                "blocking":{
                    "criterion":"A Java server result is required before merge.",
                    "needed":"Run the Java server checks or explicitly accept merging without them.",
                    "from":"Root session operator"
                }
            }
        }),
    );
}

pub fn fixture_goal_complete(s: &mut State) {
    goal_fixture(
        s,
        "goal-complete",
        "info",
        "PR 17814656 is published.",
        json!({
            "kind":"goal","status":"complete","goalID":"goal-root-complete-b689",
            "objective":"Publish the disposable PR and report verification without merging it.",
            "reason":"Completed by a disposable reviewer fixture; merge state was not inferred.",
            "outcome":{
                "headline":"PR 17814656 is published.",
                "verified":[
                    "17/17 MCP tests passed on the published revision.",
                    "Local run: 3837 passed, 17 skipped, 0 failed.",
                    "CIRP 67400000051966: COMPLETED_SUCCESS (9/9).",
                    "Commit 720f555f was confirmed in upstream."
                ],
                "unconfirmed":["Separate Java server run has no recorded result."]
            }
        }),
    );
}

pub fn fixture_goal_legacy(s: &mut State) {
    goal_fixture(
        s,
        "goal-legacy",
        "info",
        "Native goal complete",
        json!({
            "kind":"goal","status":"complete","goalID":"goal-legacy-uuid",
            "objective":"LEGACY_OBJECTIVE: report the disposable publication result to the root session.",
            "reason":"LEGACY_RAW_REASON: Arcanum confirmed PR 17814656; raw message ID msg_disposable_legacy remains folded."
        }),
    );
}

/// Render an exact exported service Row through the same snapshot adapter as
/// the live bridge. Only that adapter adds the native `id` and `source` fields.
/// The fixture remains headless: no bridge, service discovery or config reads.
pub fn fixture_goal_service_rows(s: &mut State) {
    let path = std::env::var("ASYNC_INBOX_GOAL_ROWS")
        .expect("ASYNC_INBOX_GOAL_ROWS must name the safe service-row JSON export");
    let selected = std::env::var("ASYNC_INBOX_GOAL_ROW")
        .expect("ASYNC_INBOX_GOAL_ROW must name the exported b/c/d scenario");
    let input = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read service rows {path}: {error}"));
    let document: Value = serde_json::from_str(&input)
        .unwrap_or_else(|error| panic!("parse service rows {path}: {error}"));
    assert_eq!(document["schemaVersion"], json!(1));
    let row = array(&document["rows"])
        .into_iter()
        .find(|entry| field(entry, "name") == selected)
        .map(|entry| entry["row"].clone())
        .unwrap_or_else(|| panic!("missing service row {selected}"));
    assert_eq!(row["card"]["kind"], json!("goal"));
    fixture(s);
    s.snapshot(json!({"messages":[row],"triage":[],"read":[]}));
    let id = s.rows[0]["id"].as_str().unwrap().to_owned();
    s.select(id);
}
