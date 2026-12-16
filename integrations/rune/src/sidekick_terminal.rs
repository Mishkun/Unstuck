//! Session-scoped PTYs for the Inbox sidekick. Ghostty handles rendering and input;
//! the Inbox owns which PTYs it creates, displays, and explicitly ends.
use crate::{graphite as g, ui::State};
use opencode_feature_terminal_surface as surface;
use opencode_kernel::{AppEnv, AppFeedback, AppOverlays};
use opencode_kit::{
    client::Server,
    local_service::parse_service_json,
    persistent_pty::{PersistentPtyInfo, TerminalCreate},
};
use rune::{col, text, Cx, El, Tx, Waker};
use rune_knobs::Knobs;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs, io,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use surface::TerminalSurfaceHost as _;

#[cfg(target_os = "macos")]
#[path = "sidekick_terminal/font.rs"]
mod font;

pub(crate) use surface::grid::SCREEN_KEY;
pub(crate) const TUI_TAB: &str = "tui";

pub(crate) struct Tab {
    pub id: String,
    pub title: String,
}

struct Entry {
    tab: Tab,
    request: u64,
    state: Pty,
    closing: bool,
    theme: Appearance,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Appearance {
    #[default]
    Dark,
    Light,
}

impl Appearance {
    fn from_dark(dark: bool) -> Self {
        if dark {
            Self::Dark
        } else {
            Self::Light
        }
    }

    fn dark(self) -> bool {
        matches!(self, Self::Dark)
    }
}

enum Pty {
    Saved,
    Starting,
    Open(String),
    Failed(String),
}

struct View {
    session: String,
    tab: String,
    wants_focus: bool,
    focus_pending: bool,
}

#[derive(Clone)]
struct Service {
    server: Server,
    pid: u64,
    version: Option<String>,
    password: Option<String>,
    registry: Arc<Mutex<Registry>>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Binding {
    session: String,
    tab: String,
    title: String,
    marker: String,
    pty: Option<String>,
    #[serde(default)]
    theme: Appearance,
}

struct Registry {
    path: PathBuf,
    bindings: Vec<Binding>,
}

impl Registry {
    fn open(path: PathBuf) -> io::Result<Self> {
        let directory = path.parent().expect("terminal registry parent");
        match check_private(directory, true) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self {
                    path,
                    bindings: Vec::new(),
                });
            }
            Err(error) => return Err(error),
        }
        let bindings = match check_private(&path, false) {
            Ok(()) => serde_json::from_slice(&fs::read(&path)?)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        Ok(Self { path, bindings })
    }

    fn find(&self, session: &str, tab: &str) -> Option<&Binding> {
        self.bindings
            .iter()
            .find(|binding| binding.session == session && binding.tab == tab)
    }

    fn change(&mut self, update: impl FnOnce(&mut Vec<Binding>)) -> Result<(), String> {
        let mut bindings = self.bindings.clone();
        update(&mut bindings);
        let save = || -> io::Result<()> {
            let directory = self.path.parent().expect("terminal registry parent");
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(directory)?;
            check_private(directory, true)?;
            let mut file = tempfile::NamedTempFile::new_in(directory)?;
            serde_json::to_writer(file.as_file_mut(), &bindings)?;
            file.as_file().sync_all()?;
            file.persist(&self.path)?;
            Ok(())
        };
        save().map_err(|_| "Could not save terminal ownership".to_owned())?;
        self.bindings = bindings;
        Ok(())
    }
}

fn check_private(path: &Path, directory: bool) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    let valid_type = if directory {
        metadata.is_dir()
    } else {
        metadata.is_file()
    };
    if !valid_type || metadata.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::other(
            "Terminal ownership storage must be private",
        ));
    }
    Ok(())
}

impl Service {
    fn verify(&self) -> Result<(), String> {
        let info = self
            .server
            .get("/api/info")
            .map_err(|_| "Could not reach the local OpenCode service".to_owned())?;
        let info = info.get("data").unwrap_or(&info);
        if info["pid"].as_u64() == Some(self.pid)
            && info["version"].as_str().is_some()
            && self
                .version
                .as_deref()
                .is_none_or(|version| info["version"] == version)
        {
            Ok(())
        } else {
            Err("The local OpenCode service changed. Reopen Inbox to reconnect.".into())
        }
    }

