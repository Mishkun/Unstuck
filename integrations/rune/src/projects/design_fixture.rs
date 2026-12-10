//! Synthetic Projects scenes for layout and interaction tests.
use super::*;
use chrono::Duration;

const PATH: &str = "projects/inbox-design";
const MAIN: &str = "demo:projects-main";
const CAPTAIN: &str = r#"["local","session","ses_Captain"]"#;
const WAITING: &str = "demo:projects-0101";

fn project(
    path: &str,
    name: &str,
    status: &str,
    counts: [u64; 3],
    live: [u64; 2],
    at: Option<DateTime<Local>>,
) -> Summary {
    let [active, open, closed] = counts;
    let [waiting, working] = live;
    Summary {
        path: path.into(),
        name: name.into(),
        status: status.into(),
        active,
        open,
        closed,
        activity_at: at.map(|at| at.timestamp_millis()),
        live: Some(Live { waiting, working }),
        work_state: None,
        parked_until: None,
    }
}

pub fn tasks(s: &mut State) {
    crate::ui::begin_fixture(s);
    let now = s.now();
    let mins = |minutes| Some(now - Duration::minutes(minutes));
    let yesterday = Some(now - Duration::days(1));
    s.show_projects = true;
    s.projects = Projects {
        loaded: true,
        reader: true,
        updated: Some(now),
        selected: Some(PATH.into()),
        cursor: Some(keyboard::task_key("tsk-0101")),
        list: vec![
            project(
                "projects/bughunt",
                "Issue triage for the desktop client",
                "in-progress",
                [1, 0, 12],
                [0, 1],
                mins(0),
            ),
            project(
                PATH,
                "Design an asynchronous inbox for OpenCode",
                "in-progress",
                [1, 5, 37],
                [1, 4],
                mins(0),
            ),
            project(
                "projects/hotel",
                "Calendar connector for the demo assistant",
                "in-progress",
                [1, 1, 11],
                [0, 1],
                mins(8),
            ),
            project(
                "projects/bootcamp",
                "Contributor workshop and example projects",
                "in-progress",
                [0, 4, 8],
                [0, 0],
                mins(8),
            ),
            project(
                "projects/loopback",
                "Local preview service",
                "in-progress",
                [0, 3, 12],
                [0, 0],
                mins(17),
            ),
            project(
                "projects/handoffs",
                "Review the release handoff checklist",
                "in-progress",
                [3, 3, 14],
                [0, 3],
                mins(35),
            ),
            project(
                "projects/team",
                "Assign owners for documentation tasks",
                "in-progress",
                [0, 3, 13],
                [0, 0],
                mins(60),
            ),
            project(
                "projects/food",
                "Archive the example templates",
                "done",
                [0, 0, 0],
                [0, 0],
                yesterday,
            ),
            project(
                "projects/timetable",
                "Transit sample API refresh",
                "in-progress",
                [10, 0, 1],
                [0, 0],
                yesterday,
            ),
            project(
                "projects/sandbox",
                "Sandbox inventory",
                "waiting",
                [0, 3, 5],
                [2, 0],
                None,
            ),
            project(
                "projects/start",
                "Start a new workspace",
                "backlog",
                [0, 1, 0],
                [0, 0],
                None,
            ),
        ],
        detail: Some(detail()),
        ..Default::default()
    };
}

