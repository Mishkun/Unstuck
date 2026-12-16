//! Direct session follow-ups. Drafts never become synthetic inbox messages.
use super::*;
use crate::cards::{
    self,
    composer::{byte_count, shell, LIMIT, MAX_BYTES, MAX_FILES},
};
use crate::graphite::{OFF, ON_PRIMARY, PRIMARY, TITLE};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rune::{row, text_input, ClipboardContent, Color, Cx, DropFeedback, DropInfo, TextEdit, Tx};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Actions {
    drafts: HashMap<(String, String), Draft>,
}

struct Draft {
    text: TextEdit,
    request_id: String,
    pending: Option<Submission>,
    attempted: bool,
    unknown: bool,
    message: Option<String>,
    images: Vec<Value>,
    importing: Option<u64>,
}

struct Submission {
    rpc: u64,
    text: TextEdit,
    images: Vec<Value>,
}

impl Draft {
    fn busy(&self) -> bool {
        self.pending.is_some() || self.importing.is_some() || self.unknown
    }

    fn begin_send(&mut self, rpc: u64) {
        self.pending = Some(Submission {
            rpc,
            text: std::mem::take(&mut self.text),
            images: std::mem::take(&mut self.images),
        });
        self.attempted = true;
        self.message = Some("Sending…".into());
    }
}

impl Default for Draft {
    fn default() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            text: TextEdit::default(),
            request_id: format!(
                "rune:followup:{}:{}:{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ),
            pending: None,
            attempted: false,
            unknown: false,
            message: None,
            images: vec![],
            importing: None,
        }
    }
}

fn current_captain_detail(p: &Projects) -> Option<&Detail> {
    if p.detail_error.is_some() || p.detail_request.is_some() || p.refresh_after_mutation {
        return None;
    }
    p.detail
        .as_ref()
        .filter(|detail| !detail.preview && !detail.provisional)
}

pub(super) fn captain_recipient(p: &Projects) -> Option<&Session> {
    let detail = current_captain_detail(p)?;
    let id = detail.captain_id()?;
    detail.sessions.iter().find(|session| session.id == id)
}

pub(super) fn captain_check_pending(p: &Projects) -> bool {
    p.detail_request.is_some() || p.refresh_after_mutation && p.list_request.is_some()
}

pub(super) fn captain_notice(p: &Projects) -> &str {
    if captain_check_pending(p) {
        return "Checking the project’s Stream…";
    }
    match current_captain_detail(p).map(|detail| &detail.captain) {
        Some(Captain::Unavailable {
            reason: Some(reason),
        }) => reason,
        Some(Captain::None) => "This project has no linked Stream.",
        Some(Captain::Ambiguous) => {
            "More than one Stream is linked. Choose a session to write directly."
        }
        _ => "Couldn’t verify Stream. Refresh Projects to check again.",
    }
}

pub(super) fn stream_notice(p: &Projects) -> String {
    match captain_notice(p) {
        "The captain’s session host could not be verified." => {
            "Couldn’t verify the Stream session’s host. Refresh Projects to check again.".into()
        }
        reason => g::system_copy(reason),
    }
}

fn followup_recipient(p: &Projects) -> Option<&Session> {
    match p.tab {
        Tab::Sessions => keyboard::recipient(p),
        Tab::Tasks => captain_recipient(p),
    }
}

fn target(s: &State) -> Option<(String, String)> {
    let p = &s.projects;
    let path = p.selected.as_ref()?;
    let project = p.list.iter().find(|project| &project.path == path)?;
    if !s.show_projects || project.work_state(s.now().timestamp_millis()) != work::WorkState::Active
    {
        return None;
    }
    let session = followup_recipient(p)?;
    // The bridge supports remote captain follow-ups, but not arbitrary remote recipients.
    if p.tab == Tab::Sessions
        && !keyboard::local_session(session)
        && !session.id.starts_with("demo:")
    {
        return None;
    }
    Some((path.clone(), session.id.clone()))
}

pub(super) fn composer_available(s: &State) -> bool {
    target(s).is_some()
}