    fn create(
        &self,
        session: &str,
        tab: &str,
        title: &str,
        theme: Appearance,
    ) -> Result<PersistentPtyInfo, String> {
        self.verify()?;
        let value = self
            .server
            .get(&format!("/api/session/{session}"))
            .map_err(|_| "Could not load this OpenCode session".to_owned())?;
        let directory = value["data"]["location"]["directory"]
            .as_str()
            .filter(|path| !path.is_empty())
            .ok_or("Session directory unavailable")?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let marker = format!("Inbox {title} ({:x}-{now:x})", std::process::id());
        let mut create = TerminalCreate::new(&marker)
            .cwd(Some(directory.to_owned()))
            .env("COLORFGBG", if theme.dark() { "15;0" } else { "0;15" });
        if tab == TUI_TAB {
            let program = opencode_program().ok_or("OpenCode executable unavailable")?;
            create = create.command(
                Some(program),
                vec![
                    "--server".into(),
                    self.server.base.clone(),
                    "mini".into(),
                    "-s".into(),
                    session.into(),
                ],
            );
            if let Some(password) = &self.password {
                create = create.env("OPENCODE_PASSWORD", password);
            }
            // Persistent PTYs do not relay the emulator's answers to Mini's
            // startup palette queries. Set its appearance per process.
            let config = match theme {
                Appearance::Dark => r#"{"theme":{"mode":"dark"}}"#,
                Appearance::Light => r#"{"theme":{"mode":"light"}}"#,
            };
            create = create.env("OPENCODE_CLI_CONFIG_CONTENT", config);
        }
        // Save intent before the API write. If the process quits around creation,
        // a subsequent window can find the exact owned launch rather than create twice.
        {
            let mut registry = self.registry.lock().unwrap();
            if registry.find(session, tab).is_some() {
                return Err("This terminal already has a saved connection".into());
            }
            registry.change(|bindings| {
                bindings.push(Binding {
                    session: session.into(),
                    tab: tab.into(),
                    title: title.into(),
                    marker: marker.clone(),
                    pty: None,
                    theme,
                })
            })?;
        }
        let info = self
            .server
            .terminal_create(session, &create)
            .map_err(|_| "Could not start a terminal for this session".to_owned())?;
        if info.session_id != session {
            return Err("The service returned a terminal for a different session".into());
        }
        self.remember(session, tab, &info.id)?;
        Ok(info)
    }

    fn remember(&self, session: &str, tab: &str, pty: &str) -> Result<(), String> {
        self.registry.lock().unwrap().change(|bindings| {
            if let Some(binding) = bindings
                .iter_mut()
                .find(|b| b.session == session && b.tab == tab)
            {
                binding.pty = Some(pty.into());
            }
        })
    }

    fn lookup(&self, binding: &Binding) -> Result<Option<PersistentPtyInfo>, String> {
        self.verify()?;
        let terminals = self
            .server
            .terminal_list(&binding.session)
            .map_err(|_| "Could not list this session's terminals".to_owned())?;
        Ok(terminals.into_iter().find(|info| {
            info.session_id == binding.session
                && binding.pty.as_ref().map_or_else(
                    || {
                        info.user_title.as_deref() == Some(binding.marker.as_str())
                            || info.title == binding.marker
                    },
                    |pty| info.id == *pty,
                )
        }))
    }

    fn restore(&self, session: &str, tab: &str) -> Result<PersistentPtyInfo, String> {
        let binding = self
            .registry
            .lock()
            .unwrap()
            .find(session, tab)
            .cloned()
            .ok_or("No connection saved for this terminal")?;
        let info = self
            .lookup(&binding)?
            .ok_or("Saved terminal is unavailable. Close this tab to start another.")?;
        if binding.pty.is_none() {
            self.remember(session, tab, &info.id)?;
        }
        Ok(info)
    }

    fn remove(&self, session: &str, tab: &str) -> Result<(), String> {
        let Some(binding) = self.registry.lock().unwrap().find(session, tab).cloned() else {
            return Ok(());
        };
        if let Some(info) = self.lookup(&binding)? {
            self.server
                .terminal_remove(&info.id)
                .map_err(|_| "Could not confirm that the terminal ended".to_owned())?;
        }
        self.registry.lock().unwrap().change(|bindings| {
            bindings.retain(|binding| binding.session != session || binding.tab != tab);
        })
    }
}

fn opencode_program() -> Option<String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    std::env::split_paths(&path)
        .filter(|p| p.is_absolute())
        .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from))
        .chain(home.map(|home| home.join(".opencode/bin")))
        .map(|dir| dir.join("opencode"))
        .find(|path| path.is_file())?
        .into_os_string()
        .into_string()
        .ok()
}

fn local_service() -> Option<Service> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let instance = opencode_inbox::instance::id();
    if std::env::var("ASYNC_INBOX_INSTANCE_ID").is_ok_and(|requested| requested != instance) {
        return None;
    }
    let explicit = std::env::var_os("ASYNC_INBOX_SERVICE_FILE").filter(|p| !p.is_empty());
    let registration =
        if let Some(task) = instance.strip_prefix("dev.opencode.async-inbox.native.dev.") {
            // A dev build must never discover the owner's local service as a fallback.
            if task.is_empty()
                || !task
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            {
                return None;
            }
            let private = home
                .join(".local/state/async-inbox-dev")
                .join(task)
                .join("opencode/state/opencode/service.json");
            if explicit.as_deref() != Some(private.as_os_str())
                || private.canonicalize().ok()? != private
            {
                return None;
            }
            private
        } else {
            explicit.map(PathBuf::from).unwrap_or_else(|| {
                std::env::var_os("XDG_STATE_HOME")
                    .filter(|p| !p.is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".local/state"))
                    .join("opencode/service.json")
            })
        };
    let raw = fs::read_to_string(&registration).ok()?;
    let path = registration;
    let registration: serde_json::Value = serde_json::from_str(&raw).ok()?;
    registration["url"].as_str()?;
    let endpoint = parse_service_json(&raw)?;
    let mut server = Server::anonymous(&endpoint.base);
    if let Some(password) = &endpoint.password {
        server = server.with_password(password);
    }
    let pid = registration["pid"].as_u64()?;
    let version = registration["version"].as_str().map(str::to_owned);
    let mut scope = blake3::Hasher::new();
    scope.update(path.as_os_str().as_encoded_bytes());
    scope.update(b"\0");
    scope.update(registration["id"].to_string().as_bytes());
    scope.update(b"\0");
    scope.update(format!("{pid}:{}", endpoint.base).as_bytes());
    let journal = path
        .parent()?
        .join("inbox-sidekick")
        .join(instance)
        .join(format!("{}.json", scope.finalize().to_hex()));
    Some(Service {
        server,
        pid,
        version,
        password: endpoint.password,
        registry: Arc::new(Mutex::new(Registry::open(journal).ok()?)),
    })
}

