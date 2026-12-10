use super::*;
use serde_json::json;
use std::{
    env,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

fn until<T>(reason: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if let Some(result) = check() {
            return result;
        }
        assert!(Instant::now() < deadline, "{reason}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn open(s: &mut State, page: Page) -> (Target, u64) {
    let target = Target {
        owner: match &page {
            Page::Annotation(url) => BrowserOwner::Annotation(url.clone()),
            _ => BrowserOwner::Session(("local".into(), "profile-fixture".into())),
        },
        page,
    };
    let browser = &mut s.sidekick_browser;
    let page = browser.open(&target.page);
    let tab = page.tab.unwrap();
    assert!(browser
        .sessions
        .insert(target.owner.clone(), page)
        .is_none());
    browser.shown = Some(target.owner.clone());
    // Nothing creates a Rune window or focuses a native surface in this test.
    (target, tab)
}

fn wait_title(s: &mut State, tab: u64, prefix: &str) -> String {
    until("CEF did not load the expected fixture page", || {
        poll(s, true);
        assert!(
            !matches!(s.sidekick_browser.host.status(), EngineStatus::Failed(_)),
            "{:?}",
            s.sidekick_browser.host.status()
        );
        let page = s.sidekick_browser.host.tab(tab)?;
        page.title.starts_with(prefix).then(|| page.title.clone())
    })
}

fn evaluate(s: &mut State, tab: u64, expression: &str) -> Value {
    let request = s
        .sidekick_browser
        .host
        .send_cdp(
            tab,
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "returnByValue": true,
            }),
            None,
        )
        .unwrap();
    until("CEF did not return fixture DOM evidence", || {
        poll(s, true);
        let host = &mut s.sidekick_browser.host;
        host.clear_cdp_events();
        host.take_cdp_response(request).map(|result| {
            let result = result.unwrap();
            assert!(result["exceptionDetails"].is_null(), "{result}");
            result["result"]["value"].clone()
        })
    })
}

fn loopback_fixture(var: &str) -> String {
    let url = env::var(var).unwrap();
    let origin = policy::destination_origin(&url).unwrap();
    assert!(origin.starts_with("http://127.0.0.1:") || origin.starts_with("http://localhost:"));
    url
}

fn check_plan_look(s: &mut State, page: Page, name: &str, choose: bool) {
    let url = match &page {
        Page::Web(url) | Page::Annotation(url) => url.clone(),
        Page::LocalHtml(_) => unreachable!(),
    };
    let is_annotation = matches!(&page, Page::Annotation(_));
    let (target, tab) = open(s, page);
    if is_annotation {
        assert!(!can_open_external(s, &target));
    }
    until("local Plannotator page did not load", || {
        poll(s, true);
        let page = s.sidekick_browser.host.tab(tab)?;
        (!page.loading && page.title.contains("Plannotator")).then_some(())
    });
    let title = serde_json::to_string(&format!("Profile fixture {name}")).unwrap();
    until(
        "Plannotator did not render the private review document",
        || {
            let rendered = evaluate(
                s,
                tab,
                &format!("document.body.innerText.includes({title})"),
            );
            (rendered == Value::Bool(true)).then_some(())
        },
    );
    let look_dialog = "Array.from(document.querySelectorAll('[role=dialog]')).find(el => el.innerText.startsWith('Choose how plans look'))";
    if choose {
        for label in ["Clean", "Continue"] {
            let click = format!(
                "(() => {{ const dialog = {look_dialog}; const button = Array.from(dialog?.querySelectorAll('button') ?? []).find(el => el.innerText.trim().startsWith('{label}')); if (!button || button.disabled) return false; button.click(); return true; }})()"
            );
            until(
                "Plannotator did not show the expected onboarding choice",
                || (evaluate(s, tab, &click) == Value::Bool(true)).then_some(()),
            );
        }
    }
    let resolved = format!(
        "!({look_dialog}) && document.cookie.split('; ').includes('plannotator-plan-look-v2=resolved')"
    );
    until("Plannotator did not retain the chosen plan look", || {
        (evaluate(s, tab, &resolved) == Value::Bool(true)).then_some(())
    });
    let onboarding = if choose {
        "selected Clean → Continue; dialog closed"
    } else {
        "dialog absent without interaction"
    };
    println!(
        "Plannotator {name} at {url}: document rendered; {onboarding}; resolution cookie present"
    );
    close(s, &target);
}