pub fn followup_unsaved(s: &State) -> bool {
    s.projects.session_actions.drafts.values().any(|d| {
        !d.text.text.is_empty()
            || !d.images.is_empty()
            || d.importing.is_some()
            || d.pending.is_some()
            || d.unknown
    })
}

pub(super) fn clear_editor_focus(p: &mut Projects) {
    // A hidden editor can leave its TextEdit focused. Reusing the draft
    // must not take focus from the newly selected session row.
    for draft in p.session_actions.drafts.values_mut() {
        draft.text.focused = false;
        if let Some(submission) = &mut draft.pending {
            submission.text.focused = false;
        }
    }
}

fn field_key(tab: Tab, id: &str) -> String {
    match tab {
        Tab::Tasks => format!("project-captain-followup-{id}"),
        Tab::Sessions => format!("project-followup-{id}"),
    }
}

pub(super) fn compose(s: &mut State, id: String, tx: &mut Tx) {
    let Some(path) = s.projects.selected.clone() else {
        return;
    };
    s.projects
        .session_actions
        .drafts
        .entry((path, id.clone()))
        .or_default();
    tx.instant();
    let field = field_key(s.projects.tab, &id);
    tx.focus_when_shown(field.clone(), true);
    tx.scroll_into_view(field);
}

pub fn send_followup(s: &mut State) -> bool {
    if !s.projects.reader {
        return false;
    }
    let Some(key) = target(s) else { return false };
    let d = s
        .projects
        .session_actions
        .drafts
        .entry(key.clone())
        .or_default();
    if d.busy() || (d.text.text.trim().is_empty() && d.images.is_empty()) {
        return true;
    }
    if s.demo {
        s.notice = "Preview · follow-ups are not sent.".into();
        return true;
    }
    let mut payload =
        json!({"path":key.0,"sessionID":key.1,"text":d.text.text,"requestID":d.request_id});
    if s.projects.tab == Tab::Tasks {
        payload["intent"] = json!("captain");
    }
    if !d.images.is_empty() {
        payload["images"] = json!(d.images);
    }
    let pending = s.request("projects.followup", payload);
    let d = s.projects.session_actions.drafts.get_mut(&key).unwrap();
    if let Some(rpc) = pending {
        d.begin_send(rpc);
    } else {
        d.message = Some("Offline. Connect the bridge, then send again.".into());
    }
    true
}

pub fn receive_followup(s: &mut State, id: u64, result: Result<Value, String>, unknown: bool) {
    let Some(d) = s.projects.session_actions.drafts.values_mut().find(|d| {
        d.pending
            .as_ref()
            .is_some_and(|submission| submission.rpc == id)
    }) else {
        return;
    };
    let submission = d.pending.take().unwrap();
    if result
        .as_ref()
        .is_ok_and(|value| value["status"] == "admitted")
    {
        *d = Draft::default();
        d.message = Some(format!(
            "Delivered · {}",
            chrono::Local::now().format("%H:%M")
        ));
        return;
    }
    d.text = submission.text;
    d.images = submission.images;
    match result {
        Ok(_) => {
            d.unknown = true;
            d.message = Some(
                "Delivery outcome unknown. Open the session to check before sending anything else."
                    .into(),
            );
        }
        Err(e) => {
            let e = g::system_copy(&e);
            d.unknown = unknown;
            d.message = Some(if unknown {
                format!(
                    "Delivery outcome unknown: {e}. Open the session to check. This draft will not be resent."
                )
            } else {
                format!("Not sent: {e}. Send again to retry the same request.")
            });
        }
    }
}