enum Reply {
    Started {
        session: String,
        request: u64,
        result: Result<PersistentPtyInfo, String>,
    },
    Ended {
        session: String,
        request: u64,
        result: Result<(), String>,
    },
    Surface(surface::TerminalReply),
}

pub(crate) struct Terminal {
    pane: surface::TerminalPane,
    knobs: Knobs,
    service: Option<Service>,
    waker: Option<Waker>,
    started: Instant,
    sender: mpsc::Sender<Reply>,
    replies: mpsc::Receiver<Reply>,
    sessions: HashMap<String, Vec<Entry>>,
    next_request: u64,
    view: Option<View>,
    screen_focused: bool,
    window_blurred: bool,
}

impl Default for Terminal {
    fn default() -> Self {
        let (sender, replies) = mpsc::channel();
        let knobs = Knobs::default();
        Self {
            pane: surface::TerminalPane::default(),
            knobs,
            service: None,
            waker: None,
            started: Instant::now(),
            sender,
            replies,
            sessions: HashMap::new(),
            next_request: 0,
            view: None,
            screen_focused: false,
            window_blurred: false,
        }
    }
}

impl Terminal {
    #[cfg(target_os = "macos")]
    pub(crate) fn configure_font(&mut self) {
        let started = Instant::now();
        let metrics = font::prepare(&mut self.knobs, font::Settings::load());
        if std::env::var_os("ASYNC_INBOX_COVERED_TEST").is_some()
            && std::env::var_os("ASYNC_INBOX_FONT_WARMUP_PROBE").is_some()
        {
            eprintln!(
                "inbox-font-warmup {}",
                serde_json::json!({
                    "pid": std::process::id(),
                    "setup_ms": started.elapsed().as_secs_f64() * 1000.,
                    "family": metrics.family,
                    "size_pt": metrics.size,
                    "ascii_pt": metrics.ascii,
                    "cell_2x_pt": metrics.cell_2x,
                    "cyrillic_pt": metrics.cyrillic,
                    "cjk_pt": metrics.cjk,
                    "emoji_pt": metrics.emoji,
                })
            );
        }
    }

    pub(crate) fn configure(&mut self, waker: Waker) {
        self.waker = Some(waker);
        self.service = local_service();
        if let Some(service) = &self.service {
            let bindings = service.registry.lock().unwrap().bindings.clone();
            self.load_bindings(&bindings);
        }
    }

    fn load_bindings(&mut self, bindings: &[Binding]) {
        for binding in bindings {
            if let Some(number) = binding
                .tab
                .strip_prefix("shell-")
                .and_then(|id| id.parse().ok())
            {
                self.next_request = self.next_request.max(number);
            }
            self.next_request += 1;
            self.sessions
                .entry(binding.session.clone())
                .or_default()
                .push(Entry {
                    tab: Tab {
                        id: binding.tab.clone(),
                        title: binding.title.clone(),
                    },
                    request: self.next_request,
                    state: Pty::Saved,
                    closing: false,
                    theme: binding.theme,
                });
        }
    }

    fn request(&self, work: impl FnOnce(Service) -> Reply + Send + 'static) {
        let Some(service) = self.service.clone() else {
            return;
        };
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            if sender.send(work(service)).is_ok()
                && let Some(wake) = waker
            {
                wake();
            }
        });
    }

    fn entry(&self, session: &str, tab: &str) -> Option<&Entry> {
        self.sessions
            .get(session)?
            .iter()
            .find(|entry| entry.tab.id == tab && !entry.closing)
    }

    fn end(&self, session: String, request: u64, tab: String) {
        self.request(move |service| Reply::Ended {
            result: service.remove(&session, &tab),
            session,
            request,
        });
    }
}

fn local_session(s: &State, raw: &str) -> Option<String> {
    let [source, kind, session] = serde_json::from_str::<[String; 3]>(raw).ok()?;
    (source == "local"
        && kind == "session"
        && ((s.demo && s.sidekick_terminal.service.is_none())
            || session
                .strip_prefix("ses_")
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric()))))
    .then_some(session)
}

pub(crate) fn selected_session(s: &State) -> Option<String> {
    let id = if s.show_projects {
        crate::projects::sidekick_session(s)?.0
    } else {
        s.selected_row()?["sessionID"].as_str()?
    };
    local_session(s, id)
}

pub(crate) fn tabs(s: &State, session: &str) -> Vec<Tab> {
    if selected_session(s).as_deref() != Some(session) {
        return Vec::new();
    }
    s.sidekick_terminal
        .sessions
        .get(session)
        .into_iter()
        .flatten()
        .filter(|entry| !entry.closing)
        .map(|entry| Tab {
            id: entry.tab.id.clone(),
            title: entry.tab.title.clone(),
        })
        .collect()
}

pub(crate) fn has_tabs(s: &State, row: &serde_json::Value) -> bool {
    row["sessionID"]
        .as_str()
        .and_then(|raw| local_session(s, raw))
        .and_then(|session| s.sidekick_terminal.sessions.get(&session))
        .is_some_and(|entries| entries.iter().any(|entry| !entry.closing))
}