#[test]
#[ignore = "launches the verified offscreen CEF engine; run with the private fixture and focus sampler"]
fn live_browser_profile() {
    let scratch = PathBuf::from(env::var_os("INBOX_PROFILE_FIXTURE").unwrap());
    assert!(scratch.is_absolute() && scratch.join("fixture-marker").is_file());
    assert!(
        opencode_inbox::instance::id().starts_with("dev.opencode.async-inbox.native.dev.profile-")
    );
    assert_eq!(
        env::var_os("ASYNC_INBOX_SOURCES_FILE").map(PathBuf::from),
        Some(scratch.join("sources.json"))
    );
    assert_eq!(
        env::var_os("HOME").map(PathBuf::from),
        Some(scratch.join("home"))
    );
    for var in [
        "OPENCODE_BROWSER_PROFILE",
        "OPENCODE_BROWSER_ENGINE_APP",
        "OPENCODE_BROWSER_ENGINE_BIN",
        "OPENCODE_BROWSER_SOCKET",
    ] {
        assert!(
            env::var_os(var).is_none(),
            "{var} must not override the test instance"
        );
    }
    let phase = env::var("INBOX_PROFILE_PHASE").unwrap();
    let mut s = State::default();
    start(&mut s, Arc::new(|| {}));
    let profile = scratch.join("browser/data/inbox/sidekick-browser-profile");
    assert_eq!(
        s.sidekick_browser.host.engine_profile_dir(),
        Some(profile.clone())
    );
    let annotation_review = |var| Page::Annotation(loopback_fixture(var));
    if matches!(phase.as_str(), "annotation-write" | "annotation-relaunch") {
        assert!(env::var_os("OPENCODE_BROWSER_MOCK_KEYCHAIN").is_none());
        s.sidekick_browser.host.set_keep_engine(true);
        println!("Windowless Inbox fixture PID: {}", std::process::id());
        if phase == "annotation-write" {
            check_plan_look(
                &mut s,
                annotation_review("INBOX_PROFILE_PLANNOTATOR"),
                "One",
                true,
            );
            check_plan_look(
                &mut s,
                annotation_review("INBOX_PROFILE_OTHER_PLANNOTATOR"),
                "Two",
                false,
            );
        } else {
            check_plan_look(
                &mut s,
                annotation_review("INBOX_PROFILE_RELAUNCH_PLANNOTATOR"),
                "Three",
                false,
            );
        }
        shutdown(&mut s);
        assert!(profile.join("opencode-cookie-key").is_file());
        println!("profile phase passed");
        return;
    }
    let first_origin = loopback_fixture("INBOX_PROFILE_URL");
    let second_origin = loopback_fixture("INBOX_PROFILE_OTHER_URL");
    let read = format!("{first_origin}/read");
    match phase.as_str() {
        "mock" | "write" => {
            if phase == "mock" {
                // The signed engine deliberately uses a temporary profile with
                // a mock key. Keep this process alive to test context lifetime.
                assert_eq!(
                    env::var("OPENCODE_BROWSER_MOCK_KEYCHAIN").as_deref(),
                    Ok("1")
                );
                s.sidekick_browser.host.set_keep_engine(true);
                for (url, expected) in [
                    (format!("{first_origin}/write"), "profile:fixture:fixture"),
                    (read.clone(), "profile:null:null"),
                ] {
                    let tab = s.sidekick_browser.host.open_tab_with_context(
                        &url,
                        Vec::new(),
                        browser_pane::ContextKind::Private,
                        true,
                        false,
                    );
                    assert_eq!(wait_title(&mut s, tab, "profile:"), expected);
                    s.sidekick_browser.host.close_tab(tab);
                }
                println!("previous per-tab private context loses site data on tab close");
            }
            let (target, tab) = open(&mut s, Page::Web(format!("{first_origin}/write")));
            assert_eq!(
                wait_title(&mut s, tab, "profile:"),
                "profile:fixture:fixture"
            );
            close(&mut s, &target);
            let (target, tab) = open(&mut s, Page::Web(read));
            let title = wait_title(&mut s, tab, "profile:");
            println!("sidekick-reopen {title}");
            assert_eq!(title, "profile:fixture:fixture");
            close(&mut s, &target);
        }
        "relaunch" | "update" => {
            let (target, tab) = open(&mut s, Page::Web(read));
            assert_eq!(
                wait_title(&mut s, tab, "profile:"),
                "profile:fixture:fixture"
            );
            close(&mut s, &target);
        }
        phase => panic!("unknown profile phase: {phase}"),
    }
    let (target, tab) = open(&mut s, Page::Web(format!("{second_origin}/read")));
    // Cookies are host-scoped, but localStorage is origin-scoped (including port).
    assert_eq!(wait_title(&mut s, tab, "profile:"), "profile:fixture:null");
    close(&mut s, &target);
    let (target, tab) = open(&mut s, Page::LocalHtml(scratch.join("preview.html")));
    assert_eq!(
        wait_title(&mut s, tab, "preview:"),
        "preview:oc-preview:::blocked:blocked"
    );
    close(&mut s, &target);
    for (variable, name) in [
        ("INBOX_PROFILE_PLANNOTATOR", "One"),
        ("INBOX_PROFILE_OTHER_PLANNOTATOR", "Two"),
    ] {
        let url = loopback_fixture(variable);
        check_plan_look(&mut s, Page::Web(url), name, name == "One");
    }
    shutdown(&mut s);
    println!("profile phase passed");
}
