use crate::graphite::FocusLight as _;
use crate::{graphite as g, ui::State};
use browser_pane::{installer, policy, BrowserHost, EngineStatus, PreviewSpec};
use pulldown_cmark::{Event, Options, Parser, Tag};
use rune::{col, el, row, text, Cx, El, Key, KeyEvent, Tx, Waker};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

mod keyboard;
pub(crate) use keyboard::ime;
#[cfg(test)]
mod close_test;

pub(crate) const SURFACE_KEY: &str = "sidekick-browser-surface";
const MAX_HTML_BYTES: u64 = 16 * 1024 * 1024;
type SessionKey = (String, String); // Source ID, session ID.

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum Page {
    Web(String),
    LocalHtml(PathBuf),
    Annotation(String),
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(crate) struct Target {
    owner: BrowserOwner,
    page: Page,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum BrowserOwner {
    Session(SessionKey),
    Annotation(String), // Full, source-qualified message ID.
}

pub(crate) fn annotation_target(card: &str, url: String) -> Target {
    Target {
        owner: BrowserOwner::Annotation(card.into()),
        page: Page::Annotation(url),
    }
}

fn web_url(url: &str) -> Option<&str> {
    let url = url.trim();
    (!url.chars().any(|c| c.is_control() || c == '\\') && policy::destination_origin(url).is_some())
        .then_some(url)
}

fn html_path(href: &str) -> Option<PathBuf> {
    let path = if policy::is_file_scheme(href) {
        policy::local_file_path(href)?.into()
    } else {
        PathBuf::from(href)
    };
    (path.is_absolute()
        && !href.starts_with("//")
        && !href.chars().any(|c| c.is_control() || c == '\\')
        && path.components().all(|c| match c {
            Component::RootDir => true,
            Component::Normal(name) => name.to_str().is_some_and(|s| !s.starts_with('.')),
            _ => false,
        })
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm")))
    .then_some(path)
}

pub(crate) fn target(_: &State, row: &Value) -> Option<Target> {
    row_target(row)
}

fn row_target(row: &Value) -> Option<Target> {
    let session = row["sessionID"].as_str().filter(|id| !id.is_empty())?;
    let identity = serde_json::from_str::<[String; 3]>(session).ok();
    let (source, session_id) = if let Some([source, kind, id]) = &identity {
        if kind != "session" || id.is_empty() {
            return None;
        }
        (source.as_str(), id.as_str())
    } else {
        let source = row["sourceID"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| row["host"].as_str().filter(|s| !s.is_empty()))
            .unwrap_or("local");
        (source, session)
    };
    let card = &row["card"];
    let review = (card["kind"] == "review")
        .then(|| card["url"].as_str())
        .flatten()
        .and_then(|url| {
            web_url(url).map(|url| Page::Web(url.into())).or_else(|| {
                (source == "local" && policy::is_file_scheme(url))
                    .then(|| html_path(url).map(Page::LocalHtml))
                    .flatten()
            })
        });
    let evidence = card["evidence"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|e| {
            if e["kind"] == "mermaid" {
                return None;
            }
            e["source"].as_str().and_then(web_url)
        });
    let page = review
        .or_else(|| evidence.map(|url| Page::Web(url.into())))
        .or_else(|| {
            // Federation already removes nonportable review/evidence targets. A remote
            // Markdown body has no such rewriting, so leave its links on the card.
            if source != "local" {
                return None;
            }
            [card["brief"].as_str(), row["body"].as_str()]
                .into_iter()
                .flatten()
                .flat_map(|markdown| Parser::new_ext(markdown, Options::ENABLE_GFM))
                .find_map(|event| match event {
                    Event::Start(Tag::Link { dest_url, .. }) => web_url(&dest_url)
                        .map(|url| Page::Web(url.into()))
                        .or_else(|| html_path(&dest_url).map(Page::LocalHtml)),
                    Event::Code(code) => html_path(&code).map(Page::LocalHtml),
                    _ => None,
                })
        })?;
    Some(Target {
        owner: BrowserOwner::Session((source.into(), session_id.into())),
        page,
    })
}

struct SessionPage {
    page: Page,
    tab: Result<u64, &'static str>,
    close_probe: CloseProbe,
    // Drop the grant after its tab closes. The engine can read only this copy,
    // never siblings of the explicitly opened document.
    _preview: Option<tempfile::TempDir>,
}

#[derive(Default)]
struct CloseProbe {
    sent_at: Option<Instant>,
    request: Option<u64>,
}

impl CloseProbe {
    fn poll(
        &mut self,
        host: &mut BrowserHost,
        tab: u64,
        now: Instant,
        delay: Duration,
        wake: &mut Option<Instant>,
    ) -> bool {
        if !host.tab_open_in_engine(tab) || !host.tab(tab).is_some_and(|tab| tab.engine_confirmed())
        {
            host_cancel(host, self.request.take());
            self.sent_at = None;
            return false;
        }
        if let Some(request) = self.request {
            let deadline = self.sent_at.unwrap() + delay.max(Duration::from_millis(250));
            match host.take_cdp_response(request) {
                Some(result) => {
                    self.request = None;
                    if let Err(error) = result
                        && error["error"] == "send_dev_tools_message rejected"
                    {
                        return true;
                    }
                }
                None if now < deadline => {
                    wake_at(wake, deadline);
                    return false;
                }
                None => host_cancel(host, self.request.take()),
            }
        }
        let next = self.sent_at.map_or(now, |sent| sent + delay);
        if now >= next {
            // CEF 156 destroys the windowless browser for window.close() without
            // sending TabClosed. A fixed side-effect-free command detects a
            // destroyed CEF handle. Missing replies and normal CDP errors aren't closes.
            self.request = host
                .send_cdp(
                    tab,
                    "Runtime.evaluate",
                    serde_json::json!({"expression": "0"}),
                    None,
                )
                .ok();
            self.sent_at = Some(now);
            wake_at(wake, now + delay);
        } else {
            wake_at(wake, next);
        }
        false
    }
}

fn wake_at(wake: &mut Option<Instant>, deadline: Instant) {
    *wake = Some(wake.map_or(deadline, |current| current.min(deadline)));
}

fn host_cancel(host: &mut BrowserHost, request: Option<u64>) {
    if let Some(request) = request {
        host.cancel_cdp(request);
    }
}

#[derive(Default)]
pub(crate) struct Browser {
    host: BrowserHost,
    live: bool,
    startup_error: Option<&'static str>,
    #[cfg(target_os = "macos")]
    profile: Option<opencode_inbox::browser_profile::Profile>,
    prefetch_pending: bool,
    sessions: HashMap<BrowserOwner, SessionPage>,
    engine_closed: HashSet<Target>,
    close_probe_wake: Option<Instant>,
    exported_previews: Vec<tempfile::TempDir>,
    #[cfg(target_os = "macos")]
    external_launches: Vec<std::sync::mpsc::Receiver<io::Result<()>>>,
    shown: Option<BrowserOwner>,
    last_status: Option<EngineStatus>,
    fixture_status: Option<EngineStatus>,
}

pub(crate) fn fixture_status(s: &mut State, status: EngineStatus) {
    assert!(s.demo && !s.sidekick_browser.live);
    s.sidekick_browser.fixture_status = Some(status);
}

#[cfg(test)]
pub(crate) fn fixture_engine_close(s: &mut State, target: &Target) {
    let browser = &mut s.sidekick_browser;
    assert!(s.demo && !browser.live);
    let tab = browser.host.insert_mock_tab("", "", EngineStatus::Ready);
    let page = browser.sessions.get_mut(&target.owner).unwrap();
    assert_eq!(page.page, target.page);
    page.tab = Ok(tab);
    browser.host.close_tab(tab);
    assert!(browser.forget_closed_tab(tab));
    assert!(!browser.forget_closed_tab(tab));
}

pub(crate) fn start(s: &mut State, waker: Waker) {
    let browser = &mut s.sidekick_browser;
    let id = opencode_inbox::instance::id();
    let dirs = if id != opencode_inbox::instance::DEFAULT_ID {
        std::env::var_os("ASYNC_INBOX_SOURCES_FILE")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .and_then(|path| path.parent().map(|root| root.join("browser")))
            .map(|root| rune::dirs::AppDirs::rooted(root, "inbox"))
    } else {
        None
    };
    let Some(dirs) = dirs.or_else(|| rune::dirs::AppDirs::new(&id)) else {
        return;
    };
    let profile = dirs.data().join("sidekick-browser-profile");
    browser.host.set_profile_dir(profile.clone());
    // The pinned host gives OPENCODE_BROWSER_PROFILE precedence, including in
    // release builds. Never attach Inbox to another app or instance's profile.
    if browser.host.engine_profile_dir().as_deref() != Some(profile.as_path()) {
        browser.startup_error = Some("Inbox cannot open an overridden browser profile.");
        return;
    }
    installer::set_home(dirs);
    #[cfg(target_os = "macos")]
    {
        browser.profile = Some(opencode_inbox::browser_profile::Profile::new(profile));
    }
    browser.host.set_shell_shortcut(sidekick_chord);
    browser.host.set_waker(waker.clone());
    browser.live = true;
    browser.prefetch_pending = true;
    waker();
}

// Override browser-pane's shell shortcuts: Inbox owns only the three sidekick
// chords. The window key handler also catches them by physical key position.
fn sidekick_chord(event: &KeyEvent) -> bool {
    let m = event.mods;
    m.cmd
        && !m.ctrl
        && !m.alt
        && !m.shift
        && match &event.key {
            Key::Command('[' | ']' | 'w' | 'W') => true,
            Key::Text(text) => matches!(text.as_str(), "[" | "]" | "w" | "W"),
            _ => false,
        }
}

pub(crate) fn poll(s: &mut State, visible: bool) -> bool {
    let browser = &mut s.sidekick_browser;
    if !browser.live {
        return false;
    }
    if std::mem::take(&mut browser.prefetch_pending) {
        browser.host.fetch_in_background();
    }
    let tab = browser
        .active()
        .and_then(|page| page.tab.ok())
        .filter(|_| visible);
    browser.host.set_visible_tabs(tab.as_slice());
    let mut changed = browser.host.poll_slice() & BrowserHost::POLL_UI_CHANGED != 0;
    #[cfg(target_os = "macos")]
    if let Some(profile) = &mut browser.profile {
        let (connected, ready) = browser.host.engine_state_flags();
        changed |= profile.poll(connected, ready, || installer::try_socket_path().ok());
    }
    let closed: Vec<_> = browser.host.drain_closed_tabs().collect();
    for (tab, _) in closed {
        changed |= browser.forget_closed_tab(tab);
    }
    changed |= browser.poll_close_probes(tab);
    #[cfg(target_os = "macos")]
    browser
        .external_launches
        .retain(|launch| match launch.try_recv() {
            Ok(Ok(())) => false,
            Ok(Err(error)) => {
                s.notice = format!("Could not open the HTML preview: {error}");
                changed = true;
                false
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
        });
    let status = browser.host.status();
    let status_changed = browser.last_status.as_ref() != Some(&status);
    browser.last_status = Some(status);
    changed || (tab.is_some() && status_changed)
}

pub(crate) fn temporary_profile(s: &State) -> bool {
    #[cfg(target_os = "macos")]
    return s
        .sidekick_browser
        .profile
        .as_ref()
        .is_some_and(opencode_inbox::browser_profile::Profile::is_temporary);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = s;
        false
    }
}

pub(crate) fn wake_after(s: &State, tx: &mut Tx) {
    if let Some(deadline) = s.sidekick_browser.close_probe_wake {
        tx.wake_after(deadline.saturating_duration_since(Instant::now()));
    }
}

pub(crate) fn shutdown(s: &mut State) {
    let browser = &mut s.sidekick_browser;
    if browser.live {
        installer::quit();
        browser.host.shutdown_sidecar();
        installer::quit_wait();
        browser.sessions.clear();
        browser.live = false;
    }
}

impl Browser {
    fn active(&self) -> Option<&SessionPage> {
        self.sessions.get(self.shown.as_ref()?)
    }

    fn remove(&mut self, session: &BrowserOwner) {
        if let Some(previous) = self.sessions.remove(session)
            && let Ok(tab) = previous.tab
        {
            host_cancel(&mut self.host, previous.close_probe.request);
            self.host.close_tab(tab);
        }
    }

    fn forget_closed_tab(&mut self, tab: u64) -> bool {
        let Some(session) = self
            .sessions
            .iter()
            .find_map(|(session, page)| (page.tab == Ok(tab)).then(|| session.clone()))
        else {
            // An acknowledgement may arrive after an explicit close or a replacement.
            return false;
        };
        let page = self.sessions.remove(&session).unwrap();
        host_cancel(&mut self.host, page.close_probe.request);
        if self.shown.as_ref() == Some(&session) {
            self.shown = None;
        }
        self.engine_closed.insert(Target {
            owner: session,
            page: page.page,
        });
        true
    }

    fn poll_close_probes(&mut self, visible_tab: Option<u64>) -> bool {
        // Inbox has no DevTools event subscribers; drain the response barrier
        // without propagating or retaining page events.
        self.host.clear_cdp_events();
        let now = Instant::now();
        let mut wake = None;
        let lost: Vec<_> = self
            .sessions
            .values_mut()
            .filter_map(|page| {
                let tab = page.tab.ok()?;
                let delay = if Some(tab) == visible_tab {
                    Duration::from_millis(100)
                } else {
                    Duration::from_millis(500)
                };
                page.close_probe
                    .poll(&mut self.host, tab, now, delay, &mut wake)
                    .then_some(tab)
            })
            .collect();
        self.close_probe_wake = wake;
        for &tab in &lost {
            // Clear the stale host model as well as Inbox's session mapping.
            self.host.close_tab(tab);
            self.forget_closed_tab(tab);
        }
        !lost.is_empty()
    }

    fn open(&mut self, page: &Page) -> SessionPage {
        let (tab, preview) = if !self.live {
            (Err(self.startup_error.unwrap_or("Browser preview")), None)
        } else {
            match page {
                // Default is persistent inside this Inbox instance's own engine
                // profile. Local HTML still gets its own confined preview context.
                Page::Web(url) => (Ok(self.host.open_tab(url)), None),
                Page::Annotation(url) => (
                    // It shares the instance profile but is not an address-bar navigation.
                    Ok(self.host.open_tab_with_roots(url, Vec::new(), false)),
                    None,
                ),
                Page::LocalHtml(path) => match prepare_html(path) {
                    Ok((preview, root)) => {
                        let tab = self.host.open_preview_tab(
                            "Local HTML preview",
                            PreviewSpec::Local {
                                root,
                                document: "index.html".into(),
                            },
                            false,
                        );
                        (Ok(tab), Some(preview))
                    }
                    Err(_) => (Err("The HTML file is unavailable or exceeds 16 MB."), None),
                },
            }
        };
        SessionPage {
            page: page.clone(),
            tab,
            close_probe: CloseProbe::default(),
            _preview: preview,
        }
    }
}

pub(crate) fn engine_closed(s: &State, target: &Target) -> bool {
    s.sidekick_browser.engine_closed.contains(target)
}

pub(crate) fn reopen(s: &mut State, target: &Target) {
    s.sidekick_browser.engine_closed.remove(target);
}

fn prepare_html(path: &Path) -> io::Result<(tempfile::TempDir, String)> {
    let source = fs::symlink_metadata(path)?;
    if !source.is_file() || source.len() > MAX_HTML_BYTES {
        return Err(io::Error::other("not a supported HTML file"));
    }
    let mut options = File::options();
    options.read(true);
    // Avoid following a substituted final component or blocking on a FIFO.
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NOFOLLOW: i32 = 0x100;
        const O_NONBLOCK: i32 = 0x004;
        options.custom_flags(O_NOFOLLOW | O_NONBLOCK);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NOFOLLOW: i32 = 0x20000;
        const O_NONBLOCK: i32 = 0x00800;
        options.custom_flags(O_NOFOLLOW | O_NONBLOCK);
    }
    let file = options.open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() {
        return Err(io::Error::other("not a regular HTML file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (opened.dev(), opened.ino()) != (source.dev(), source.ino()) {
            return Err(io::Error::other("HTML file changed before opening"));
        }
    }
    let preview = tempfile::Builder::new()
        .prefix("inbox-sidekick-html-")
        .tempdir()?;
    let root = preview
        .path()
        .canonicalize()?
        .into_os_string()
        .into_string()
        .map_err(|_| io::Error::other("invalid preview directory"))?;
    let mut copy = File::create(preview.path().join("index.html"))?;
    if io::copy(&mut file.take(MAX_HTML_BYTES + 1), &mut copy)? > MAX_HTML_BYTES {
        return Err(io::Error::other("HTML file exceeds limit"));
    }
    Ok((preview, root))
}

pub(crate) fn show(s: &mut State, target: &Target, focused: bool, tx: &mut Tx) {
    let browser = &mut s.sidekick_browser;
    if browser
        .sessions
        .get(&target.owner)
        .is_none_or(|old| old.page != target.page)
    {
        // Open first so replacing the only tab doesn't tear down the running engine.
        let page = browser.open(&target.page);
        browser.remove(&target.owner);
        browser.sessions.insert(target.owner.clone(), page);
    }
    browser.shown = Some(target.owner.clone());
    if let Some(tab) = browser.active().and_then(|p| p.tab.ok()) {
        browser.host.focus_tab(tab);
    }
    if focused {
        tx.focus_when_shown(SURFACE_KEY, tx.by_keys());
    }
}

pub(crate) fn hide(s: &mut State) {
    s.sidekick_browser.shown = None;
    s.sidekick_browser.host.set_visible_tabs(&[]);
}

pub(crate) fn has_target(s: &State, target: &Target) -> bool {
    s.sidekick_browser
        .sessions
        .get(&target.owner)
        .is_some_and(|page| page.page == target.page)
}

pub(crate) fn close(s: &mut State, target: &Target) {
    if !has_target(s, target) {
        return;
    }
    if s.sidekick_browser.shown.as_ref() == Some(&target.owner) {
        hide(s);
    }
    s.sidekick_browser.remove(&target.owner);
}

fn external_url<'a>(s: &'a State, target: &'a Target) -> Option<&'a str> {
    let Page::Web(initial) = &target.page else {
        return None;
    };
    let browser = &s.sidekick_browser;
    browser
        .sessions
        .get(&target.owner)
        .filter(|page| page.page == target.page)
        .and_then(|page| browser.host.tab(page.tab.ok()?))
        .and_then(|tab| web_url(&tab.url))
        .or(Some(initial))
}

pub(crate) fn can_open_external(s: &State, target: &Target) -> bool {
    matches!(target.page, Page::LocalHtml(_)) || external_url(s, target).is_some()
}

pub(crate) fn external(s: &mut State, target: &Target, tx: &mut Tx) {
    match &target.page {
        Page::Web(_) => {
            if let Some(url) = external_url(s, target) {
                open_web(s, tx, url.to_owned());
            }
        }
        Page::Annotation(_) => {}
        Page::LocalHtml(path) => {
            if s.demo {
                s.notice = "Open a copy of the local HTML preview".into();
                return;
            }
            // Keep the private copy alive if the sidekick closes before the browser reads it.
            let result = prepare_html(path).and_then(|(copy, _)| {
                let document = copy.path().join("index.html");
                dispatch_html(&mut s.sidekick_browser, tx, document)?;
                s.sidekick_browser.exported_previews.push(copy);
                Ok(())
            });
            if let Err(error) = result {
                s.notice = format!("Could not open the HTML preview: {error}");
            }
        }
    }
}

fn dispatch_html(browser: &mut Browser, tx: &mut Tx, document: PathBuf) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    if browser.live {
        let waker = browser.host.message_waker();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("inbox-open-html".into())
            .spawn(move || {
                let _ = send.send(open_html_in_default_browser(&document));
                if let Some(wake) = waker {
                    wake();
                }
            })?;
        browser.external_launches.push(receive);
        return Ok(());
    }
    tx.open_path(document).map_err(io::Error::other)
}

#[cfg(target_os = "macos")]
fn open_html_in_default_browser(document: &Path) -> io::Result<()> {
    use std::process::Command;
    // Ask which app handles HTTPS without visiting any URL. Pass the file and
    // app paths as arguments so the document never reaches the script parser.
    let lookup = Command::new("/usr/bin/osascript")
        .args([
            "-l",
            "JavaScript",
            "-e",
            concat!(
            "ObjC.import('AppKit'); ",
            "ObjC.unwrap($.NSWorkspace.sharedWorkspace.",
            "URLForApplicationToOpenURL($.NSURL.URLWithString('https://example.invalid/')).path)"
        ),
        ])
        .output()?;
    let app = std::str::from_utf8(&lookup.stdout)
        .map_err(io::Error::other)?
        .trim();
    if !lookup.status.success() || !Path::new(app).is_absolute() {
        return Err(io::Error::other("could not find the default browser"));
    }
    if Command::new("/usr/bin/open")
        .args(["-a", app, "--"])
        .arg(document)
        .status()?
        .success()
    {
        Ok(())
    } else {
        Err(io::Error::other(
            "the default browser did not open the file",
        ))
    }
}

fn open_web(s: &mut State, tx: &mut Tx, url: String) {
    if s.demo {
        s.notice = format!("Preview link: {url}");
    } else if let Err(error) = tx.open_url(&url) {
        s.notice = format!("Could not open link: {error}");
    }
}

enum BrowserNotice {
    Loading(&'static str),
    Downloading(u64, Option<u64>),
    Error { message: String, retry: bool },
}

pub(crate) fn pane(s: &State, cx: &mut Cx<State>) -> El {
    let browser = &s.sidekick_browser;
    let active = browser.active();
    let status = browser.host.status();
    let surface = active.and_then(|page| page.tab.ok()).map_or_else(
        || {
            el().key(SURFACE_KEY)
                .focusable(true)
                .focus_on_press()
                .grow(1.)
        },
        |tab| {
            browser
                .host
                .surface_el(
                    SURFACE_KEY,
                    tab,
                    cx.env().scale,
                    1.,
                    |state: &mut State| &mut state.sidekick_browser.host,
                    |_, _| {},
                )
                .chain_on_key_preview(keyboard::repeat)
                .on_key_up(move |s, event, tx| keyboard::key_up(s, tab, event, tx))
                .focus_on_press()
        },
    );
    let detail = active.and_then(|page| {
        let engine_status = if let Some(status) = &browser.fixture_status {
            status
        } else {
            let tab = match page.tab {
                Err(error) => {
                    return Some(BrowserNotice::Error {
                        message: error.into(),
                        retry: false,
                    });
                }
                Ok(tab) => tab,
            };
            if let Some(error) = browser
                .host
                .tab(tab)
                .and_then(|tab| tab.load_error.as_ref().or(tab.refusal.as_ref()))
            {
                return Some(BrowserNotice::Error {
                    message: error.clone(),
                    retry: false,
                });
            }
            &status
        };
        match engine_status {
            EngineStatus::Ready => None,
            EngineStatus::Unsupported => Some(BrowserNotice::Error {
                message: "Browser engine is unavailable.".into(),
                retry: false,
            }),
            EngineStatus::Failed(failure) => Some(BrowserNotice::Error {
                message: failure.fault.to_string(),
                retry: true,
            }),
            EngineStatus::Downloading {
                downloaded_bytes,
                total_bytes,
            } => Some(BrowserNotice::Downloading(*downloaded_bytes, *total_bytes)),
            EngineStatus::Verifying => {
                Some(BrowserNotice::Loading("Verifying the browser engine…"))
            }
            EngineStatus::Connecting | EngineStatus::Installed => {
                Some(BrowserNotice::Loading("Starting the browser engine…"))
            }
            _ => Some(BrowserNotice::Loading("Preparing the browser engine…")),
        }
    });
    let panel = col()
        .w_full()
        .h_full()
        .min_w(0.)
        .min_h(0.)
        .fill(g::paint(g::BASE));
    let Some(notice) = detail else {
        if active.is_some() && browser.fixture_status == Some(EngineStatus::Ready) {
            return panel.child(surface.child(fixture_review_page()));
        }
        return panel.child(surface);
    };
    let status_view = col()
        .w_full()
        .max_w(352.)
        .padding(14.)
        .gap(8.)
        .radius(4.)
        .fill(g::paint(g::PANEL))
        .border(0.5, g::paint(g::HAIR))
        .instant_changes();
    let title = |message: &str, tone| {
        text(message)
            .font(rune::TextStyle::new(15., 600.).lh(19.))
            .color(g::paint(tone))
            .w_full()
            .wrap_anywhere()
    };
    let mut status_view = match notice {
        BrowserNotice::Loading(message) => status_view.child(title(message, g::TITLE)),
        BrowserNotice::Downloading(bytes, total) => {
            let progress = total.filter(|&total| total > 0).map(|total| {
                let percent = (bytes.saturating_mul(100) / total).min(100);
                (percent, total)
            });
            let detail = match progress {
                Some((percent, total)) => format!(
                    "{percent}% · {} of {} MB",
                    bytes / 1_000_000,
                    total.div_ceil(1_000_000)
                ),
                None => format!("{} MB downloaded", bytes / 1_000_000),
            };
            status_view
                .child(title("Installing the browser engine", g::TITLE))
                .child(
                    row()
                        .w_full()
                        .h(3.)
                        .radius(1.5)
                        .fill(g::paint(g::TRACK))
                        .children(progress.map(|(percent, _)| {
                            el().w_frac(percent as f32 / 100.)
                                .h_full()
                                .radius(1.5)
                                .fill(g::paint(g::ACCENT))
                        })),
                )
                .child(g::caption(detail, g::SECONDARY).truncate())
                .child(
                    text("The page opens here when installation finishes.")
                        .font(rune::TextStyle::new(12., 400.).lh(16.))
                        .color(g::paint(g::SECONDARY))
                        .wrap(),
                )
        }
        BrowserNotice::Error { message, retry } => {
            if retry {
                let mut reason = message.chars();
                let initial: String = reason
                    .next()
                    .into_iter()
                    .flat_map(char::to_uppercase)
                    .collect();
                let reason = initial + reason.as_str();
                status_view
                    .child(title("The browser engine could not be installed", g::TITLE))
                    .child(
                        text(&reason)
                            .font(rune::TextStyle::new(12., 400.).lh(16.))
                            .color(g::paint(g::DANGER))
                            .wrap_anywhere()
                            .max_lines(3)
                            .help_when_truncated(&reason),
                    )
                    .child(button("Retry", g::ACCENT, |s: &mut State, _| {
                        if s.sidekick_browser.fixture_status.is_none() {
                            s.sidekick_browser.host.retry_install();
                        }
                    }))
            } else {
                status_view.child(
                    title(&message, g::DANGER)
                        .max_lines(3)
                        .help_when_truncated(&message),
                )
            }
        }
    };
    if let Some((session, page)) = browser.shown.as_ref().zip(active) {
        let target = Target {
            owner: session.clone(),
            page: page.page.clone(),
        };
        if can_open_external(s, &target) {
            status_view = status_view.child(button(
                "Open in the default browser",
                g::BODY,
                move |s, tx| external(s, &target, tx),
            ));
        }
    }
    // Keep the real focus target mounted, and anchor the bottom action while
    // progress and error copy change above it.
    panel.child(surface).child(
        col()
            .absolute(0., 0.)
            .w_full()
            .h_frac(0.66)
            .items_center()
            .justify_end()
            .px(16.)
            .child(status_view),
    )
}

fn fixture_review_page() -> El {
    col()
        .key("sidekick-browser-fixture-page")
        .w_full()
        .h_full()
        .padding(24.)
        .gap(16.)
        .child(
            text("Shortcut label review")
                .font(rune::TextStyle::new(23., 600.))
                .wrap(),
        )
        .child(
            text("Check the labels below before publishing the updated shortcuts.")
                .wrap()
                .color(g::paint(g::META)),
        )
        .child(
            col()
                .padding(14.)
                .gap(8.)
                .border(1., g::paint(g::HAIR))
                .radius(5.)
                .child(text("Archive"))
                .child(text("Snooze")),
        )
}

fn button(
    label: &'static str,
    tone: g::Tone,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    row()
        .key(label)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .h(28.)
        .px(10.)
        .radius(4.)
        .center()
        .border(0.5, g::paint(g::LINE))
        .hover_fill(g::paint(g::SELECTED))
        .press_fill(g::paint(g::SEGMENT))
        .hover_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
        .press_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
        .focus_light()
        .child(
            text(label)
                .font(rune::TextStyle::new(12.5, 550.))
                .color(g::paint(tone)),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.instant();
            action(s, tx);
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_only_supported_targets_from_a_card() {
        let local = |brief| json!({"sessionID":"s","card":{"brief":brief}});
        assert_eq!(
            row_target(&local("[report](file:///tmp/report.html)"))
                .unwrap()
                .page,
            Page::LocalHtml("/tmp/report.html".into())
        );
        assert!(row_target(&local("[site](https://user:pass@example.com)")).is_none());
        assert!(row_target(&local("[report](file://host/tmp/report.html)")).is_none());
        assert!(row_target(&local("[report](/tmp/.private/report.html)")).is_none());
        let review = |source| {
            json!({
                "sessionID": serde_json::to_string(&[source, "session", "s"]).unwrap(),
                "card":{"kind":"review","url":"file:///tmp/report.html"}
            })
        };
        assert_eq!(
            row_target(&review("local")).unwrap().page,
            Page::LocalHtml("/tmp/report.html".into())
        );
        assert!(row_target(&review("ssh:example-host")).is_none());
        let public_review = |id, source| {
            json!({
                "sessionID": id,
                "sourceID": source,
                "card":{"kind":"review","url":"https://example.com/report"}
            })
        };
        let local = row_target(&public_review("s", "local")).unwrap();
        let remote = row_target(&public_review("s", "ssh:example-host")).unwrap();
        let qualified = row_target(&public_review(r#"["local","session","s"]"#, "local")).unwrap();
        assert_ne!(local.owner, remote.owner);
        assert_eq!(local.owner, qualified.owner);
        assert!(row_target(&json!({
            "sessionID":r#"["ssh:example-host","session","s"]"#,
            "card":{"brief":"[not local](http://127.0.0.1:8000)"}
        }))
        .is_none());
    }

    #[test]
    fn local_preview_contains_only_the_chosen_html() {
        let source = tempfile::tempdir().unwrap();
        let html = source.path().join("report.html");
        fs::write(&html, b"<h1>Preview</h1>").unwrap();
        fs::write(source.path().join("secret.txt"), b"secret").unwrap();
        let (preview, root) = prepare_html(&html).unwrap();
        assert_eq!(
            fs::read(Path::new(&root).join("index.html")).unwrap(),
            b"<h1>Preview</h1>"
        );
        assert_eq!(fs::read_dir(preview.path()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            let link = source.path().join("symlink.html");
            std::os::unix::fs::symlink(&html, &link).unwrap();
            assert!(prepare_html(&link).is_err());
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod profile_test;