pub(super) fn composer(s: &State, cx: &Cx<State>) -> El {
    let Some(key) = target(s) else { return col() };
    let session = followup_recipient(&s.projects).unwrap();
    let main = s
        .projects
        .detail
        .as_ref()
        .and_then(|d| d.main_session_id.as_ref())
        == Some(&key.1);
    let name = session.display_name();
    let stream = g::system_copy("Captain");
    let to = if s.projects.tab == Tab::Tasks {
        let title = name
            .strip_prefix("Stream:")
            .or_else(|| name.strip_prefix("Stream ·"))
            .or_else(|| name.strip_prefix("Captain ·"))
            .unwrap_or(&name)
            .trim();
        if title.is_empty() || matches!(title, "Stream" | "Captain") {
            stream
        } else {
            format!("{stream} · {title}")
        }
    } else if main {
        format!("Main · {name}")
    } else {
        name.clone()
    };
    let host = crate::ui::session_host::label(&session.id);
    let empty = Draft::default();
    let d = s
        .projects
        .session_actions
        .drafts
        .get(&key)
        .unwrap_or(&empty);
    let blocked = d.busy();
    let edit_key = key.clone();
    let submit_key = key.clone();
    let change_key = key.clone();
    let field = text_input(&d.text, TextStyle::new(14., 400.).lh(22.))
        .key(field_key(s.projects.tab, &key.1))
        .no_focus_ring()
        .label("Session follow-up draft")
        .placeholder(
            if s.projects.tab == Tab::Tasks {
                "Follow up to Stream…"
            } else {
                "Follow up, or drop and paste images here"
            },
            paint(OFF),
        )
        .w_full()
        .wrap()
        .color(paint(TITLE))
        .caret_color(paint(ACCENT))
        .read_only(blocked)
        .on_input_paste(paste)
        .on_input_key(|s: &mut State, event, tx| {
            if event.key == rune::Key::Escape && event.mods == rune::Mods::default() {
                s.editing = false;
                keyboard::focus_reader(s, tx);
                true
            } else {
                false
            }
        })
        .on_focus_change(|s: &mut State, focused, _| {
            s.editing = focused;
            if focused {
                s.projects.reader = true;
            }
        })
        .on_edit(move |s: &mut State| {
            &mut s
                .projects
                .session_actions
                .drafts
                .entry(edit_key.clone())
                .or_default()
                .text
        })
        .on_input_change(move |s: &mut State, _| {
            changed(
                s.projects
                    .session_actions
                    .drafts
                    .entry(change_key.clone())
                    .or_default(),
            );
        })
        .on_submit(move |s: &mut State, _| {
            let d = s
                .projects
                .session_actions
                .drafts
                .entry(submit_key.clone())
                .or_default();
            if !d.busy() {
                d.text.insert("\n");
                changed(d);
            }
        });
    let mut content = col().w_full().child(field);
    for (index, image) in d.images.iter().enumerate() {
        let remove_key = key.clone();
        content = content.child(
            row()
                .h(28.)
                .gap(8.)
                .center_y()
                .child(
                    text(image["name"].as_str().unwrap_or("Image"))
                        .font(TextStyle::new(12.5, 400.))
                        .color(paint(SECONDARY))
                        .grow(1.)
                        .min_w(0.)
                        .truncate(),
                )
                .child(
                    crate::ui::icon_control_tx(
                        &format!("project-image-remove-{index}"),
                        "Remove image",
                        "M4 4 12 12M12 4 4 12",
                        false,
                        !blocked,
                        move |s: &mut State, _| {
                            if let Some(d) = s.projects.session_actions.drafts.get_mut(&remove_key)
                            {
                                if index < d.images.len() {
                                    d.images.remove(index);
                                    changed(d);
                                }
                            }
                        },
                    )
                    .radius(4.),
                ),
        );
    }
    // Keep the viewport's measurement while pending without showing submitted content.
    if let Some(submission) = &d.pending {
        content = col()
            .w_full()
            .equal_columns(1)
            .child(
                text(&submission.text.text)
                    .font(TextStyle::new(14., 400.).lh(22.))
                    .wrap()
                    .min_h(22.)
                    .pb(28. * submission.images.len() as f32)
                    .a11y_hidden()
                    .opacity(0.)
                    .grid_cell(0),
            )
            .child(content.grid_cell(0));
    }
    let mut feedback = row()
        .min_w(0.)
        .grow(1.)
        .h_full()
        .center_y()
        .justify_end()
        .gap(6.);
    if let Some(message) = &d.message {
        feedback = feedback.child(
            text(message)
                .key("project-followup-delivery")
                .font(TextStyle::new(12., 450.).lh(18.))
                .color(paint(if d.unknown { g::SIGNAL } else { SECONDARY }))
                .shrink()
                .min_w(0.)
                .truncate()
                .help_when_truncated(message)
                .role("status"),
        );
    }
    if d.unknown {
        let reset_key = key.clone();
        feedback = feedback.child(
            button("project-followup-reset", "Checked session", false)
                .label("Checked session · clear and start new")
                .help("Checked session · clear and start new")
                .on_press(move |s: &mut State| {
                    s.projects
                        .session_actions
                        .drafts
                        .insert(reset_key.clone(), Draft::default());
                }),
        );
    }
    let width = cx.window_size().0;
    let pane = crate::ui::reader_width(s, width, width < 740.);
    let recipient = row()
        .center_y()
        .gap(6.)
        .shrink()
        .max_w(pane * 0.56)
        .min_w(0.)
        .child(g::caption("TO", g::META))
        .child(g::caption(&host, g::SECONDARY).key("project-followup-host"))
        .child(crate::ui::session_mosaic(&session.id, &name))
        .child(
            text(&to)
                .key("project-followup-recipient")
                .label(&to)
                .help(format!("{to} · {host}"))
                .font(TextStyle::new(13., 530.).lh(18.))
                .color(paint(TITLE))
                .shrink()
                .min_w(0.)
                .truncate(),
        );
    let disabled = blocked || (d.text.text.trim().is_empty() && d.images.is_empty());
    // Keep unavailable tools focusable. If Rune moves focus to the previous
    // session row while sending/importing, that would change the recipient.
    let mut send = cards::primary_button(
        cards::button_style(
            "Send",
            cards::send_face("Send", if disabled { OFF } else { ON_PRIMARY }, true),
        ),
        !disabled,
    )
    .key("project-followup-send")
    .radius(4.)
    .frame_motion(rune::Anim::INSTANT)
    .aria_disabled(disabled);
    if !disabled {
        let fill = paint(PRIMARY);
        send = send
            .hover_fill(fill.mix(Color::BLACK, 0.1))
            .press_fill(fill.mix(Color::BLACK, 0.18))
            .on_press(|s: &mut State| {
                s.projects.reader = true;
                send_followup(s);
            });
    }
    shell(
        "project-followup-shell",
        s.editing && d.text.focused && !blocked,
        s.focus_motion_active(),
        12.,
        10.,
        cx,
    )
        .gap(4.)
        .drop_feedback(|s: &State, info: &DropInfo| {
            let available =
                target(s).is_some_and(|key| {
                    s.projects.session_actions.drafts.get(&key).is_none_or(|d| {
                        !d.busy() && d.images.len() + info.paths().len() <= MAX_FILES
                    })
                });
            if available {
                DropFeedback::copy()
            } else {
                DropFeedback::none()
            }
        })
        .on_drop_files(|s: &mut State, paths, _| import(s, paths.to_vec()))
        .child(
            col()
                .key("project-followup-viewport")
                .w_full()
                .min_w(0.)
                .min_h(44.)
                .max_h(132.)
                .scroll(rune::ScrollSpec::default())
                .child(content),
        )
        .child(
            row()
                .w_full()
                .h(32.)
                .center_y()
                .gap(6.)
                .child(cards::attachment_control(
                    "project-followup-attach",
                    None,
                    d.images.len(),
                    blocked,
                    attach_images,
                ))
                .child(recipient)
                .child(feedback)
                .child(send),
        )
}