fn start(s: &mut State, session: &str, tui: bool) -> Option<String> {
    let theme = Appearance::from_dark(surface::ops::terminal_dark(s));
    start_with_theme(s, session, tui, theme)
}

fn start_with_theme(s: &mut State, session: &str, tui: bool, theme: Appearance) -> Option<String> {
    let terminal = &mut s.sidekick_terminal;
    terminal.next_request += 1;
    let request = terminal.next_request;
    let entries = terminal.sessions.entry(session.to_owned()).or_default();
    let (id, title) = if tui {
        if entries.iter().any(|entry| entry.tab.id == TUI_TAB) {
            return None;
        }
        (TUI_TAB.to_owned(), "Terminal".to_owned())
    } else {
        let number = (2..).find(|n| {
            !entries
                .iter()
                .any(|e| e.tab.title == format!("Terminal {n}"))
        })?;
        (format!("shell-{request}"), format!("Terminal {number}"))
    };
    let fixture = s.demo && terminal.service.is_none();
    let state = if fixture || terminal.service.is_some() {
        Pty::Starting
    } else {
        Pty::Failed("Local OpenCode unavailable. Reopen Inbox when its service is running.".into())
    };
    entries.push(Entry {
        tab: Tab {
            id: id.clone(),
            title: title.clone(),
        },
        request,
        state,
        closing: false,
        theme,
    });
    if fixture {
        let workspace = surface::terminal_workspace_key_for_session(s, session);
        let app_dark = s.terminal().painted_dark.replace(Some(theme.dark()));
        let fixture_id = surface::new_terminal_in(s, &workspace, surface::calls::After::Nothing);
        s.terminal().painted_dark.set(app_dark);
        // Upstream fixture IDs are scoped to a workspace; its render cache is not.
        if let Some(pty) = fixture_id {
            let unique = format!("fixture-terminal-{request}");
            if let Some(tab) = surface::terminal_tab_mut(s, &workspace, &pty) {
                tab.id = unique.clone();
            }
            finish_start(s, session, request, Pty::Open(unique));
        } else {
            finish_start(
                s,
                session,
                request,
                Pty::Failed("Terminal fixture unavailable".into()),
            );
        }
        s.sidekick_terminal.pane.focus_claim = Default::default();
    } else {
        let session = session.to_owned();
        let logical_id = id.clone();
        terminal.request(move |service| Reply::Started {
            result: service.create(&session, &logical_id, &title, theme),
            session,
            request,
        });
    }
    Some(id)
}

pub(crate) fn fixture_start(s: &mut State, dark: bool) {
    assert!(s.demo && s.live_server().is_none());
    let session = selected_session(s).expect("fixture terminal session");
    assert!(start_with_theme(s, &session, true, Appearance::from_dark(dark)).is_some());
}

pub(crate) fn show(s: &mut State, session: &str, tab: Option<&str>, focused: bool, tx: &mut Tx) {
    if selected_session(s).as_deref() != Some(session) {
        hide(s);
        return;
    }
    let tab = tab.unwrap_or(TUI_TAB);
    if tab == TUI_TAB && s.sidekick_terminal.entry(session, tab).is_none() {
        start(s, session, true);
    }
    let terminal = &mut s.sidekick_terminal;
    if let Some(entry) = terminal.sessions.get_mut(session).and_then(|entries| {
        entries
            .iter_mut()
            .find(|entry| entry.tab.id == tab && !entry.closing)
    }) && matches!(entry.state, Pty::Saved)
    {
        entry.state = Pty::Starting;
        let request = entry.request;
        let session = session.to_owned();
        let tab = tab.to_owned();
        terminal.request(move |service| Reply::Started {
            result: service.restore(&session, &tab),
            session,
            request,
        });
    }
    let previous = terminal.view.as_ref();
    let same_tab = previous.is_some_and(|v| v.session == session && v.tab == tab);
    let focus_pending =
        focused && (!same_tab || previous.is_some_and(|v| !v.wants_focus || v.focus_pending));
    if !same_tab {
        terminal.pane.pending_paste = None;
    }
    terminal.view = Some(View {
        session: session.into(),
        tab: tab.into(),
        wants_focus: focused,
        focus_pending,
    });
    select_and_focus(s, tx);
}

pub(crate) fn hide(s: &mut State) {
    let terminal = &mut s.sidekick_terminal;
    terminal.view = None;
    terminal.screen_focused = false;
    terminal.pane.focus_claim = Default::default();
    terminal.pane.pending_paste = None;
}

pub(crate) fn add(s: &mut State, session: &str) -> Option<String> {
    if selected_session(s).as_deref() != Some(session) {
        return None;
    }
    start(s, session, false)
}