fn detail() -> Detail {
    let mut tasks: Vec<Task> = serde_json::from_value(json!([
        {"id":"tsk-0101","title":"Remove wasted space in the Mac reader: merge empty top bar, tighten side padding, fix bottom gap and clipped row","status":"in_progress","deps":[],"owners":[WAITING]},
        {"id":"tsk-0102","title":"Support PDF attachments end to end on capable receivers","status":"open","deps":[],"owners":[]},
        {"id":"tsk-0103","title":"Review alternate layouts for the Projects tab","status":"open","deps":[],"owners":[]},
        {"id":"tsk-0104","title":"Show pending permission approvals in Inbox and answer them (Mac + Rex, both hosts)","status":"open","deps":[],"owners":[]},
        {"id":"tsk-0105","title":"Redesign checklist flow: one Send, progress vs final decided by state, no send-then-finish","status":"open","deps":[],"owners":["demo:projects-0105"]},
        {"id":"tsk-0106","title":"Idle handoff: auto-publish final message (first-sentence title, own icon) instead of prompting the agent","status":"open","deps":[],"owners":[]},
        {"id":"tsk-0107","title":"Implement an AppKit context menu for reader links","status":"closed","deps":["tsk-0108","tsk-0109"],"owners":[]},
        {"id":"tsk-0108","title":"Reuse reader spacing for all window sizes","status":"closed","deps":[],"owners":[]},
        {"id":"tsk-0109","title":"Review terminology for the Projects interface","status":"closed","deps":[],"owners":[]}
    ])).unwrap();
    tasks.extend((4..=37).map(|i| Task {
        id: format!("demo-closed-{i}"),
        title: format!("Verify fixture acceptance case {i}"),
        status: "closed".into(),
        deps: vec![],
        owners: vec![],
    }));
    let objective = "Verify keyboard navigation from the catalog to the session. Record which control has focus and capture both window sizes in light and dark themes.";
    let mut sessions: Vec<Session> = serde_json::from_value(json!([
        {"id":MAIN,"title":"Inbox interaction design","status":"idle"},
        {"id":"demo:projects-concepts","title":"Compare native Inbox layout proposals","status":"working"},
        {"id":"demo:projects-0103","title":"Layout review","status":"working","goal":{"status":"active","objective":objective}},
        {"id":WAITING,"title":"Reader spacing","status":"waiting","goal":{"status":"paused","objective":objective}},
        {"id":"demo:projects-0105","title":"Checklist flow","status":"working","goal":{"status":"paused","objective":objective}},
        {"id":"demo:projects-0104","title":"Approval controls","status":"working","goal":{"status":"paused","objective":objective}},
        {"id":"demo:projects-0110","title":"Project overview","status":"idle","goal":{"status":"paused","objective":objective}},
        {"id":"demo:projects-0111","title":"Theme contrast","status":"idle"},
        {"id":"demo:projects-0112","title":"Queue ordering","status":"idle","goal":{"status":"paused","objective":objective}},
        {"id":"demo:projects-0113","title":"Keyboard shortcuts","status":"idle"},
        {"id":"demo:projects-acceptance","title":"Exercise disposable acceptance scenarios","status":"idle"}
    ])).unwrap();
    sessions.extend((12..=20).map(|i| Session {
        id: format!("demo:projects-archived-{i}"),
        title: format!("Capture fixture scenario {i}"),
        status: "idle".into(),
        goal: None,
    }));
    Detail {
        tasks,
        sessions,
        main_session_id: Some(MAIN.into()),
        captain: Captain::None,
        ..Default::default()
    }
}

pub fn workplace(s: &mut State) {
    tasks(s);
    let detail = s.projects.detail.as_mut().unwrap();
    detail.sessions.push(Session {
        id: CAPTAIN.into(),
        title: "Captain: Async Inbox native release".into(),
        status: "idle".into(),
        goal: None,
    });
    detail.captain = Captain::Resolved {
        session_id: CAPTAIN.into(),
    };
    let now = s.now();
    s.projects.list[4].activity_at = Some((now - Duration::days(12)).timestamp_millis());
    s.projects.list[6].work_state = Some(work::WorkState::Parked);
    s.projects.list[8].work_state = Some(work::WorkState::Parked);
    s.projects.list[8].parked_until = Some((now + Duration::days(2)).timestamp_millis());
    s.projects.list[10].work_state = Some(work::WorkState::Dropped);
    s.rows = vec![
        json!({"id":"fixture-pending-review","title":"Review the workspace proposal","source":"message","priority":"async","disposition":"open","projects":[{"path":PATH}]}),
        json!({"id":"fixture-pending-choice","title":"Choose the first pilot","source":"message","priority":"async","disposition":"open","projects":[{"path":PATH}]}),
    ];
    s.projects.detail.as_mut().unwrap().work_context = Some(
        decode(json!({
            "goal":{"text":"Review project handoffs in a single workspace.","source":"project"},
            "fear":{"text":"Work stays spread over the terminal, browser and inbox.","source":"area · Plugins","reason":"Switching tools interrupts the review."},
            "doneWhen":"The reviewed memo explains the target architecture and the first step that proves value.",
            "goals":[{"text":"Review project handoffs in a single workspace.","source":"project"}],
            "fears":[
                {"text":"Work stays spread over the terminal, browser and inbox.","source":"area · Plugins","reason":"Switching tools interrupts the review."},
                {"text":"A plugin breaks unexpectedly after an update.","source":"area · Plugins"},
                {"text":"The memo stays unreviewed and nothing gets built.","source":"project"}
            ]
        })).unwrap(),
    );
}

pub fn sessions(s: &mut State) {
    tasks(s);
    keyboard::select_session(s, WAITING);
}

pub fn composer(s: &mut State) {
    sessions(s);
    session_actions::fixture_draft(s, "Your goal is paused but the task is still in progress. What is blocking you? Send the blocker to the captain and stop.");
}

pub fn narrow(s: &mut State) {
    tasks(s);
    keyboard::select_session(s, MAIN);
}

pub fn closed(s: &mut State) {
    tasks(s);
    s.projects.expanded_closed.insert(PATH.into());
}