fn changed(d: &mut Draft) {
    if d.attempted && d.pending.is_none() && !d.unknown {
        d.request_id = Draft::default().request_id;
        d.attempted = false;
        d.message = None;
    }
}

fn attach_images(s: &mut State) {
    if s.demo {
        s.notice = "Preview · images are not imported.".into();
        return;
    }
    let Some(paths) = opencode_inbox::image_picker::pick() else {
        return;
    };
    import(s, paths.into_iter().map(PathBuf::from).collect());
}

fn import(s: &mut State, paths: Vec<PathBuf>) {
    let Some(key) = target(s) else { return };
    if s.demo || paths.is_empty() {
        return;
    }
    let d = s
        .projects
        .session_actions
        .drafts
        .entry(key.clone())
        .or_default();
    if d.busy() {
        return;
    }
    if d.images.len() + paths.len() > MAX_FILES {
        d.message = Some(LIMIT.into());
        return;
    }
    let payload = json!({"paths":paths,"images":d.images});
    let pending = s.request("projects.images.import", payload);
    let d = s.projects.session_actions.drafts.get_mut(&key).unwrap();
    d.importing = pending;
    if pending.is_none() {
        d.message = Some("Offline. Connect the bridge to attach images.".into());
    }
}

fn paste(s: &mut State, content: &ClipboardContent, _: &mut Tx) -> bool {
    if !content.files().is_empty() {
        import(s, content.files().to_vec());
        return true;
    }
    let Some(image) = content.image().filter(|_| content.text().is_empty()) else {
        return false;
    };
    let Some(key) = target(s) else { return false };
    if s.demo {
        return true;
    }
    let d = s.projects.session_actions.drafts.entry(key).or_default();
    if !d.busy() {
        if d.images.len() >= MAX_FILES
            || image.png().len() + d.images.iter().map(byte_count).sum::<usize>() > MAX_BYTES
        {
            d.message = Some(LIMIT.into());
        } else {
            changed(d);
            d.images.push(json!({
                "name":format!("Pasted image {}.png", Local::now().format("%H.%M")),
                "mime":"image/png",
                "data":STANDARD.encode(image.png()),
            }));
        }
    }
    true
}