pub(crate) fn close(s: &mut State, session: &str, tab: &str, tx: &mut Tx) {
    if selected_session(s).as_deref() != Some(session) {
        return;
    }
    let terminal = &mut s.sidekick_terminal;
    let Some(entries) = terminal.sessions.get_mut(session) else {
        return;
    };
    let Some(index) = entries
        .iter()
        .position(|entry| entry.tab.id == tab && !entry.closing)
    else {
        return;
    };
    let entry = &mut entries[index];
    let request = entry.request;
    match &entry.state {
        Pty::Starting => entry.closing = true,
        _ if terminal.service.is_some() => {
            entry.closing = true;
            terminal.end(session.into(), request, tab.into());
        }
        Pty::Open(id) => {
            let id = id.clone();
            entries.remove(index);
            let wk = surface::terminal_workspace_key_for_session(s, session);
            surface::close_terminal_tab(s, &wk, &id, tx);
        }
        Pty::Saved | Pty::Failed(_) => {
            entries.remove(index);
        }
    }
    if visible_view(s).is_some_and(|view| view.tab == tab) {
        hide(s);
    }
    tx.instant();
}

fn visible_view(s: &State) -> Option<&View> {
    let view = s.sidekick_terminal.view.as_ref()?;
    (selected_session(s).as_deref() == Some(view.session.as_str())).then_some(view)
}

fn shown_pty(s: &State) -> Option<&str> {
    let view = visible_view(s)?;
    match &s.sidekick_terminal.entry(&view.session, &view.tab)?.state {
        Pty::Open(id) => Some(id),
        _ => None,
    }
}

fn select_and_focus(s: &mut State, tx: &mut Tx) -> bool {
    let Some(id) = shown_pty(s).map(str::to_owned) else {
        return false;
    };
    let Some(wk) = surface::active_terminal_workspace_key(s) else {
        return false;
    };
    let terminal = &mut s.sidekick_terminal;
    let Some(workspace) = terminal.pane.workspaces.get_mut(&wk) else {
        return false;
    };
    let changed = workspace.active.as_deref() != Some(id.as_str());
    if changed {
        workspace.active = Some(id);
    }
    let Some(view) = &mut terminal.view else {
        return changed;
    };
    if view.focus_pending && tx.window_visible() {
        view.focus_pending = false;
        tx.focus_when_shown(SCREEN_KEY, true);
        return true;
    }
    changed
}

fn finish_start(s: &mut State, session: &str, request: u64, state: Pty) {
    if let Some(entry) = s
        .sidekick_terminal
        .sessions
        .get_mut(session)
        .and_then(|entries| entries.iter_mut().find(|entry| entry.request == request))
    {
        entry.state = state;
    }
}

