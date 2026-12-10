use super::*;
use std::{env, thread};

fn until(s: &mut State, visible: bool, reason: &str, check: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        poll(s, visible);
        if check(s) {
            return;
        }
        assert!(Instant::now() < deadline, "{reason}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn open(s: &mut State, target: &Target) -> u64 {
    show(s, target, false, &mut Tx::default());
    let tab = s.sidekick_browser.active().unwrap().tab.unwrap();
    until(s, true, "the loopback fixture didn't load", |s| {
        s.sidekick_browser.host.tab(tab).is_some_and(|tab| {
            tab.title == "Private close fixture" && !tab.loading && tab.engine_confirmed()
        })
    });
    tab
}

fn request_close(s: &mut State, tab: u64) {
    let request = s
        .sidekick_browser
        .host
        .send_cdp(
            tab,
            "Runtime.evaluate",
            serde_json::json!({"expression": "setTimeout(() => window.close(), 100); 'scheduled'"}),
            None,
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        poll(s, true);
        if let Some(result) = s.sidekick_browser.host.take_cdp_response(request) {
            assert_eq!(result.unwrap()["result"]["value"], "scheduled");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "CEF did not schedule window.close()"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "connects to a genuine offscreen private CEF fixture supervised by the focus sampler"]
fn live_page_requested_close() {
    let socket = PathBuf::from(env::var_os("INBOX_CLOSE_SOCKET").unwrap());
    assert!(socket.is_absolute() && socket.with_file_name("fixture-marker").is_file());
    let url = env::var("INBOX_CLOSE_URL").unwrap();
    assert!(policy::destination_origin(&url)
        .is_some_and(|origin| origin.starts_with("http://127.0.0.1:")));
    let mut s = State::default();
    s.sidekick_browser = Browser {
        host: BrowserHost::with_socket(socket.clone()),
        live: true,
        ..Browser::default()
    };
    s.sidekick_browser
        .host
        .set_profile_dir(socket.with_file_name("unused-inbox-profile"));
    // This driver owns the existing process and socket; keep it available for reopen.
    s.sidekick_browser.host.set_keep_engine(true);
    let a = Target {
        owner: BrowserOwner::Session(("local".into(), "fixture-a".into())),
        page: Page::Web(url.clone()),
    };
    let b = Target {
        owner: BrowserOwner::Session(("local".into(), "fixture-b".into())),
        page: Page::Web(url),
    };
    let foreground = open(&mut s, &a);
    let background = open(&mut s, &b);
    request_close(&mut s, background);
    assert_eq!(open(&mut s, &a), foreground);
    let requested = Instant::now();
    until(&mut s, true, "the background close wasn't observed", |s| {
        engine_closed(s, &b)
    });
    let background_ms = requested.elapsed().as_millis();
    assert!(s.sidekick_browser.host.tab(background).is_none());
    assert_eq!(s.sidekick_browser.active().unwrap().tab, Ok(foreground));
    assert!(!engine_closed(&s, &a));

    request_close(&mut s, foreground);
    let requested = Instant::now();
    until(&mut s, true, "the foreground close wasn't observed", |s| {
        engine_closed(s, &a)
    });
    let foreground_ms = requested.elapsed().as_millis();
    assert!(s.sidekick_browser.host.tab(foreground).is_none());
    assert!(s.sidekick_browser.active().is_none());

    reopen(&mut s, &a);
    assert_ne!(open(&mut s, &a), foreground);
    assert!(!engine_closed(&s, &a));
    assert!(engine_closed(&s, &b));
    println!(
        "genuine CEF close latency: visible {foreground_ms} ms; background {background_ms} ms"
    );
    s.sidekick_browser.host.shutdown_sidecar();
}