pub fn pane_paste(s: &mut State, content: &ClipboardContent, tx: &mut Tx) {
    if s.show_projects
        && !showing_preview(s)
        && (tx.focus_within("project-followup-shell")
            || tx
                .focused()
                .is_some_and(|key| key.starts_with("project-session-")))
    {
        paste(s, content, tx);
    }
}

pub(super) fn fixture_draft(s: &mut State, value: &str) {
    if let Some(key) = target(s) {
        s.projects
            .session_actions
            .drafts
            .entry(key)
            .or_default()
            .text
            .insert(value);
    }
}

pub fn receive_images(s: &mut State, id: u64, result: Result<Value, String>) {
    let Some(d) = s
        .projects
        .session_actions
        .drafts
        .values_mut()
        .find(|d| d.importing == Some(id))
    else {
        return;
    };
    d.importing = None;
    match result {
        Ok(v) => {
            if let Some(images) = v["images"].as_array() {
                d.images = images.clone();
                changed(d);
            } else {
                d.message = Some("Image import returned an invalid response.".into());
            }
        }
        Err(e) => d.message = Some(format!("Could not attach images: {}", g::system_copy(&e))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        let mut s = State::default();
        fixture_sessions(&mut s);
        s.show_projects = true;
        s.projects.selected_session = Some("demo:ses_builder".into());
        s
    }

    #[test]
    fn followup_composer_uses_the_shared_paperclip_and_no_idle_hint() {
        let s = state();
        let mut ui = rune::Runtime::new(s, crate::ui::view, (1080., 760.), rune::Env::default());
        ui.frame(0.);
        let elements = ui.elements();
        let attach = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("project-followup-attach"))
            .expect("shared attachment control");
        assert!(attach
            .label
            .as_deref()
            .is_some_and(|label| label.starts_with("Attach images")));
        assert!(!elements
            .iter()
            .any(|e| e.text.as_deref() == Some("Attach images")));
        assert!(!elements
            .iter()
            .any(|e| e.text.as_deref() == Some("Enter adds a line. Send explicitly when ready.")));
    }

    #[test]
    fn drafts_are_isolated_and_survive_navigation() {
        let mut s = state();
        let a = target(&s).unwrap();
        s.projects
            .session_actions
            .drafts
            .entry(a.clone())
            .or_default()
            .text
            .insert("first");
        s.projects.selected_session = Some("demo:ses_review".into());
        let b = target(&s).unwrap();
        s.projects
            .session_actions
            .drafts
            .entry(b.clone())
            .or_default()
            .text
            .insert("second");
        assert_eq!(s.projects.session_actions.drafts[&a].text.text, "first");
        assert_eq!(s.projects.session_actions.drafts[&b].text.text, "second");
        s.show_projects = false;
        assert!(followup_unsaved(&s));
        assert!(!send_followup(&mut s));
    }

    #[test]
    fn only_tasks_sends_use_captain_intent_with_the_displayed_session_id() {
        let mut s = state();
        let captain = "[\"local\",\"session\",\"ses_captain\"]";
        let detail = s.projects.detail.as_mut().unwrap();
        detail.sessions[2].id = captain.into();
        detail.captain = Captain::Resolved {
            session_id: captain.into(),
        };
        s.projects.tab = Tab::Tasks;
        let (backend, requests, _responses) = crate::backend::Backend::test_channels();
        s.test_history_backend(backend);
        fixture_draft(&mut s, "A note to the captain");
        assert!(send_followup(&mut s));
        let (_, request) = requests.try_recv().unwrap();
        assert_eq!(request["params"]["sessionID"], captain);
        assert_eq!(request["params"]["intent"], "captain");
        assert_eq!(request["params"]["text"], "A note to the captain");

        s.projects.detail.as_mut().unwrap().captain = Captain::Ambiguous;
        s.projects.tab = Tab::Sessions;
        fixture_draft(&mut s, "A direct follow-up");
        assert!(send_followup(&mut s));
        let (_, request) = requests.try_recv().unwrap();
        assert_eq!(request["params"]["sessionID"], "demo:ses_builder");
        assert!(request["params"].get("intent").is_none());
    }

    #[test]
    fn send_clears_the_followup_before_admission_and_retries_the_same_payload() {
        let mut s = state();
        s.demo = false;
        s.projects.reader = true;
        let key = target(&s).unwrap();
        let (backend, requests, _responses) = crate::backend::Backend::test_channels();
        s.test_history_backend(backend);
        let d = s
            .projects
            .session_actions
            .drafts
            .entry(key.clone())
            .or_default();
        d.text.insert("  Follow-up\nwith whitespace.  ");
        d.images
            .push(json!({"name":"attachment.png","mime":"image/png","data":"aGVsbG8="}));
        let mut ui = rune::Runtime::new(s, crate::ui::view, (1080., 760.), rune::Env::default());
        ui.frame(0.);
        let (x, y) = ui.find("project-followup-send").unwrap();
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.);
        let d = &ui.state.projects.session_actions.drafts[&key];
        assert!(d.text.text.is_empty());
        assert!(d.images.is_empty());
        let (rpc, request) = requests.try_recv().unwrap();
        assert_eq!(request["method"], "projects.followup");
        assert!(followup_unsaved(&ui.state));
        ui.update(|s, _| {
            assert!(send_followup(s));
            receive_followup(s, rpc, Err("Not started".into()), false);
        });
        assert!(requests.try_recv().is_err());
        let d = &ui.state.projects.session_actions.drafts[&key];
        assert_eq!(d.text.text, request["params"]["text"]);
        assert_eq!(json!(d.images), request["params"]["images"]);
        ui.frame(0.);
        ui.update(|_, tx| tx.focus("project-followup-demo:ses_builder", false));
        ui.frame(0.);
        assert_eq!(
            ui.presented_focus_key(),
            Some("project-followup-demo:ses_builder")
        );
        ui.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: rune::Mods {
                cmd: true,
                ..Default::default()
            },
        });
        ui.frame(0.);
        let (rpc, retry) = requests.try_recv().unwrap_or_else(|error| {
            panic!(
                "{error:?}; notice={:?}, reader={:?}, focused={:?}",
                ui.state.notice,
                ui.state.projects.reader,
                ui.presented_focus_key(),
            )
        });
        assert_eq!(retry["params"], request["params"]);
        assert!(ui.state.projects.session_actions.drafts[&key]
            .text
            .text
            .is_empty());
        ui.update(|s, _| receive_followup(s, rpc, Ok(json!({"status":"admitted"})), false));
        ui.frame(0.);
        assert!(!followup_unsaved(&ui.state));
        assert!(ui.elements().iter().any(|e| {
            e.text
                .as_deref()
                .is_some_and(|s| s.starts_with("Delivered · "))
        }));
    }

    #[test]
    fn unknown_keeps_payload_and_blocks_resend() {
        let mut s = state();
        let key = target(&s).unwrap();
        let d = s
            .projects
            .session_actions
            .drafts
            .entry(key.clone())
            .or_default();
        d.text.insert("follow up");
        d.begin_send(42);
        let request = d.request_id.clone();
        receive_followup(&mut s, 42, Err("disconnected".into()), true);
        assert!(send_followup(&mut s));
        let d = &s.projects.session_actions.drafts[&key];
        assert!(d.unknown);
        assert!(d.pending.is_none());
        assert_eq!(d.request_id, request);
        assert_eq!(d.text.text, "follow up");
    }

    #[test]
    fn definitive_failure_retries_identity_and_admission_resets_only_target() {
        let mut s = state();
        let key = target(&s).unwrap();
        let d = s
            .projects
            .session_actions
            .drafts
            .entry(key.clone())
            .or_default();
        d.text.insert("follow up");
        d.begin_send(42);
        let request = d.request_id.clone();
        receive_followup(&mut s, 42, Err("busy".into()), false);
        assert_eq!(s.projects.session_actions.drafts[&key].request_id, request);
        s.projects
            .session_actions
            .drafts
            .get_mut(&key)
            .unwrap()
            .begin_send(43);
        receive_followup(&mut s, 42, Ok(json!({"status":"admitted"})), false);
        assert_eq!(
            s.projects.session_actions.drafts[&key]
                .pending
                .as_ref()
                .unwrap()
                .text
                .text,
            "follow up"
        );
        receive_followup(&mut s, 43, Ok(json!({"status":"admitted"})), false);
        assert!(!followup_unsaved(&s));
        assert_ne!(s.projects.session_actions.drafts[&key].request_id, request);
    }

    #[test]
    fn edits_after_definite_failure_get_fresh_identity() {
        let mut d = Draft::default();
        let id = d.request_id.clone();
        d.attempted = true;
        d.text.insert("corrected");
        changed(&mut d);
        assert_ne!(d.request_id, id);
        assert!(!d.attempted);
    }

    #[test]
    fn imported_images_are_isolated_and_cleared_on_admission() {
        let mut s = state();
        let key = target(&s).unwrap();
        s.projects
            .session_actions
            .drafts
            .entry(key.clone())
            .or_default()
            .importing = Some(8);
        receive_images(&mut s, 9, Ok(json!({"images":[{"name":"wrong"}]})));
        assert!(s.projects.session_actions.drafts[&key].images.is_empty());
        receive_images(&mut s, 8, Ok(json!({"images":[{"name":"screenshot.png"}]})));
        assert!(followup_unsaved(&s));
        s.projects
            .session_actions
            .drafts
            .get_mut(&key)
            .unwrap()
            .begin_send(10);
        receive_followup(&mut s, 10, Ok(json!({"status":"admitted"})), false);
        assert!(!followup_unsaved(&s));
        assert!(s.projects.session_actions.drafts[&key].images.is_empty());
    }

    #[test]
    fn composer_visible_without_entry_and_send_controls_stay_stationary() {
        let s = state();
        let mut rt = rune::Runtime::new(s, view, (1080., 760.), rune::Env::default());
        rt.frame(1.);
        assert!(rt.presented("project-followup-demo:ses_builder").is_some());
        let before = rt.presented("project-followup-send").unwrap();
        let border = |rt: &rune::Runtime<State>| {
            rt.elements()
                .iter()
                .find(|e| e.key.as_deref() == Some("project-followup-send"))
                .unwrap()
                .border_color
        };
        assert_eq!(border(&rt), Some(paint(LINE)));
        rt.update(|s, _| {
            let key = target(s).unwrap();
            let d = s.projects.session_actions.drafts.entry(key).or_default();
            d.text.insert("follow up");
        });
        rt.frame(1.);
        assert_eq!(rt.presented("project-followup-send").unwrap(), before);
        assert_eq!(border(&rt), None);
        rt.update(|s, _| {
            let key = target(s).unwrap();
            s.projects
                .session_actions
                .drafts
                .get_mut(&key)
                .unwrap()
                .begin_send(42);
        });
        rt.frame(1.);
        assert_eq!(rt.presented("project-followup-send").unwrap(), before);
        assert_eq!(border(&rt), Some(paint(LINE)));
        rt.update(|s, _| receive_followup(s, 42, Ok(json!({"status":"admitted"})), false));
        rt.frame(1.);
        assert_eq!(rt.presented("project-followup-send").unwrap(), before);
    }

    #[test]
    fn long_draft_does_not_move_the_tools_during_focus_submission_or_failure() {
        let mut s = state();
        fixture_draft(&mut s, &"A long synthetic follow-up.\n".repeat(12));
        let mut rt = rune::Runtime::new(s, crate::ui::view, (560., 760.), rune::Env::default());
        rt.frame(0.);
        let keys = [
            "project-followup-shell",
            "project-followup-attach",
            "project-followup-send",
        ];
        let positions = |rt: &rune::Runtime<State>| keys.map(|key| rt.presented(key).unwrap().0);
        let before = positions(&rt);
        assert!(before[0][3] > 102.);
        rt.update(|_, tx| tx.focus("project-followup-demo:ses_builder", false));
        rt.frame(0.);
        assert!(rt.state.editing);
        let shell = rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("project-followup-shell"))
            .unwrap();
        assert_eq!(shell.border_color, Some(paint(g::FOCUS)));
        assert_eq!(positions(&rt), before);
        rt.update(|s, _| {
            let key = target(s).unwrap();
            s.projects
                .session_actions
                .drafts
                .get_mut(&key)
                .unwrap()
                .begin_send(42);
        });
        rt.frame(0.);
        assert_eq!(positions(&rt), before);
        rt.update(|s, _| {
            receive_followup(s, 42, Err("Long connection error. ".repeat(100)), false)
        });
        rt.frame(0.);
        assert_eq!(positions(&rt), before);
        assert!(rt
            .elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("project-followup-delivery")));
    }

    #[test]
    fn followup_drop_and_image_paste_stay_on_the_addressed_draft() {
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==";
        let mut s = state();
        s.demo = false;
        let (backend, requests, _responses) = crate::backend::Backend::test_channels();
        s.test_history_backend(backend);
        let original = target(&s).unwrap();
        let mut rt = rune::Runtime::new(s, crate::ui::view, (560., 760.), rune::Env::default());
        rt.frame(0.);
        rt.update(|s, tx| compose(s, original.1.clone(), tx));
        rt.frame(0.);
        let image = rune::ClipboardImage::from_png(STANDARD.decode(PNG).unwrap()).unwrap();
        rt.paste_content(ClipboardContent::new("").with_image(image));
        rt.frame(0.);
        let draft = &rt.state.projects.session_actions.drafts[&original];
        assert_eq!(draft.images[0]["data"], PNG);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("drop.png");
        std::fs::write(&path, STANDARD.decode(PNG).unwrap()).unwrap();
        let point = rt.find("project-followup-shell").unwrap();
        rt.drop_files(vec![path.clone()], Some(point));
        rt.frame(0.);
        let (rpc, request) = requests.try_recv().unwrap();
        assert_eq!(request["method"], "projects.images.import");
        assert_eq!(request["params"]["paths"][0], json!(path));
        assert_eq!(request["params"]["images"][0]["data"], PNG);
        rt.update(|s, _| {
            keyboard::select_session(s, "demo:ses_review");
            let mut images = s.projects.session_actions.drafts[&original].images.clone();
            images.push(json!({"name":"drop.png","mime":"image/png","data":PNG}));
            receive_images(s, rpc, Ok(json!({"images":images})));
        });
        rt.frame(0.);
        assert_eq!(
            rt.state.projects.session_actions.drafts[&original]
                .images
                .len(),
            2
        );
        assert!(rt.find("project-image-remove-0").is_none());
        assert!(requests.try_recv().is_err(), "attaching does not send");
    }
}