fn handle_reply(s: &mut State, reply: Reply, tx: &mut Tx) {
    match reply {
        Reply::Started {
            session,
            request,
            result,
        } => {
            let Some(entry) = s
                .sidekick_terminal
                .sessions
                .get(&session)
                .and_then(|entries| entries.iter().find(|entry| entry.request == request))
            else {
                return;
            };
            let closing_tab = entry.closing.then(|| entry.tab.id.clone());
            let theme = entry.theme;
            if let Some(tab) = closing_tab {
                let state = match result {
                    Ok(info) => Pty::Open(info.id),
                    Err(error) => Pty::Failed(error),
                };
                finish_start(s, &session, request, state);
                s.sidekick_terminal.end(session, request, tab);
                return;
            }
            match result {
                Ok(info) => {
                    let id = info.id.clone();
                    let workspace = surface::terminal_workspace_key_for_session(s, &session);
                    let app_dark = s.terminal().painted_dark.replace(Some(theme.dark()));
                    let tab = s
                        .live_server()
                        .cloned()
                        .ok_or_else(|| "Local OpenCode unavailable".to_owned())
                        .and_then(|server| surface::ops::persistent_tab(s, server, info));
                    s.terminal().painted_dark.set(app_dark);
                    let state = match tab {
                        Ok(tab) => {
                            let ws = s.terminal_mut().workspaces.entry(workspace).or_default();
                            ws.directory.clone_from(&tab.cwd);
                            ws.tabs.push(tab);
                            Pty::Open(id)
                        }
                        Err(error) => Pty::Failed(error),
                    };
                    finish_start(s, &session, request, state);
                }
                Err(error) => finish_start(s, &session, request, Pty::Failed(error)),
            }
        }
        Reply::Ended {
            session,
            request,
            result,
        } => {
            let Some(entries) = s.sidekick_terminal.sessions.get_mut(&session) else {
                return;
            };
            let Some(index) = entries.iter().position(|entry| entry.request == request) else {
                return;
            };
            if let Err(error) = result {
                entries[index].closing = false;
                s.notice = error;
            } else if let Pty::Open(id) = entries.remove(index).state {
                surface::apply_pty_event(
                    s,
                    "persistent-pty.removed",
                    &serde_json::json!({ "ptyID": id }),
                );
            }
        }
        Reply::Surface(reply) => surface::apply_reply(s, reply, tx),
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    while let Ok(reply) = s.sidekick_terminal.replies.try_recv() {
        handle_reply(s, reply, tx);
        changed = true;
    }
    changed |= select_and_focus(s, tx);
    let focused = tx.window_visible() && shown_pty(s).is_some() && tx.focused() == Some(SCREEN_KEY);
    changed |= s.sidekick_terminal.screen_focused != focused;
    s.sidekick_terminal.screen_focused = focused;
    // The shared poller normally rethemes every emulator at once. These tabs
    // are already themed at attachment; only the shown tab can need reattachment.
    let dark = visible_view(s)
        .and_then(|view| s.sidekick_terminal.entry(&view.session, &view.tab))
        .is_none_or(|entry| entry.theme.dark());
    let app_dark = s.terminal().painted_dark.replace(Some(dark));
    s.terminal_mut().last_theme = Some(surface::PaintedTheme {
        dark,
        theme: opencode_ui::themes::active(),
        generation: opencode_ui::themes::generation(),
    });
    let polled = surface::poll_panel(s, tx);
    s.terminal().painted_dark.set(app_dark);
    changed | polled
}

pub(crate) fn shutdown(s: &mut State, tx: &mut Tx) {
    // Let an ordinary quit admit an in-flight close or record a just-created PTY
    // ID. A slow or unreachable service must not hold up the app: launch intent
    // is already journaled before the request can create a server-side process.
    let deadline = Instant::now() + Duration::from_millis(500);
    while s
        .sidekick_terminal
        .sessions
        .values()
        .flatten()
        .any(|entry| entry.closing || matches!(entry.state, Pty::Starting))
    {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let Ok(reply) = s.sidekick_terminal.replies.recv_timeout(remaining) else {
            break;
        };
        handle_reply(s, reply, tx);
    }
}

pub(crate) fn pane(s: &State, cx: &mut Cx<State>, size: (f32, f32)) -> El {
    let palette = opencode_ui::palette::pal(cx.system_dark());
    s.terminal().painted_dark.set(Some(palette.dark));
    let notice = |message: &str, tone| {
        col()
            .w_full()
            .h_full()
            .center()
            .padding(16.)
            .fill(g::paint(g::BASE))
            .child(
                col()
                    .w_full()
                    .max_w(352.)
                    .padding(14.)
                    .radius(4.)
                    .fill(g::paint(g::PANEL))
                    .border(0.5, g::paint(g::HAIR))
                    .child(
                        text(message)
                            .font(rune::TextStyle::new(14., 500.).lh(19.))
                            .color(g::paint(tone))
                            .wrap_anywhere()
                            .max_lines(4)
                            .help_when_truncated(message),
                    ),
            )
    };
    let Some(view) = visible_view(s) else {
        return notice("No terminal for this session", g::SECONDARY);
    };
    let Some(entry) = s.sidekick_terminal.entry(&view.session, &view.tab) else {
        return notice("No terminal for this session", g::SECONDARY);
    };
    let id = match &entry.state {
        Pty::Saved | Pty::Starting => return notice("Connecting terminal…", g::TITLE),
        Pty::Failed(error) => return notice(error, g::DANGER),
        Pty::Open(id) => id,
    };
    let wk = surface::terminal_workspace_key_for_session(s, &view.session);
    let Some(tab) = s
        .terminal()
        .workspaces
        .get(&wk)
        .and_then(|ws| ws.tabs.iter().find(|tab| &tab.id == id))
    else {
        return notice(
            "Terminal ended. Close this tab to start another.",
            g::SECONDARY,
        );
    };
    let terminal_palette = opencode_ui::palette::pal(entry.theme.dark());
    let failed = matches!(tab.mount, surface::mount::Mount::Failed { .. });
    surface::grid::render_terminal_pane(
        s,
        if failed { &palette } else { &terminal_palette },
        &wk,
        Some(id),
        size,
        cx.env().scale,
        s.sidekick_terminal.screen_focused,
        true,
    )
    .fill(terminal_palette.bg_base)
}

pub(crate) fn dialogs(s: &State, cx: &Cx<State>) -> Vec<El> {
    let palette = opencode_ui::palette::pal(cx.system_dark());
    // The main view also calls this while the terminal is hidden.
    s.terminal().painted_dark.set(Some(palette.dark));
    if shown_pty(s).is_none() {
        return Vec::new();
    }
    // Colour the host's preview without changing the terminal's launch palette
    // or the shared kit's cached control styles.
    let preview = opencode_ui::palette::Pal {
        layer1: g::paint(g::PANEL),
        layer2: g::paint(g::BASE),
        text: g::paint(g::TITLE),
        muted: g::paint(g::SECONDARY),
        border_muted: g::paint(g::HAIR),
        ..*palette
    };
    surface::paste::dialog(s, &preview, cx)
}

pub(crate) fn ime(s: &mut State, ime: &rune::Ime, tx: &mut Tx) -> bool {
    tx.focused() == Some(SCREEN_KEY) && surface::ime_terminal(s, ime)
}

pub(crate) fn window_focus(s: &mut State, focused: bool) {
    s.sidekick_terminal.window_blurred = !focused;
}

impl AppEnv for State {
    fn clock(&self) -> f64 {
        self.sidekick_terminal.started.elapsed().as_secs_f64()
    }

    fn active_session_id(&self) -> Option<&str> {
        visible_view(self).map(|view| view.session.as_str())
    }

    fn waker(&self) -> Option<Waker> {
        self.sidekick_terminal.waker.clone()
    }
}
impl AppFeedback for State {}
impl AppOverlays for State {}

impl surface::TerminalSurfaceHost for State {
    fn terminal(&self) -> &surface::TerminalPane {
        &self.sidekick_terminal.pane
    }

    fn terminal_mut(&mut self) -> &mut surface::TerminalPane {
        &mut self.sidekick_terminal.pane
    }

    fn session_directory(&self, session: &str) -> Option<&str> {
        let wk = surface::terminal_workspace_key_for_session(self, session);
        self.terminal()
            .workspaces
            .get(&wk)
            .map(|workspace| workspace.directory.as_str())
    }

    fn live_server(&self) -> Option<&Server> {
        self.sidekick_terminal.service.as_ref().map(|s| &s.server)
    }

    fn knobs(&self) -> &Knobs {
        &self.sidekick_terminal.knobs
    }

    fn keeping_keyboard(&mut self, open: &mut dyn FnMut(&mut dyn surface::TerminalSurfaceHost)) {
        open(self);
    }

    fn is_window_blurred(&self) -> bool {
        self.sidekick_terminal.window_blurred
    }

    fn terminal_dark_default(&self) -> bool {
        crate::graphite::is_dark()
    }

    fn is_side_focused(&self) -> bool {
        self.sidekick_terminal.screen_focused
    }

    fn focused_pane_shown_tab(&self) -> Option<String> {
        shown_pty(self).map(surface::panel_key)
    }

    fn side_tab_visible(&self, key: &str) -> bool {
        self.focused_pane_shown_tab().as_deref() == Some(key)
    }

    fn read_clipboard_for_paste(&mut self, workspace: String, tab: String, tx: &mut Tx) {
        surface::input::read_clipboard_into_terminal::<Self>(workspace, tab, tx);
    }

    fn spawn_job(&mut self, job: surface::TerminalJob) {
        self.sidekick_terminal
            .request(move |service| Reply::Surface(surface::execute_job(&service.server, job)));
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "sidekick_terminal/cyrillic_tests.rs"]
mod cyrillic_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_notice_tracks_window_appearance() {
        fn view(state: &State, cx: &mut Cx<State>) -> El {
            g::use_system_appearance(cx.system_dark());
            pane(state, cx, (520., 320.)).key("notice")
        }

        for dark in [true, false] {
            let mut runtime =
                rune::Runtime::new(State::default(), view, (520., 320.), rune::Env::default());
            runtime.set_system_dark(dark);
            let frame = runtime.frame_snapshot(0.0);
            let base = g::paint(g::BASE);
            let secondary = g::paint(g::SECONDARY);
            assert!(frame.snapshot.commands.iter().any(|cmd| {
                matches!(cmd, rune::PaintCommand::Fill { key: Some(key), color, .. }
                    if key.as_ref() == "notice" && *color == base)
            }));
            assert!(frame.snapshot.commands.iter().any(|cmd| {
                matches!(cmd, rune::PaintCommand::Text(run)
                    if run.display.as_ref() == "No terminal for this session" && run.color == secondary)
            }));
        }
    }

    #[test]
    fn terminal_paste_preview_tracks_window_appearance() {
        fn view(state: &State, cx: &mut Cx<State>) -> El {
            g::use_system_appearance(cx.system_dark());
            col().w_full().h_full().children(dialogs(state, cx))
        }

        for dark in [true, false] {
            let mut state = State::default();
            let scene = if dark {
                "terminal-light-in-dark"
            } else {
                "terminal-dark-in-light"
            };
            crate::ui::fixture_sidekick(&mut state, scene);
            let pty = shown_pty(&state).unwrap().to_owned();
            let ws = surface::active_terminal_workspace_key(&state).unwrap();
            surface::paste_into_terminal(
                &mut state,
                &ws,
                &pty,
                "first line\nsecond line".into(),
                &mut Tx::default(),
            );
            let mut runtime = rune::Runtime::new(state, view, (520., 320.), rune::Env::default());
            runtime.set_system_dark(dark);
            let frame = runtime.frame_snapshot(0.0);
            let base = g::paint(g::BASE);
            let title = g::paint(g::TITLE);
            assert!(frame.snapshot.commands.iter().any(|cmd| {
                matches!(cmd, rune::PaintCommand::Fill { key: Some(key), color, .. }
                    if key.as_ref() == "terminal-paste-preview" && *color == base)
            }));
            assert!(frame.snapshot.commands.iter().any(|cmd| {
                matches!(cmd, rune::PaintCommand::Text(run)
                    if run.display.as_ref() == "first line" && run.color == title)
            }));
        }
    }

    #[test]
    fn terminal_appearance_change_writes_no_input_and_new_tabs_use_the_new_theme() {
        fn view(state: &State, cx: &mut Cx<State>) -> El {
            pane(state, cx, (520., 320.)).key("sidekick-terminal-body")
        }

        let mut state = State::default();
        crate::ui::fixture_sidekick(&mut state, "terminal-dark-in-light");
        let session = selected_session(&state).unwrap();
        let tui = shown_pty(&state).unwrap().to_owned();
        let fixture_workspace = surface::active_terminal_workspace_key(&state).unwrap();
        let stream = state.terminal().workspaces[&fixture_workspace].tabs[0]
            .backend
            .fixture_stream()
            .unwrap()
            .clone();
        // Exercise the same poll path as a service-owned PTY, with the input
        // captured in memory rather than sent to a local OpenCode process.
        let directory = tempfile::tempdir().unwrap();
        state.sidekick_terminal.service = Some(Service {
            server: Server::anonymous("http://127.0.0.1:1"),
            pid: 0,
            version: None,
            password: None,
            registry: Arc::new(Mutex::new(
                Registry::open(directory.path().join("private/registry.json")).unwrap(),
            )),
        });
        // The fixture uses synthetic session IDs elsewhere in the UI.
        let row = state
            .rows
            .iter_mut()
            .find(|row| row["id"] == "verify")
            .unwrap();
        row["sessionID"] = serde_json::json!(r#"["local","session","ses_theme"]"#);
        let live_session = "ses_theme";
        let entries = state.sidekick_terminal.sessions.remove(&session).unwrap();
        state
            .sidekick_terminal
            .sessions
            .insert(live_session.into(), entries);
        state.sidekick_terminal.view.as_mut().unwrap().session = live_session.into();
        let workspace = surface::active_terminal_workspace_key(&state).unwrap();
        let ws = state
            .terminal_mut()
            .workspaces
            .remove(&fixture_workspace)
            .unwrap();
        state
            .terminal_mut()
            .workspaces
            .insert(workspace.clone(), ws);
        let mut runtime = rune::Runtime::new(state, view, (520., 320.), rune::Env::default());
        let mut clock = 0.0;
        for dark in [true, false] {
            runtime.set_system_dark(dark);
            let frame = runtime.frame_snapshot(clock);
            let background = opencode_ui::palette::pal(true).bg_base;
            assert!(frame.snapshot.commands.iter().any(|cmd| {
                matches!(cmd, rune::PaintCommand::Fill { key: Some(key), color, .. }
                    if key.as_ref() == "sidekick-terminal-body" && *color == background)
            }));
            runtime.update(|state, tx| {
                let tab = &state.terminal().workspaces[&workspace].tabs[0];
                // Ask the emulator to report even implicit colour-scheme updates.
                // This feeds the program's output, not terminal input.
                let mode = b"\x1b[?2031h";
                let before = tab.session.snapshot().written;
                stream.feed(mode);
                let deadline = Instant::now() + Duration::from_secs(2);
                while tab.session.snapshot().written < before + mode.len() as u64 {
                    assert!(Instant::now() < deadline, "terminal did not read the mode");
                    std::thread::sleep(Duration::from_millis(1));
                }
                poll(state, tx);
                // Enqueue a known write as a worker barrier, then count only
                // the bytes sent before it by the appearance change.
                state.terminal().workspaces[&workspace].tabs[0]
                    .session
                    .write_bytes(b"test barrier".to_vec());
            });
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut input = Vec::new();
            while !input.ends_with(b"test barrier") {
                assert!(
                    Instant::now() < deadline,
                    "terminal worker did not reach the barrier"
                );
                input.extend(stream.take_written());
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(input, b"test barrier");
            clock += 0.1;
        }
        runtime.update(|state, tx| {
            assert_eq!(shown_pty(state), Some(tui.as_str()));
            state.sidekick_terminal.service = None;
            let ws = state.terminal_mut().workspaces.remove(&workspace).unwrap();
            let workspace = surface::active_terminal_workspace_key(state).unwrap();
            state
                .terminal_mut()
                .workspaces
                .insert(workspace.clone(), ws);
            let shell = add(state, live_session).unwrap();
            show(state, live_session, Some(&shell), true, tx);
            let shell = state.sidekick_terminal.entry(live_session, &shell).unwrap();
            assert!(!shell.theme.dark());
            let Pty::Open(id) = &shell.state else {
                panic!("missing new shell")
            };
            let ws = &state.terminal().workspaces[&workspace];
            let tab = ws.tabs.iter().find(|tab| &tab.id == id).unwrap();
            let light = surface::theme_from_pal(&opencode_ui::palette::pal(false));
            assert_eq!(tab.session.snapshot().bg, light.bg);
            close(state, live_session, TUI_TAB, tx);
            show(state, live_session, None, true, tx);
            assert!(!state
                .sidekick_terminal
                .entry(live_session, TUI_TAB)
                .unwrap()
                .theme
                .dark());
        });
    }

    #[test]
    fn terminal_ownership_survives_app_restart_without_exposing_other_sessions() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("private/owned.json");
        let mut registry = Registry::open(path.clone()).unwrap();
        registry
            .change(|bindings| {
                bindings.push(Binding {
                    session: "ses_A".into(),
                    tab: TUI_TAB.into(),
                    title: "Terminal".into(),
                    marker: "Inbox Terminal marker".into(),
                    pty: Some("pty_persistent_A".into()),
                    theme: Appearance::Light,
                })
            })
            .unwrap();
        let reopened = Registry::open(path.clone()).unwrap();
        assert_eq!(
            reopened.find("ses_A", TUI_TAB).unwrap().pty.as_deref(),
            Some("pty_persistent_A")
        );
        assert!(reopened.find("ses_B", TUI_TAB).is_none());
        let mut terminal = Terminal::default();
        terminal.load_bindings(&reopened.bindings);
        assert!(!terminal.entry("ses_A", TUI_TAB).unwrap().theme.dark());

        // Simulate the registry written by a build predating the theme field.
        let mut legacy: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        legacy[0].as_object_mut().unwrap().remove("theme");
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let reopened = Registry::open(path).unwrap();
        let mut terminal = Terminal::default();
        terminal.load_bindings(&reopened.bindings);
        assert!(terminal.entry("ses_A", TUI_TAB).unwrap().theme.dark());
    }

    #[test]
    fn terminal_requires_a_local_session_identity() {
        let state = State::default();
        assert_eq!(
            local_session(&state, r#"["local","session","ses_A"]"#).as_deref(),
            Some("ses_A")
        );
        assert!(local_session(&state, r#"["ssh:example-host","session","ses_A"]"#).is_none());
        assert!(local_session(&state, r#"["local","message","ses_A"]"#).is_none());
        assert!(local_session(&state, r#"["local","session","ses_A/.."]"#).is_none());
    }
}
