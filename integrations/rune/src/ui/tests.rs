use super::*;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn native_ui() -> Runtime<State> {
    let mut state = State::default();
    fixture(&mut state);
    let mut runtime = Runtime::new(
        state,
        view,
        (1080., 760.),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    runtime.frame(0.);
    runtime
}
fn tap(runtime: &mut Runtime<State>, key: &str) {
    let (x, y) = runtime
        .find(key)
        .unwrap_or_else(|| panic!("Missing control {key}"));
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(1. / 60.);
}
fn press(runtime: &mut Runtime<State>, key: Key) {
    runtime.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    runtime.frame(1. / 60.);
}

#[test]
fn utility_icons_keep_named_targets_and_tooltips() {
    let mut ui = native_ui();
    tap(&mut ui, "row-review");
    for (key, name) in [
        ("refresh", "Refresh"),
        ("open-session", "Open sidekick (o)"),
        ("archive", "Archive this message"),
        ("snooze", "Snooze for…"),
    ] {
        let element = ui
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap();
        assert_eq!(element.label.as_deref(), Some(name));
        assert!(element.rect[2] >= 28. && element.rect[3] >= 28.);
        let (x, y) = ui.find(key).unwrap();
        ui.pointer_move(x, y);
        ui.frame(0.);
        ui.frame(2.);
        assert!(ui.help_tooltip().is_some(), "{name}");
    }
}

#[test]
fn status_changes_keep_the_reader_and_footer_in_place() {
    let mut ui = native_ui();
    let reader = ui.presented("reader-scroll").unwrap().0;
    let footer = ui.presented("keyboard-legend").unwrap().0;
    let long = "Unable to refresh the remote inbox. ".repeat(20);
    for (notice, stale) in [
        ("Archive failed. Try again.", ""),
        ("", long.as_str()),
        ("", ""),
    ] {
        ui.update(|s, _| {
            s.notice = notice.into();
            s.stale = stale.into();
        });
        ui.frame(1.);
        assert_eq!(ui.presented("reader-scroll").unwrap().0, reader);
        assert_eq!(ui.presented("keyboard-legend").unwrap().0, footer);
        let elements = ui.elements();
        assert!(
            elements
                .iter()
                .any(|e| e.path.contains("keyboard-legend") && e.text.as_deref() == Some("j/k")),
            "a notice must never replace navigation hints"
        );
        let status = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("footer-notice"));
        if let Some(message) = [notice, stale].into_iter().find(|s| !s.is_empty()) {
            assert_eq!(
                elements
                    .iter()
                    .filter(|e| e.label.as_deref() == Some(message)
                        || e.text.as_deref() == Some(message))
                    .count(),
                1
            );
        }
        assert_eq!(
            status.and_then(|e| e.label.as_deref()),
            [notice, stale].into_iter().find(|s| !s.is_empty())
        );
    }
}

#[test]
fn action_errors_clear_on_input_and_switching_tabs() {
    let mut ui = native_ui();
    ui.update(|s, _| s.notice = "Fixture error".into());
    press(&mut ui, Key::Text("s".into()));
    assert!(ui.state.notice.is_empty());
    ui.update(|s, _| s.notice = "Other fixture error".into());
    tap(&mut ui, "projects-tab");
    assert_ne!(ui.state.notice, "Other fixture error");
}

#[test]
fn system_theme_change_repaints_the_same_open_inbox() {
    let mut ui = native_ui();
    let selected = ui.state.selected.clone();
    let row = ui.presented("row-release").unwrap().0;
    for (dark, background) in [(false, "#F8F8FF"), (true, "#101026"), (false, "#F8F8FF")] {
        ui.set_system_dark(dark);
        ui.frame(1.);
        let expected = rune::color::hex(background).unwrap();
        let fill = expected.premul_srgb(1.);
        assert!(
            ui.instances
                .iter()
                .any(|i| i.fill == fill && i.rect[2] >= 340. && i.rect[3] >= 52.),
            "expected the window to repaint its base in {background}"
        );
        assert_eq!(ui.state.selected, selected);
        assert_eq!(ui.presented("row-release").unwrap().0, row);
    }
}

#[test]
fn tab_navigation_skips_sidebar_resize_handle() {
    let mut ui = native_ui();
    for shift in [false, true] {
        let mut visited = std::collections::BTreeSet::new();
        for _ in 0..80 {
            ui.key(KeyEvent {
                key: Key::Tab,
                mods: Mods {
                    shift,
                    ..Default::default()
                },
            });
            ui.frame(0.);
            if let Some(key) = ui.presented_focus_key() {
                assert_ne!(key, "sidebar-divider");
                if !visited.insert(key.to_owned()) {
                    break;
                }
            }
        }
        assert!(visited.len() > 5);
    }
}

#[test]
fn projects_keep_small_glyphs_and_a_clear_resizable_seam() {
    let mut state = State::default();
    fixture_projects(&mut state);
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    for key in ["project-glyph-projects/native-demo", "projects-title-glyph"] {
        assert_eq!(ui.presented(key).unwrap().0[2..], [13., 13.], "{key}");
    }
    assert!(ui.presented("project-projects/native-demo").unwrap().0[3] >= 28.);
    let (x, y) = ui.find("sidebar-divider").unwrap();
    assert!(!ui.elements().iter().any(|e| {
        let [left, _, width, height] = e.rect;
        (left - x).abs() <= 2. && width > 0. && width <= 2. && height > 500. && e.fill.a > 0.
    }));
    ui.pointer_down(x, y);
    ui.pointer_move(x + 60., y);
    ui.frame(0.);
    ui.pointer_up(x + 60., y);
    ui.frame(0.);
    assert!((ui.find("sidebar-divider").unwrap().0 - x - 60.).abs() < 2.);
}

#[test]
fn composer_focus_is_immediate_and_only_breathes_in_an_active_visible_window() {
    use crate::graphite as g;
    fn reduced(s: &State, cx: &mut rune::Cx<State>) -> rune::El {
        cx.reduced_motion(true);
        view(s, cx)
    }
    for (visible, active, reduce) in [
        (true, true, false),
        (true, true, true),
        (true, false, false),
        (false, true, false),
    ] {
        let mut state = State::default();
        fixture(&mut state);
        state.window_visible = visible;
        state.window_focused = active;
        let render: fn(&State, &mut rune::Cx<State>) -> rune::El =
            if reduce { reduced } else { view };
        let mut ui = Runtime::new(state, render, (1080., 760.), Env::default());
        let shell = |ui: &Runtime<State>| {
            ui.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("reply-shell"))
                .unwrap()
        };
        ui.frame(0.);
        let before = shell(&ui);
        assert!(before.loop_phase.is_none());
        ui.update(|_, tx| tx.focus("reply-release", true));
        ui.frame(0.);
        let focused = shell(&ui);
        assert_eq!(focused.rect, before.rect);
        assert_eq!(focused.border_color, Some(g::paint(g::FOCUS)));
        let animating = visible && active && !reduce;
        assert_eq!(focused.loop_phase.is_some(), animating);
        ui.frame(0.3);
        let later = shell(&ui);
        assert_eq!(later.loop_phase != focused.loop_phase, animating);
        assert_eq!(later.border_color, focused.border_color);
        ui.update(|_, tx| tx.blur());
        ui.frame(0.);
        assert_eq!(shell(&ui).border_color, before.border_color);
    }
}

#[test]
fn sidebar_divider_drag_and_double_click_do_not_change_selection() {
    let mut state = State::default();
    fixture_timeline(&mut state);
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    let (x, y) = ui.find("sidebar-divider").unwrap();
    ui.pointer_down(x, y);
    ui.pointer_move(x + 95., y);
    ui.frame(0.);
    ui.pointer_up(x + 95., y);
    ui.frame(0.);
    let resized = ui.find("sidebar-divider").unwrap().0;
    assert!((resized - x - 95.).abs() < 2., "divider {x} → {resized}");
    tap(&mut ui, "sidebar-divider");
    tap(&mut ui, "sidebar-divider");
    assert!(
        (ui.find("sidebar-divider").unwrap().0 - x).abs() < 1.,
        "reset {:?}, pref {:?}, focus {:?}, default {x}",
        ui.find("sidebar-divider"),
        ui.state.sidebar_width,
        ui.presented_focus_key()
    );
    assert_eq!(ui.state.selected.as_deref(), Some("docs"));
}

#[test]
fn approval_tray_keeps_cards_and_bulk_footer_on_the_reader_grid() {
    for size in [(1080., 760.), (560., 640.), (1440., 900.)] {
        let mut state = State::default();
        fixture_tray(&mut state);
        let mut ui = Runtime::new(state, view, size, Env::default());
        ui.frame(0.);
        let elements = ui.elements();
        let rect = |k: &str| {
            elements
                .iter()
                .find(|e| e.key.as_deref() == Some(k))
                .unwrap_or_else(|| panic!("missing {k}"))
                .rect
        };
        let scroll = rect("reader-scroll");
        let keys = [TRAY_EDIT, TRAY_SHELL, TRAY_FETCH].map(|id| format!("approval-card-{id}"));
        for key in std::iter::once("approval-tray-title").chain(keys.iter().map(String::as_str)) {
            assert_eq!(rect(key)[0] - scroll[0], 16., "{key} at {size:?}");
            assert!(rect(key)[0] + rect(key)[2] <= scroll[0] + scroll[2] - 16.);
        }
        assert!(rect(&keys[0])[1] < rect(&keys[1])[1] && rect(&keys[1])[1] < rect(&keys[2])[1]);
        assert_eq!(
            rect("approval-allow-all")[0] - rect("approval-footer")[0],
            16.,
            "Bulk button at {size:?}"
        );
        assert!(ui.find("card-primary").is_none());
    }
}

#[test]
fn approval_card_preserves_the_full_session_name_when_the_directory_is_long() {
    let mut state = State::default();
    fixture_tray(&mut state);
    let directory = format!("~/projects/{}", "nested-worktree/".repeat(12));
    state
        .rows
        .iter_mut()
        .find(|row| row["id"] == TRAY_EDIT)
        .unwrap()["permission"]["directory"] = json!(directory);
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    let elements = ui.elements();
    let session = elements
        .iter()
        .find(|e| e.text.as_deref() == Some("Example approval for a workspace edit"))
        .unwrap();
    let directory = elements
        .iter()
        .find(|e| e.text.as_deref() == Some(directory.as_str()))
        .unwrap();
    assert!(
        !session.text_cut,
        "the session name must fit: {:?}",
        session.rect
    );
    assert!(directory.text_cut);
}

#[test]
fn approval_rule_chips_include_the_action_except_for_shell_commands() {
    let (mut ui, _, _) = tray_with_bridge(fixture_tray);
    for (id, chips) in [
        (TRAY_EDIT, &["edit *"][..]),
        (
            TRAY_FETCH,
            &[
                "fetch https://docs.example.org",
                "fetch https://docs.example.org/*",
            ][..],
        ),
        (TRAY_SHELL, &["git fetch *", "git push *"][..]),
    ] {
        tap(&mut ui, &format!("row-{id}"));
        let elements = ui.elements();
        for chip in chips {
            assert!(
                elements.iter().any(|e| e.text.as_deref() == Some(chip)),
                "{chip}"
            );
        }
    }
}

#[test]
fn approval_reader_has_no_pane_ring_when_keyboard_armed() {
    let (mut ui, requests, _) = tray_with_bridge(fixture_tray);
    tap(&mut ui, &format!("row-{TRAY_EDIT}"));
    text_key(&mut ui, "a");
    assert_eq!(ui.presented_focus_key(), Some("reader-pane"));
    assert!(approvals::selected_mode(&ui.state) == approvals::Mode::Always);

    let [x, y, width, height] = ui.presented("reader-pane").unwrap().0;
    assert!(
        !ui.instances.iter().any(|instance| {
            let [ix, iy, iw, ih] = instance.rect;
            instance.params[0] > 0.
                && instance.border[3] > 0.
                && ix < x
                && iy < y
                && ix + iw > x + width
                && iy + ih > y + height
                && iy + ih < y + height + 8.
        }),
        "the focused reader pane must not paint an outline across the footer"
    );
    assert!(approval_requests(&requests).is_empty());
    press(&mut ui, Key::Enter);
    let [(_, params)] = approval_requests(&requests).try_into().unwrap();
    assert_eq!(params["answer"], json!({"decision":"always"}));
}

#[test]
fn approval_receipt_with_no_waiters_keeps_only_navigation_hints() {
    let (ui, _, _) = tray_with_bridge(|s| {
        fixture_tray_settled(s);
        s.rows.retain(|row| row["id"] == TRAY_SHELL);
    });
    let title = ui
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("approval-tray-title"))
        .unwrap();
    assert_eq!(title.text.as_deref(), Some("No approvals waiting"));
    assert_eq!(keyboard::screen_hints(&ui.state, false), [("j/k", "Move")]);
}

#[test]
fn approval_queue_uses_one_proportional_line_and_keeps_the_extra_count_visible() {
    let mut state = State::default();
    fixture_tray(&mut state);
    state.read.insert((TRAY_SHELL.into(), 1));
    let shell = state
        .rows
        .iter_mut()
        .find(|row| row["id"] == TRAY_SHELL)
        .unwrap();
    shell["permission"]["resources"][0] = json!("x".repeat(240));
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    let elements = ui.elements();
    let element = |key: &str| {
        elements
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap()
    };
    let title = element(&format!("row-body-{TRAY_SHELL}"));
    let suffix = element(&format!("row-more-{TRAY_SHELL}"));
    let row = element(&format!("row-{TRAY_SHELL}"));
    let normal = element("row-body-release");
    let request = element(&format!("approval-resource-{TRAY_SHELL}-0"));
    assert_eq!(title.text_style, normal.text_style);
    assert_eq!(
        title.text_color, normal.text_color,
        "waiting approval must not dim after reading"
    );
    assert!(!title.wrap && title.truncate && title.text_cut);
    assert_eq!(suffix.text.as_deref(), Some("+1 more"));
    assert!(!suffix.text_cut);
    assert_eq!(title.rect[1], suffix.rect[1]);
    assert!(suffix.rect[0] + suffix.rect[2] <= row.rect[0] + row.rect[2]);
    assert_eq!(row.rect[3], element("row-release").rect[3]);
    assert!(request.wrap && !request.text_cut && request.rect[3] > 20.);
}

fn tray_with_bridge(
    scene: fn(&mut State),
) -> (
    Runtime<State>,
    std::sync::mpsc::Receiver<(u64, Value)>,
    std::sync::mpsc::Sender<crate::backend::Response>,
) {
    let mut state = State::default();
    scene(&mut state);
    let (backend, requests, responses) = Backend::test_channels();
    state.backend = Some(backend);
    state.demo = false;
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    (ui, requests, responses)
}

fn approval_requests(requests: &std::sync::mpsc::Receiver<(u64, Value)>) -> Vec<(u64, Value)> {
    requests
        .try_iter()
        .filter(|(_, req)| req["method"] == "form.reply")
        .map(|(id, req)| (id, req["params"].clone()))
        .collect()
}

fn text_key(ui: &mut Runtime<State>, key: &str) {
    press(ui, Key::Text(key.into()));
}

#[test]
fn approval_shortcuts_send_once_and_require_a_second_distinct_always_press() {
    for confirm in [Key::Enter, Key::Text("a".into())] {
        let (mut ui, requests, _) = tray_with_bridge(fixture_tray);
        let row = format!("row-{TRAY_SHELL}");
        tap(&mut ui, &row);
        assert_eq!(ui.presented_focus_key(), Some(row.as_str()));
        let a = KeyEvent {
            key: Key::Text("a".into()),
            mods: Mods::default(),
        };
        ui.key_with(a.clone(), rune::PhysicalKeyCode::KeyA, Some('a'));
        ui.frame(0.);
        ui.key_up(a);
        ui.frame(0.);
        assert!(approvals::selected_mode(&ui.state) == approvals::Mode::Always);
        assert!(ui.find(approvals::NOTE).is_none());
        assert!(ui.find(&format!("approval-saved-{TRAY_SHELL}")).is_some());
        ui.repeat_key(KeyEvent {
            key: Key::Text("a".into()),
            mods: Mods::default(),
        });
        assert!(approval_requests(&requests).is_empty());
        press(&mut ui, confirm);
        let replies = approval_requests(&requests);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].1["id"], TRAY_SHELL);
        assert_eq!(replies[0].1["answer"], json!({"decision":"always"}));
        assert!(approvals::selected_mode(&ui.state) == approvals::Mode::Rest);
    }

    let (mut ui, requests, _) = tray_with_bridge(fixture_tray);
    text_key(&mut ui, "y");
    text_key(&mut ui, "y");
    let replies = approval_requests(&requests);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].1["answer"], json!({"decision":"once"}));
}

#[test]
fn approval_always_mode_does_not_follow_queue_selection() {
    use rune::accesskit::Action;

    for path in ["accessibility", "click", "j/k"] {
        let (mut ui, requests, _) = tray_with_bridge(|s| {
            fixture_tray(s);
            s.rows.retain(approvals::is_approval);
            s.select(TRAY_EDIT.into());
        });
        text_key(&mut ui, "a");
        assert!(ui.find(&format!("approval-cancel-{TRAY_EDIT}")).is_some());

        for (id, letter) in [(TRAY_SHELL, "j"), (TRAY_EDIT, "k")] {
            let row = format!("row-{id}");
            match path {
                "accessibility" => {
                    assert!(ui.accessibility_action(&row, Action::Click, None));
                    ui.frame(0.);
                }
                "click" => tap(&mut ui, &row),
                _ => text_key(&mut ui, letter),
            }
            assert_eq!(ui.state.selected.as_deref(), Some(id), "{path}");
            assert!(
                approvals::selected_mode(&ui.state) == approvals::Mode::Rest,
                "{path}"
            );
            assert!(
                ui.find(&format!("approval-allowed-{id}")).is_some(),
                "{path}"
            );
            assert!(
                ui.find(&format!("approval-cancel-{id}")).is_none(),
                "{path}"
            );
        }
        assert!(approval_requests(&requests).is_empty());
    }
}

#[test]
fn approval_always_mode_clears_when_focus_moves_to_another_approval() {
    use rune::accesskit::Action;

    for key in [
        format!("row-{TRAY_EDIT}"),
        format!("approval-saved-{TRAY_EDIT}"),
    ] {
        let (mut ui, requests, _) = tray_with_bridge(fixture_tray);
        text_key(&mut ui, "a");
        assert!(ui.find(&format!("approval-cancel-{TRAY_SHELL}")).is_some());
        assert!(ui.accessibility_action(&key, Action::Focus, None));
        ui.frame(0.);

        assert_eq!(ui.presented_focus_key(), Some(key.as_str()));
        assert_eq!(ui.state.selected.as_deref(), Some(TRAY_SHELL));
        assert!(
            approvals::selected_mode(&ui.state) == approvals::Mode::Rest,
            "{key}"
        );
        assert!(ui.find(&format!("approval-cancel-{TRAY_SHELL}")).is_none());
        if key.starts_with("row-") {
            press(&mut ui, Key::Enter);
            assert_eq!(ui.state.selected.as_deref(), Some(TRAY_EDIT));
            assert!(approvals::selected_mode(&ui.state) == approvals::Mode::Rest);
        }
        assert!(approval_requests(&requests).is_empty());
    }
}

#[test]
fn approval_allow_once_clears_an_armed_mode_before_acknowledgment() {
    let (mut ui, requests, _) = tray_with_bridge(fixture_tray);
    text_key(&mut ui, "a");
    assert!(approvals::selected_mode(&ui.state) == approvals::Mode::Always);

    text_key(&mut ui, "y");
    let [(_, params)] = approval_requests(&requests).try_into().unwrap();
    assert_eq!(params["id"], TRAY_SHELL);
    assert_eq!(params["answer"], json!({"decision":"once"}));
    assert!(ui.state.approvals.busy(TRAY_SHELL));
    assert!(approvals::selected_mode(&ui.state) == approvals::Mode::Rest);
    assert!(ui.find(&format!("approval-cancel-{TRAY_SHELL}")).is_none());
}

#[test]
fn approval_shortcuts_use_ascii_text_with_physical_key_a() {
    use rune::{PhysicalInput, PhysicalKeyCode};

    for (text, mode) in [
        ("y", approvals::Mode::Rest),
        ("n", approvals::Mode::Reject),
        ("a", approvals::Mode::Always),
    ] {
        let (mut ui, requests, _) = tray_with_bridge(fixture_tray);
        let row = format!("row-{TRAY_SHELL}");
        tap(&mut ui, &row);
        assert_eq!(ui.presented_focus_key(), Some(row.as_str()));
        for pressed in [true, false] {
            let mods = Mods::default();
            ui.physical_key_input(
                PhysicalInput::Key {
                    key: PhysicalKeyCode::KeyA,
                    mods,
                    pressed,
                    repeat: false,
                    text: pressed.then(|| text.into()),
                    consumed_mods: Default::default(),
                },
                KeyEvent {
                    key: Key::Text(text.into()),
                    mods,
                },
                Some('a'),
            );
            ui.frame(0.);
            assert!(
                approvals::selected_mode(&ui.state) == mode,
                "{text}, pressed={pressed}"
            );
            assert_eq!(ui.find(approvals::NOTE).is_some(), text == "n");
            let replies = approval_requests(&requests);
            if text == "y" && pressed {
                let [(_, params)] = replies.try_into().unwrap();
                assert_eq!(params["id"], TRAY_SHELL);
                assert_eq!(params["answer"], json!({"decision":"once"}));
            } else {
                assert!(replies.is_empty(), "{text}, pressed={pressed}");
            }
        }
    }
}

#[test]
fn approval_reject_note_owns_typing_and_return_and_escape_cancels_both_modes() {
    let (mut ui, requests, _) = tray_with_bridge(fixture_tray);
    text_key(&mut ui, "a");
    press(&mut ui, Key::Escape);
    assert!(ui.find(&format!("approval-cancel-{TRAY_SHELL}")).is_none());
    text_key(&mut ui, "n");
    assert_eq!(ui.presented_focus_key(), Some(approvals::NOTE));
    text_key(&mut ui, "y");
    assert_eq!(ui.state.approvals.note.text, "y");
    press(&mut ui, Key::Escape);
    assert!(ui.find(approvals::NOTE).is_none());
    assert!(approval_requests(&requests).is_empty());
    text_key(&mut ui, "n");
    text_key(&mut ui, "  use the local copy  ");
    press(&mut ui, Key::Enter);
    let replies = approval_requests(&requests);
    assert_eq!(replies.len(), 1);
    assert_eq!(
        replies[0].1["answer"],
        json!({"decision":"reject","message":"use the local copy"})
    );
    assert!(approvals::selected_mode(&ui.state) == approvals::Mode::Rest);
    assert!(ui.find(approvals::NOTE).is_none());
}

#[test]
fn approval_bulk_once_skips_answered_cards_and_sends_one_reply_per_waiter() {
    for keyboard in [false, true] {
        let (mut ui, requests, _) = tray_with_bridge(fixture_tray_settled);
        if keyboard {
            ui.key(KeyEvent {
                key: Key::Enter,
                mods: Mods {
                    shift: true,
                    cmd: true,
                    ..Default::default()
                },
            });
            ui.frame(0.);
        } else {
            tap(&mut ui, "approval-allow-all");
        }
        let replies = approval_requests(&requests);
        assert_eq!(replies.len(), 2, "keyboard={keyboard}");
        for ((_, params), id) in replies.iter().zip([TRAY_EDIT, TRAY_FETCH]) {
            assert_eq!(params["id"], id);
            assert_eq!(params["answer"], json!({"decision":"once"}));
        }
    }
}

#[test]
fn clicking_an_unfocused_approval_selects_it_before_acting() {
    let (mut ui, requests, _) = tray_with_bridge(fixture_tray);
    tap(&mut ui, &format!("approval-saved-{TRAY_EDIT}"));
    assert_eq!(ui.state.selected.as_deref(), Some(TRAY_EDIT));
    assert!(approval_requests(&requests).is_empty());
    tap(&mut ui, &format!("approval-allowed-{TRAY_FETCH}"));
    assert_eq!(ui.state.selected.as_deref(), Some(TRAY_FETCH));
    let replies = approval_requests(&requests);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].1["id"], TRAY_FETCH);
    assert_eq!(replies[0].1["answer"], json!({"decision":"once"}));
}

#[test]
fn inbox_approval_receipt_survives_refresh_until_selection_moves_and_external_answers_disappear() {
    let (mut ui, requests, responses) = tray_with_bridge(fixture_tray);
    let live = |keep: &[&str]| {
        let mut fixture = State::default();
        fixture_tray(&mut fixture);
        json!({
            "completePermissionSources":["local","ssh:example-host"],
            "forms":fixture.rows.iter().filter(|row| keep.contains(&field(row,"id"))).collect::<Vec<_>>(),
        })
    };
    text_key(&mut ui, "y");
    let [(request, _)] = approval_requests(&requests).try_into().unwrap();
    ui.update(|s, _| s.apply_live(live(&[TRAY_EDIT, TRAY_FETCH]), false));
    assert_eq!(
        ui.state.selected.as_deref(),
        Some(TRAY_SHELL),
        "reply still in flight"
    );
    responses
        .send(crate::backend::Response {
            id: request,
            partial: false,
            result: Some(json!({"settlement":"submitted"})),
            error: None,
            error_detail: None,
        })
        .unwrap();
    ui.update(|s, tx| {
        poll(s, true, tx);
    });
    ui.update(|s, _| s.apply_live(live(&[TRAY_EDIT, TRAY_FETCH]), false));
    ui.frame(0.);
    let receipt = format!("approval-receipt-{TRAY_SHELL}");
    let shell = format!("row-{TRAY_SHELL}");
    assert!(ui.find(&receipt).is_some());
    assert!(ui.find(&shell).is_some());
    assert_eq!(approvals::waiting_rows(&ui.state).count(), 2);
    // Open checklists also wait for you, so select the edit
    // approval directly instead of relying on queue order.
    ui.update(|s, _| s.select(TRAY_EDIT.into()));
    ui.frame(0.);
    assert_eq!(ui.state.selected.as_deref(), Some(TRAY_EDIT));
    assert!(ui.find(&shell).is_none());
    assert!(ui.find(&receipt).is_none());

    ui.update(|s, _| s.apply_live(live(&[TRAY_EDIT]), false));
    ui.frame(0.);
    assert!(ui.find(&format!("row-{TRAY_FETCH}")).is_none());
    assert!(ui.find(&format!("approval-card-{TRAY_FETCH}")).is_none());
    assert!(ui.find("approval-allow-all").is_none());
    assert_eq!(approvals::waiting_rows(&ui.state).count(), 1);
}

#[test]
fn new_approvals_arrive_while_the_last_rejection_receipt_is_selected() {
    for stalled in [false, true] {
        let (mut ui, requests, responses) = tray_with_bridge(|s| {
            fixture_tray(s);
            s.select(TRAY_FETCH.into());
            s.rows.retain(|row| row["id"] == TRAY_FETCH);
        });
        let send = |id, partial, data| {
            responses
                .send(crate::backend::Response {
                    id,
                    partial,
                    result: Some(data),
                    error: None,
                    error_detail: None,
                })
                .unwrap();
        };
        let pump = |ui: &mut Runtime<State>| {
            ui.update(|s, tx| {
                poll(s, true, tx);
            });
            ui.frame(0.);
        };
        let next_snapshot = || {
            requests
                .try_iter()
                .find(|(_, request)| request["method"] == "snapshot.progressive")
                .map(|(id, request)| {
                    assert_eq!(request["params"], json!({"watchChanges":true}));
                    id
                })
        };
        let changed = |ui: &mut Runtime<State>| {
            ui.state
                .backend
                .as_ref()
                .unwrap()
                .test_notification(r#"{"event":"changed"}"#);
            pump(ui);
        };
        let final_snapshot = |forms: &[Value]| {
            json!({
                "messages": [], "triage": [], "forms": forms, "read": [],
                "sourceIDs": ["local", "ssh:example-host"],
                "completeMessageSources": ["local", "ssh:example-host"],
                "completeFormSources": ["local", "ssh:example-host"],
                "completePermissionSources": ["local", "ssh:example-host"],
            })
        };
        let assert_rows = |ui: &Runtime<State>, forms: &[Value]| {
            assert_eq!(ui.state.selected.as_deref(), Some(TRAY_FETCH));
            let elements = ui.elements();
            let has = |key: &str| elements.iter().any(|e| e.key.as_deref() == Some(key));
            assert!(has(&format!("row-{TRAY_FETCH}")));
            assert!(has(&format!("approval-receipt-{TRAY_FETCH}")));
            for form in forms {
                let id = field(form, "id");
                assert!(has(&format!("row-{id}")), "missing queue row {id}");
                assert!(
                    has(&format!("approval-card-{id}")),
                    "missing tray card {id}"
                );
            }
            assert_eq!(approvals::waiting_rows(&ui.state).count(), forms.len());
        };

        let reject = format!("approval-rejected-{TRAY_FETCH}");
        tap(&mut ui, &reject);
        tap(&mut ui, &reject);
        let [(reply, params)] = approval_requests(&requests).try_into().unwrap();
        assert_eq!(params["answer"], json!({"decision":"reject"}));
        send(reply, false, json!({"settlement":"submitted"}));
        pump(&mut ui);
        let previous = next_snapshot().unwrap();
        send(
            previous,
            true,
            json!({"sourceID":"local","messages":[],"triage":[]}),
        );
        if !stalled {
            send(previous, false, final_snapshot(&[]));
        }
        pump(&mut ui);
        assert_rows(&ui, &[]);
        let elements = ui.elements();
        assert!(elements
            .iter()
            .any(|e| e.text.as_deref() == Some("WAITING FOR YOU")));
        assert!(!elements
            .iter()
            .any(|e| e.text.as_deref() == Some("BLOCKING")));

        changed(&mut ui);
        if stalled {
            // The previous refresh emitted a partial but never completed. The
            // pending request must not pin the queue past the refresh deadline.
            ui.update(|s, tx| {
                poll_at(s, true, tx, Instant::now() + Duration::from_secs(20));
            });
        }
        let current = next_snapshot().expect("changed notification must lead to a new snapshot");
        assert_ne!(current, previous);

        let mut fixture = State::default();
        fixture_tray(&mut fixture);
        let forms: Vec<_> = [TRAY_EDIT, TRAY_FETCH, TRAY_SHELL]
            .into_iter()
            .enumerate()
            .map(|(index, id)| {
                let mut form = fixture
                    .rows
                    .iter()
                    .find(|row| row["id"] == id)
                    .unwrap()
                    .clone();
                let source = field(&form, "sourceID");
                form["id"] =
                    json!(
                        json!([source, "native", format!("permission:per_new_{index}")])
                            .to_string()
                    );
                for key in ["source", "priority", "projects"] {
                    form.as_object_mut().unwrap().remove(key);
                }
                form
            })
            .collect();
        send(
            current,
            true,
            json!({"sourceID":"local","messages":[],"triage":[]}),
        );
        send(
            current,
            true,
            json!({"sourceID":"local","forms": &forms[..2]}),
        );
        pump(&mut ui);
        assert_rows(&ui, &forms[..2]);

        send(
            current,
            true,
            json!({"sourceID":"ssh:example-host","messages":[],"triage":[]}),
        );
        send(
            current,
            true,
            json!({"sourceID":"ssh:example-host","forms": &forms[2..]}),
        );
        pump(&mut ui);
        assert_rows(&ui, &forms);

        let mut attributed = forms.clone();
        for form in &mut attributed {
            form["projects"] = json!([]);
            form["projectStatus"] = json!("unavailable");
        }
        send(current, false, final_snapshot(&attributed));
        if stalled {
            send(previous, false, final_snapshot(&[]));
        }
        pump(&mut ui);
        assert_rows(&ui, &forms);

        tap(&mut ui, &format!("row-{}", field(&forms[0], "id")));
        assert!(ui.find(&format!("row-{TRAY_FETCH}")).is_none());
        assert!(ui.find(&format!("approval-receipt-{TRAY_FETCH}")).is_none());
        assert_eq!(approvals::waiting_rows(&ui.state).count(), 3);
    }
}

#[test]
fn wide_reader_uses_the_pane_and_keeps_context_beside_actions() {
    let mut state = State::default();
    fixture_timeline(&mut state);
    let mut ui = Runtime::new(state, view, (1536., 900.), Env::default());
    ui.frame(0.);
    let elements = ui.elements();
    let rect = |k| {
        elements
            .iter()
            .find(|e| e.key.as_deref() == Some(k))
            .unwrap()
            .rect
    };
    let toolbar = rect("toolbar");
    let scroll = rect("reader-scroll");
    let timeline = rect("thread-timeline");
    let shell = rect("reply-shell");
    assert!(toolbar[3] <= 44.);
    assert_eq!(scroll[1], toolbar[1] + toolbar[3]);
    assert_eq!(scroll[0] + scroll[2], 1536.);
    assert!(scroll[0] - rect("sidebar-divider")[0] <= 5.);
    for inside in [rect("reader-message"), timeline] {
        assert_eq!(inside[0] - scroll[0], 16.);
        assert_eq!(scroll[0] + scroll[2] - inside[0] - inside[2], 16.);
    }
    let footer = rect("card-footer");
    assert_eq!(shell, footer);
    assert_eq!(shell[0], scroll[0]);
    assert_eq!(shell[2], scroll[2]);
    assert_eq!(shell[1], scroll[1] + scroll[3]);
    assert_eq!(shell[1] + shell[3], rect("keyboard-legend")[1]);
    assert_eq!(rect("reply-viewport")[0] - shell[0], 16.);
    assert_eq!(rect("card-attach-images")[0], shell[0] + 16.);
    let send = rect("card-primary");
    let attach = rect("card-attach-images");
    assert_eq!(shell[0] + shell[2] - send[0] - send[2], 16.);
    assert_eq!(send[1] + send[3], attach[1] + attach[3]);
    assert_eq!(rect("reader-context-icon")[0], scroll[0] + 16.);
    assert_eq!(
        rect("open-session")[0] + rect("open-session")[2],
        1536. - 6.
    );
    let center = |[_, y, _, h]: [f32; 4]| y + h / 2.;
    for key in [
        "projects-tab",
        "project-link",
        "reader-identity",
        "open-session",
        "archive",
        "snooze",
        "refresh",
    ] {
        assert!((center(rect(key)) - center(toolbar)).abs() < 2., "{key}");
    }
    assert_eq!(rect("window-actions")[0], scroll[0]);
    let pane = rect("displayed-docs-1");
    let has_reader_surface = |ui: &Runtime<State>| {
        ui.instances
            .iter()
            .any(|i| i.rect == pane && i.radii == [0., 0., 12., 12.])
    };
    assert!(has_reader_surface(&ui));
    assert!(
        !ui.instances.iter().any(|i| {
            i.rect == [shell[0], shell[1], shell[2], 1.]
                && i.fill == crate::graphite::paint(crate::graphite::HAIR).premul_srgb(1.)
        }),
        "the composer border is the only stroke at the seam"
    );

    let field = rect("reply-viewport");
    ui.update(|_, tx| tx.focus("reply-docs", false));
    ui.frame(1.);
    assert_eq!(ui.presented("reply-shell").unwrap().0, shell);
    assert_eq!(ui.presented("reply-viewport").unwrap().0, field);
    assert!(has_reader_surface(&ui));
    let rim = ui.elements().into_iter()
        .find(|e| e.key.as_deref() == Some("reply-shell"))
        .unwrap();
    assert_eq!(rim.rect, shell);
    assert_eq!(rim.border_color, Some(crate::graphite::paint(crate::graphite::FOCUS)));
}

#[test]
fn session_breadcrumb_opens_the_exact_host_and_restores_focus_by_mouse_and_keyboard() {
    let local = r#"["local","session","ses_shared"]"#;
    let remote = r#"["ssh:other","session","ses_shared"]"#;
    let path = "projects/source";
    for (width, keyboard) in [(1536., false), (390., true)] {
        let mut state = State::default();
        fixture_timeline(&mut state);
        let row = state
            .rows
            .iter_mut()
            .find(|row| row["id"] == "docs")
            .unwrap();
        row["sessionID"] = json!(remote);
        row["projects"] = json!([{"path":path,"name":"Source"}]);
        let saved = serde_json::from_value(json!({
            "at": state.now(),
            "list": [
                {"path":"projects/unrelated","name":"Unrelated","status":"in-progress","open":1,"active":1,"closed":0},
                {"path":path,"name":"Source","status":"in-progress","open":1,"active":1,"closed":0}
            ],
            "outlines": {},
            "details": [[path, {"tasks": [], "sessions": [
                {"id":local,"title":"Same session ID · local","status":"working"},
                {"id":remote,"title":"Same session ID · remote","status":"idle"}
            ]}]]
        })).unwrap();
        projects::restore(&mut state, saved);
        let mut ui = Runtime::new(state, view, (width, 760.), Env::default());
        ui.frame(0.);
        if keyboard {
            for _ in 0..50 {
                if ui.presented_focus_key() == Some("reader-session-name") {
                    break;
                }
                press(&mut ui, Key::Tab);
            }
            assert_eq!(ui.presented_focus_key(), Some("reader-session-name"));
            press(&mut ui, Key::Enter);
        } else {
            tap(&mut ui, "reader-session-name");
        }
        assert!(ui.state.show_projects);
        assert_eq!(
            ui.presented_focus_key(),
            Some(format!("project-session-{remote}").as_str())
        );
        assert!(ui.find(&format!("project-history-{remote}")).is_some());
        assert!(ui.find(&format!("project-history-{local}")).is_none());
        if keyboard {
            leader(&mut ui);
            letter(&mut ui, "1");
        } else {
            tap(&mut ui, "inbox-tab");
        }
        assert!(!ui.state.show_projects);
        assert_eq!(ui.state.selected.as_deref(), Some("docs"));
        assert_eq!(ui.presented_focus_key(), Some("reader-session-name"));
    }
}

fn local_session_history_fixture() -> (State, &'static str, &'static str) {
    let path = "projects/native-demo";
    let session = r#"["local","session","ses_History"]"#;
    let mut state = State::default();
    fixture_timeline(&mut state);
    state.demo = false;
    projects::fixture_sidekick_sessions(&mut state, session);
    state.show_projects = false;
    let row = state
        .rows
        .iter_mut()
        .find(|row| row["id"] == "docs")
        .unwrap();
    row["sessionID"] = json!(session);
    row["projects"] = json!([{"path":path,"name":"Native workspace"}]);
    (state, path, session)
}

#[test]
fn offline_session_breadcrumb_back_restores_the_original_card_and_keeps_followup_addressed() {
    for keyboard in [false, true] {
        let (state, path, session) = local_session_history_fixture();
        let original = state.selected_row().unwrap().clone();
        let mut ui = Runtime::new(state, view, (390., 760.), Env::default());
        ui.frame(0.);
        tap(&mut ui, "reader-session-name");
        assert!(ui
            .find(&format!("project-history-more-{session}"))
            .is_some());
        assert!(ui.elements().iter().any(|e| {
            e.text.as_deref() == Some("Offline. Connect the bridge to load history.")
        }));

        if keyboard {
            // An Inbox refresh can move the selection while Projects is showing.
            ui.update(|s, _| s.show_selection("verify".into()));
            press(&mut ui, Key::Escape);
        } else {
            tap(&mut ui, "projects-back");
        }
        assert!(!ui.state.show_projects, "Back should leave Projects");
        assert_eq!(ui.state.selected_row(), Some(&original));
        assert_eq!(ui.presented_focus_key(), Some("reader-session-name"));

        // Reconnecting while the history panel is offline must not retarget a send.
        tap(&mut ui, "reader-session-name");
        let (backend, requests, _) = Backend::test_channels();
        ui.state.test_history_backend(backend);
        letter(&mut ui, "i");
        assert_eq!(
            ui.presented_focus_key(),
            Some(format!("project-followup-{session}").as_str())
        );
        letter(&mut ui, "Follow up with the source session");
        ui.key(KeyEvent {
            key: Key::Enter,
            mods: Mods {
                cmd: true,
                ..Default::default()
            },
        });
        ui.frame(0.);
        let (_, request) = requests.try_recv().expect("follow-up was not sent");
        assert_eq!(request["method"], "projects.followup");
        assert_eq!(request["params"]["path"], path);
        assert_eq!(request["params"]["sessionID"], session);
        assert_eq!(
            request["params"]["text"],
            "Follow up with the source session"
        );
        assert!(request["params"].get("intent").is_none());
        assert!(requests.try_recv().is_err());
    }
}

#[test]
fn session_history_loads_50_then_100_then_102_from_inbox_and_projects() {
    for from_inbox in [true, false] {
        let (mut state, path, session) = local_session_history_fixture();
        let (backend, requests, responses) = Backend::test_channels();
        state.test_history_backend(backend);
        let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
        ui.frame(0.);
        if from_inbox {
            tap(&mut ui, "reader-session-name");
        } else {
            tap(&mut ui, "projects-tab");
            letter(&mut ui, "h");
            tap(&mut ui, &format!("project-{path}"));
            letter(&mut ui, "m");
            tap(&mut ui, &format!("project-history-toggle-{session}"));
        }

        let more = format!("project-history-more-{session}");
        let item_prefix = format!("project-history-item-{session}-");
        for (start, end, before, cursor) in [
            (52, 102, None, Some("before-52")),
            (2, 52, Some("before-52"), Some("before-2")),
            (0, 2, Some("before-2"), None),
        ] {
            let history_reads: Vec<_> = requests
                .try_iter()
                .filter(|(_, req)| req["method"] == "session.history")
                .collect();
            let [(id, req)] = history_reads.as_slice() else {
                panic!(
                    "Expected exactly one history read for cursor {before:?}: {history_reads:?}"
                );
            };
            let params = match before {
                Some(cursor) => json!({"sessionID":session, "cursor":cursor}),
                None => json!({"sessionID":session}),
            };
            assert_eq!(req["params"], params);
            let items: Vec<_> = (start..end)
                .map(|index| {
                    json!({
                        "id": index.to_string(),
                        "role": "user",
                        "text": format!("Message {index}"),
                        "at": DateTime::from_timestamp(index, 0).unwrap().to_rfc3339(),
                    })
                })
                .collect();
            responses
                .send(crate::backend::Response {
                    id: *id,
                    partial: false,
                    result: Some(json!({"items":items, "cursor":cursor})),
                    error: None,
                    error_detail: None,
                })
                .unwrap();
            ui.update(|s, tx| {
                poll(s, false, tx);
            });
            ui.frame(0.);
            let rendered: Vec<_> = ui
                .elements()
                .into_iter()
                .filter_map(|e| e.key?.strip_prefix(&item_prefix)?.parse::<i64>().ok())
                .collect();
            assert_eq!(rendered, (start..102).collect::<Vec<_>>());
            assert_eq!(ui.find(&more).is_some(), cursor.is_some());
            if cursor.is_some() {
                tap(&mut ui, &more);
            }
        }
        assert!(requests.try_recv().is_err());
    }
}

#[test]
fn session_breadcrumb_without_a_project_keeps_the_inbox_reader() {
    let mut state = State::default();
    fixture_timeline(&mut state);
    state
        .rows
        .iter_mut()
        .find(|row| row["id"] == "docs")
        .unwrap()["projects"] = json!([]);
    let mut ui = Runtime::new(state, view, (1536., 760.), Env::default());
    ui.frame(0.);
    tap(&mut ui, "reader-session-name");
    assert!(!ui.state.show_projects);
    assert_eq!(ui.state.selected.as_deref(), Some("docs"));
    assert_eq!(ui.state.notice, "No project is linked to this session.");
}

#[test]
fn session_breadcrumb_with_missing_project_reports_the_path_and_returns_to_the_reader() {
    let mut state = State::default();
    fixture_timeline(&mut state);
    state.demo = true;
    projects::fixture(&mut state);
    let mut ui = Runtime::new(state, view, (1536., 760.), Env::default());
    ui.frame(0.);
    tap(&mut ui, "reader-session-name");
    assert!(ui.state.notice.contains("projects/docs"));
    assert!(ui.elements().iter().all(|element| {
        !element
            .key
            .as_deref()
            .is_some_and(|key| key.starts_with("project-history-"))
    }));
    tap(&mut ui, "inbox-tab");
    assert_eq!(ui.state.selected.as_deref(), Some("docs"));
    assert_eq!(ui.presented_focus_key(), Some("reader-session-name"));
}

#[test]
fn session_name_uses_available_breadcrumb_width_before_truncating() {
    let name = "Socratic, Hands-On Guide to Auth";
    for width in [390., 760., 1080.] {
        let mut state = State::default();
        fixture_timeline(&mut state);
        state
            .rows
            .iter_mut()
            .find(|row| row["id"] == "docs")
            .unwrap()["title"] = json!(format!("[local] {name}"));
        let mut ui = Runtime::new(state, view, (width, 760.), Env::default());
        ui.frame(0.);
        let elements = ui.elements();
        let get = |key| {
            elements
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap()
        };
        let session = get("reader-session-name");
        assert_eq!(session.text.as_deref(), Some(name));
        assert!(!session.text_cut, "{width}: {:?}", session.rect);
        let mut right = get("reader-session-icon").rect[0];
        for key in [
            "reader-session-icon",
            "reader-session-name",
            "reader-session-status",
            "reader-source-icon",
            "reader-host-name",
        ] {
            let [x, _, w, _] = get(key).rect;
            assert!(x >= right && w > 0., "{width}: {key} {x} {w}");
            right = x + w;
        }
        let [x, _, w, _] = get("reader-identity").rect;
        assert!(right <= x + w && right <= width);
        if width == 1080. {
            assert!(right <= get("open-session").rect[0]);
        } else {
            let [pane_x, _, pane_w, _] = get("reader-scroll").rect;
            assert_eq!(x, pane_x + 16.);
            assert!(right <= pane_x + pane_w - 16.);
        }
    }
}

#[test]
fn long_session_title_keeps_kind_separator_and_equal_titlebar_action_spacing() {
    let mut state = State::default();
    fixture_timeline(&mut state);
    let update = state
        .rows
        .iter_mut()
        .find(|row| row["id"] == "docs")
        .unwrap();
    update["projects"] = json!([]);
    update["title"] = json!(format!(
        "[local] {}",
        "Socratic, Hands-On Guide to Auth ".repeat(12)
    ));
    let mut ui = Runtime::new(state, view, (1000., 700.), Env::default());
    ui.frame(0.);
    let elements = ui.elements();
    let get = |key| {
        elements
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap()
    };
    let right = |[x, _, w, _]: [f32; 4]| x + w;
    let kind = get("reader-context-kind");
    let separator = get("reader-context-separator");
    assert_eq!(kind.text.as_deref(), Some("Update"));
    assert!(!kind.text_cut && !separator.text_cut);
    assert!(get("reader-session-name").text_cut);
    assert_eq!(separator.rect[0] - right(kind.rect), 6.);
    assert_eq!(
        get("reader-session-icon").rect[0] - right(separator.rect),
        6.
    );
    let actions = ["archive", "snooze", "refresh", "open-session"].map(|key| get(key).rect);
    assert!(actions
        .windows(2)
        .all(|pair| pair[1][0] - right(pair[0]) == 2.));
}

#[test]
fn queue_sections_projects_selection_and_type_icons_follow_the_sidebar_grid() {
    let mut state = State::default();
    fixture_timeline(&mut state);
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    let elements = ui.elements();
    for (label, x) in [
        ("WAITING FOR YOU", 16.),
        ("UPDATES", 16.),
        ("Release checks", 44.),
        ("Developer tools", 44.),
    ] {
        let element = elements
            .iter()
            .find(|e| {
                e.text
                    .as_deref()
                    .is_some_and(|text| text.starts_with(label))
                    && e.path.contains("queue-scroll")
            })
            .expect(label);
        assert_eq!(element.rect[0], x, "{label}");
    }
    let project_glyphs: Vec<_> = elements
        .iter()
        .filter(|element| {
            element
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("queue-project-") && key.ends_with("-glyph"))
        })
        .collect();
    assert!(!project_glyphs.is_empty());
    for glyph in project_glyphs {
        assert_eq!(glyph.rect[0], 16.);
        assert_eq!(glyph.rect[2..], [13., 13.]);
    }
    assert_eq!(ui.presented("reader-context-project-glyph").unwrap().0[2..], [13., 13.]);
    let sidebar = ui.presented("queue-scroll").unwrap().0;
    let selected = ui.presented("row-docs").unwrap().0;
    assert_eq!(selected[0], 8.);
    assert_eq!(selected[0] + selected[2], sidebar[0] + sidebar[2] - 8.);
    for key in ["queue-type-docs", "queue-type-release"] {
        assert_eq!(ui.presented(key).unwrap().0[0], 16., "{key}");
    }
    for key in ["row-body-docs", "row-session-docs"] {
        assert_eq!(ui.presented(key).unwrap().0[0], 44., "{key}");
    }
    let footer = elements
        .iter()
        .find(|e| e.text.as_deref() == Some("Archived & snoozed"))
        .unwrap();
    assert_eq!(footer.rect[0], 16.);
    let count = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("section-count-0"))
        .unwrap();
    fn has_count(node: &Value) -> bool {
        (node["key"] == "section-count-0" && node["name"] == "2")
            || node["children"]
                .as_array()
                .is_some_and(|nodes| nodes.iter().any(has_count))
    }
    assert!(has_count(&ui.accessibility_json()));
    assert_eq!(count.rect[0] + count.rect[2], sidebar[0] + sidebar[2] - 16.);
}

#[test]
fn type_icon_ink_starts_at_the_left_edge_of_its_slot() {
    let mut state = State::default();
    fixture_timeline(&mut state);
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    for key in [
        "queue-type-release",
        "queue-type-verify",
        "queue-type-review",
        "queue-type-search",
        "queue-type-docs",
        "reader-context-icon",
    ] {
        let [x, y, w, h] = ui.presented(key).unwrap().0;
        let left = ui
            .instances
            .iter()
            .filter(|i| {
                i.kind() == Some(rune::render::Kind::Segment)
                    && (x..=x + w).contains(&i.radii[0])
                    && (x..=x + w).contains(&i.radii[2])
                    && (y..=y + h).contains(&i.radii[1])
                    && (y..=y + h).contains(&i.radii[3])
            })
            .map(|i| i.radii[0].min(i.radii[2]) - i.params[0])
            .reduce(f32::min)
            .expect(key);
        assert!((x..=x + 1.).contains(&left), "{key}: {left} vs {x}");
    }

    ui.set_viewport((560., 760.), 1.);
    ui.frame(1.);
    let slot = ui.presented("reader-session-icon").unwrap().0;
    let mark = ui.presented("leading-session-mark").unwrap().0;
    assert_eq!(mark[0], slot[0]);
    assert_eq!(mark[2], 10.);
}

#[test]
fn collapsed_history_uses_one_ellipsized_line_and_expands_to_the_original() {
    let mut state = State::default();
    fixture_timeline(&mut state);
    let preview_text = "Question 7 is waiting for your guess. ".repeat(12);
    state.history[0]["body"] = json!(format!("{preview_text}\n\nOriginal last paragraph."));
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    let preview = ui
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history-post-draft-preview"))
        .unwrap();
    assert!(preview.truncate && preview.text_cut && !preview.wrap);
    assert_eq!(preview.text_size.unwrap()[1], 19.);
    assert_eq!(preview.rect[3] - preview.text_size.unwrap()[1], 4.);
    tap(&mut ui, "history-post-draft");
    assert!(ui.find("history-post-draft-preview").is_none());
    assert!(ui
        .elements()
        .iter()
        .any(|e| e.text.as_deref() == Some("Original last paragraph.")));
}

#[test]
fn history_heading_stays_visible_and_reader_edge_tapers_to_the_composer() {
    let mut state = State::default();
    fixture_timeline(&mut state);
    state
        .rows
        .iter_mut()
        .find(|row| row["id"] == "docs")
        .unwrap()["body"] = json!(format!(
        "The setup guide is ready.\n\n{}",
        "Complete body line.  \n".repeat(19)
    ));
    let mut ui = Runtime::new(state, view, (1000., 700.), Env::default());
    ui.frame(0.);
    let seam = ui.presented("reply-shell").unwrap().0[1];
    let heading = ui
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some("Thread history"))
        .unwrap();
    assert!(
        heading.rect[1] + heading.rect[3] / 2. <= seam - 16.,
        "{:?}, seam {seam}",
        heading.rect
    );

    let bottom_ramp = |ui: &Runtime<State>| {
        ui.instances
            .iter()
            .find(|i| i.clip[3] == seam && i.fade[2] >> 31 == 1)
            .map(|i| rune::render::unpack_fade(i.fade))
    };
    let (widths, offsets) = bottom_ramp(&ui).expect("reader paint tapers at the composer seam");
    let [start, end] = ui.fade_stops().map(|packed| packed as u32);
    let toe = (start & 0xFF) as f32 / 200.;
    assert_eq!(widths[3], 16.);
    assert_eq!(offsets[3], 0.);
    // The remaining stop pairs are both (1, 1): one straight ramp after the toe.
    assert_eq!(
        [start >> 8, end],
        [200 << 8, 200 | (200 << 8) | (200 << 16)]
    );
    let contrast = |distance: f32| ((distance / widths[3] - toe) / (1. - toe)).clamp(0., 1.);
    assert!(contrast(16.) >= 0.9);
    assert!((0.4..=0.6).contains(&contrast(8.)));
    assert!(contrast(2.) <= 0.1);

    ui.update(|_, tx| tx.focus("reader-pane", false));
    ui.frame(0.);
    press(&mut ui, Key::End);
    assert!(bottom_ramp(&ui).is_none());
    let last = ui
        .elements()
        .into_iter()
        .find(|e| {
            e.text
                .as_deref()
                .is_some_and(|text| text.starts_with("I drafted the setup guide."))
        })
        .unwrap();
    assert!(last.rect[1] + last.rect[3] <= seam - 20.);
}

#[test]
fn send_fits_its_text_and_keeps_its_hit_target_when_sending() {
    let mut state = State::default();
    fixture_timeline(&mut state);
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    let button = ui.presented("card-primary").unwrap().0;
    let text = ui
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some("Send  ⌘↩") && e.opacity > 0.)
        .unwrap();
    let text_width = text.text_size.unwrap()[0];
    assert!(button[3] >= 32.);
    assert!(button[2] >= text_width + 24. && button[2] <= text_width + 32.);
    ui.update(|s, _| cards::fixture_variant(s, "sending"));
    ui.frame(1.);
    assert_eq!(ui.presented("card-primary").unwrap().0, button);
}

#[test]
fn confirmed_reply_time_renders_below_the_answer() {
    let mut state = State::default();
    fixture_timeline(&mut state);
    let reply = state
        .history
        .iter_mut()
        .find(|row| row["activity"]["type"] == "reply")
        .unwrap();
    let delivered = Local::now();
    reply["activity"]["reply"]["deliveredAt"] = json!(delivered.timestamp_millis());
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    let elements = ui.elements();
    let y = |value: &str| {
        elements
            .iter()
            .find(|e| e.text.as_deref() == Some(value))
            .unwrap()
            .rect[1]
    };
    let receipt = format!("Delivered · {}", delivered.format("%H:%M"));
    assert!(y(&receipt) > y("Please include the keyboard shortcuts."));
    assert!(y(&receipt) < y("Session update"));
}

#[test]
fn update_renders_one_sentence_as_title_and_real_markdown_links_below() {
    let mut state = State::default();
    fixture_timeline(&mut state);
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    let elements = ui.elements();
    let scroll = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("reader-scroll"))
        .unwrap()
        .rect;
    let composer = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("card-footer"))
        .unwrap()
        .rect;
    assert_eq!(composer[1], scroll[1] + scroll[3]);
    assert!(elements
        .iter()
        .any(|e| e.text.as_deref() == Some("The setup guide is ready.")));
    assert!(elements
        .iter()
        .any(|e| e.role == "link" && e.label.as_deref() == Some("Graphite style guide")));
    assert!(!elements.iter().any(|e| {
        e.path.contains("reader-scroll")
            && e.text
                .as_deref()
                .is_some_and(|text| text.contains("](https://"))
    }));
}

#[test]
fn timeline_keyboard_reveals_older_entries_and_expands_long_messages() {
    let mut state = State::default();
    fixture_timeline(&mut state);
    for i in 0..4 {
        state.history.insert(i, json!({"messageID":format!("early-{i}"), "createdAt": i+1, "body": "Opening line\nA second paragraph that must be accessible."}));
    }
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    assert!(ui.find("history-post-early-0").is_none());
    letter(&mut ui, "T");
    assert_eq!(ui.presented_focus_key(), Some("history-receipt-draft"));
    letter(&mut ui, "j");
    assert_eq!(
        ui.presented_focus_key(),
        Some("history-reply-fixture-reply")
    );
    letter(&mut ui, "G");
    assert_eq!(ui.presented_focus_key(), Some("history-older"));
    press(&mut ui, Key::Enter);
    letter(&mut ui, "k");
    assert_eq!(ui.presented_focus_key(), Some("history-post-early-0"));
    press(&mut ui, Key::Enter);
    assert!(ui
        .elements()
        .iter()
        .any(|e| e.text.as_deref() == Some("▾ Less")));
    assert_eq!(ui.state.selected.as_deref(), Some("docs"));
    assert!(ui.state.triage.is_empty());
}

#[test]
fn native_snooze_requires_confirmation_and_restore_returns_the_same_item() {
    let mut ui = native_ui();
    tap(&mut ui, "snooze");
    assert!(
        ui.state.snooze_animated,
        "pointer popover gets a short transition"
    );
    press(&mut ui, Key::Down);
    assert!(ui.state.triage.is_empty());
    press(&mut ui, Key::Escape);
    assert!(ui.state.snooze.is_none());
    assert_eq!(ui.state.selected.as_deref(), Some("release"));
    press(&mut ui, Key::Text("z".into()));
    assert!(
        ui.state.snooze.is_some() && !ui.state.snooze_animated,
        "keyboard opens directly at the final popover geometry"
    );
    press(&mut ui, Key::Escape);
    tap(&mut ui, "snooze");
    tap(&mut ui, "snooze-2");
    assert_eq!(
        ui.state.triage["release"]["until"],
        json!(deadline(2, ui.state.now()).unwrap().timestamp_millis())
    );
    tap(&mut ui, "hidden-toggle");
    tap(&mut ui, "row-release");
    tap(&mut ui, "restore");
    assert!(ui.state.triage.is_empty());
    tap(&mut ui, "hidden-toggle");
    assert!(ui.find("row-release").is_some());
}

#[test]
fn live_snapshot_never_marks_the_entire_queue_read_or_hides_revised_messages() {
    let mut state = State::default();
    let post = json!({"messageID":"m", "threadID":"t", "priority":"async", "revision":1, "disposition":"open", "body":"Approve this?"});
    let hidden = json!({"id":"m","source":"message","revision":1,"until":null});
    state.snapshot(json!({"messages":[post], "triage":[hidden]}));
    assert!(state.queue().is_empty());
    assert!(state.read.is_empty());
    let mut revision = post;
    revision["revision"] = json!(2);
    state.snapshot(json!({"messages":[revision], "triage":[hidden]}));
    assert_eq!(state.queue().len(), 1);
    assert!(state.read.is_empty());
}

#[test]
fn bursts_while_hidden_do_not_delay_the_scheduled_refresh() {
    let mut s = State::default();
    s.next_refresh = Some(Instant::now() + Duration::from_secs(300));
    s.schedule_hidden_change();
    let coalesced = s.next_refresh.unwrap();
    assert!(coalesced <= Instant::now() + Duration::from_secs(3));
    s.schedule_hidden_change();
    assert_eq!(s.next_refresh, Some(coalesced));
}

#[test]
fn background_refresh_does_not_read_an_unseen_revision() {
    let mut state = State::default();
    let post = json!({"messageID":"m", "threadID":"t", "revision":1, "disposition":"open"});
    state.snapshot(json!({"messages":[post]}));
    state.selected = Some("m".into());
    state.compact_reader = true;
    let mut revised = post;
    revised["revision"] = json!(2);
    state.snapshot(json!({"messages":[revised]}));
    assert!(
        state.read.is_empty(),
        "a hidden reader must not mark a new revision read"
    );
    poll(&mut state, true, &mut rune::Tx::default());
    assert!(
        state.read.is_empty(),
        "reveal before drawing must not mark the reader"
    );
    state.demo = true;
    let mut runtime = Runtime::new(state, view, (1080., 760.), Env::default());
    runtime.set_live_visible(true);
    runtime.frame(0.);
    runtime.frame(0.);
    assert!(
        runtime.state.read.contains(&("m".into(), 2)),
        "showing the reader must mark the displayed revision"
    );
    assert_eq!(runtime.state.read.len(), 1);
}

#[test]
fn progressive_load_keeps_other_hosts_and_shows_every_message_in_a_thread() {
    let message = |host, id| {
        json!({"messageID":json!([host,"message",id]).to_string(),
        "threadID":json!([host,"thread","shared"]).to_string(),"disposition":"open","revision":1})
    };
    let remote = message("remote", "cached");
    let hidden = json!({"id":remote["messageID"], "revision":1,"until":null});
    let form = json!({"id":json!(["remote","native","q"]).to_string(),"sessionTitle":"Old"});
    let mut s = State::default();
    s.snapshot(
        json!({"messages":[message("local","old"),remote], "triage":[hidden], "forms":[form]}),
    );
    let local = vec![message("local", "new-1"), message("local", "new-2")];
    s.apply_live(
        json!({"sourceID":"local","messages":local,"triage":[]}),
        true,
    );
    assert_eq!(s.rows.len(), 4);
    assert_eq!(s.queue().len(), 3);
    assert!(s.read.is_empty());
    let mut new_form = form;
    new_form["sessionTitle"] = json!("New");
    s.apply_live(
        json!({"completeMessageSources":["local"], "completeFormSources":[],
        "messages":local, "forms":[new_form], "triage":[], "warning":"remote incomplete"}),
        false,
    );
    assert_eq!(s.rows.len(), 4);
    assert_eq!(s.queue().len(), 3);
    assert!(s.rows.iter().any(|r| r["title"] == "New"));
    s.apply_live(json!({"completeMessageSources":["remote","local"], "completeFormSources":["remote","local"],
        "messages":local, "forms":[], "triage":[]}),false);
    assert_eq!(s.queue().len(), 2);
    assert!(s.triage.is_empty());
}

#[test]
fn enter_from_sidebar_scrolls_content_before_editing() {
    for width in [560., 1080.] {
        let mut ui = native_ui();
        ui.set_viewport((width, 640.), 1.);
        let id = ui.state.selected.clone().unwrap();
        ui.update(|s, _| {
            let r = s.rows.iter_mut().find(|r| r["id"] == id).unwrap();
            r["card"] = json!({"kind":"question","brief":"Read the session first."});
            r["body"] = json!(("A long session paragraph.\n\n").repeat(60));
        });
        ui.frame(0.);
        letter(&mut ui, "h");
        press(&mut ui, Key::Right);
        assert_eq!(ui.presented_focus_key(), Some("reader-pane"));
        let top = ui.presented("reader-message").unwrap().0;
        let title = ui.presented("open-session").unwrap().0;
        press(&mut ui, Key::Down);
        assert_eq!(ui.presented("open-session").unwrap().0, title);
        assert!(ui.presented("reader-message").unwrap().0[1] < top[1]);
        assert_eq!(ui.state.selected.as_ref(), Some(&id));
        assert!(!ui.state.editing && !ui.state.selecting_text);
        letter(&mut ui, "i");
        assert!(ui.state.editing);
        press(&mut ui, Key::Escape);
        letter(&mut ui, "h");
        assert_eq!(ui.presented_focus_key(), Some(format!("row-{id}").as_str()));
        press(&mut ui, Key::Enter);
        assert_eq!(ui.presented_focus_key(), Some("reader-pane"));
        assert!(!ui.state.editing);
    }
}

#[test]
fn narrow_window_returns_to_queue_without_archiving_or_answering() {
    let mut ui = native_ui();
    ui.set_viewport((560., 640.), 1.);
    ui.frame(0.);
    tap(&mut ui, "back-queue");
    assert!(ui.find("row-release").is_some());
    tap(&mut ui, "row-verify");
    assert_eq!(ui.state.selected.as_deref(), Some("verify"));
    assert_eq!(ui.presented_focus_key(), Some("reader-pane"));
    assert!(ui.state.triage.is_empty());
}

fn letter(ui: &mut Runtime<State>, key: &str) {
    press(ui, Key::Text(key.into()));
}
fn leader(ui: &mut Runtime<State>) {
    ui.key(KeyEvent {
        key: Key::Text("x".into()),
        mods: Mods {
            ctrl: true,
            ..Default::default()
        },
    });
    ui.frame(0.);
}

#[test]
fn settled_filter_and_shortcut_share_visibility_without_mutating_messages() {
    let mut ui = native_ui();
    ui.update(|s, _| {
        s.sidebar_width = Some(220.);
        s.rows[2]["disposition"] = json!("answered");
    });
    ui.frame(0.);
    assert!(ui.find("row-search").is_none());
    let selected = ui.state.selected.clone();
    let rows = ui.state.rows.clone();
    let button = ui.presented("settled-filter").unwrap().0;
    let archived = ui.presented("hidden-toggle").unwrap().0;
    assert!(archived[0] + archived[2] <= button[0] && button[0] + button[2] <= 220.);
    tap(&mut ui, "settled-filter");
    assert!(ui.find("row-search").is_some());
    assert_eq!(ui.presented("settled-filter").unwrap().0, button);
    letter(&mut ui, "H");
    assert!(ui.find("row-search").is_none());
    assert_eq!(ui.state.selected, selected);
    assert_eq!(ui.state.rows, rows);
    tap(&mut ui, "hidden-toggle");
    assert!(ui.find("settled-filter").is_none());
}

#[test]
fn keyboard_only_navigation_and_triage_have_distinct_scopes() {
    let mut ui = native_ui();
    ui.set_viewport((560., 640.), 1.);
    ui.frame(0.);
    letter(&mut ui, "h");
    letter(&mut ui, "g");
    letter(&mut ui, "j");
    assert_eq!(ui.state.selected.as_deref(), Some("verify"));
    assert!(!ui.state.compact_reader);
    assert!(ui.find("row-verify").is_some());
    letter(&mut ui, "z");
    assert!(ui.find("snooze-0").is_some());
    letter(&mut ui, "G");
    press(&mut ui, Key::Escape);
    assert!(ui.state.triage.is_empty());
    letter(&mut ui, "x");
    letter(&mut ui, "X");
    letter(&mut ui, "g");
    letter(&mut ui, "x");
    assert!(
        ui.state.triage.contains_key("verify"),
        "x must not mean restore"
    );
    letter(&mut ui, "b");
    assert!(!ui.state.triage.contains_key("verify"));
    letter(&mut ui, "X");
    letter(&mut ui, "g");
    let first = ui.state.selected.clone().unwrap();
    letter(&mut ui, "l");
    assert!(ui.state.compact_reader);
    assert_eq!(ui.state.selected.as_deref(), Some(first.as_str()));
    assert!(ui
        .presented_focus_key()
        .is_some_and(|key| !key.starts_with("row-")));
}

#[test]
fn leader_and_help_do_not_leak_commands_into_inbox() {
    let mut ui = native_ui();
    letter(&mut ui, "l");
    leader(&mut ui);
    press(&mut ui, Key::Enter);
    assert!(!ui.state.leader);
    assert!(
        !ui.elements()
            .iter()
            .any(|element| element.key.as_deref() == Some("card-primary") && element.focusable),
        "Return after the leader must not select a choice"
    );
    leader(&mut ui);
    assert!(ui.state.leader);
    letter(&mut ui, "x");
    assert!(!ui.state.leader);
    assert!(ui.state.triage.is_empty());
    leader(&mut ui);
    letter(&mut ui, "2");
    assert!(ui.state.show_projects);
    letter(&mut ui, "?");
    assert!(ui.find("keys").is_some());
    letter(&mut ui, "1");
    letter(&mut ui, "j");
    assert!(ui.state.show_projects);
    press(&mut ui, Key::Escape);
    letter(&mut ui, "1");
    assert!(!ui.state.show_projects);
    assert!(ui.find("keyboard-legend").is_some());
}

#[test]
fn keyboard_unsaved_dialog_never_confirms_on_focus_or_prefix() {
    let mut ui = native_ui();
    ui.update(|s, _| {
        s.close_prompt = true;
        s.quit_after_prompt = true;
    });
    ui.frame(0.);
    letter(&mut ui, "!");
    assert_eq!(ui.presented_focus_key(), Some("discard-close"));
    letter(&mut ui, "x");
    assert!(ui.state.close_prompt && ui.state.triage.is_empty());
    press(&mut ui, Key::Escape);
    assert!(!ui.state.close_prompt);
    assert!(ui.find("row-release").is_some());
}

#[test]
fn keyboard_selection_and_insert_mode_do_not_run_normal_commands() {
    let mut ui = native_ui();
    letter(&mut ui, "V");
    assert!(ui.state.selecting_text);
    assert_eq!(ui.presented_focus_key(), Some("reader-scroll"));
    ui.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            ..Default::default()
        },
    });
    ui.frame(0.);
    assert!(ui
        .selected_text()
        .is_some_and(|text| text.contains("Which build should go to staging?")));
    letter(&mut ui, "x");
    assert!(ui.state.triage.is_empty());
    press(&mut ui, Key::Escape);
    letter(&mut ui, "i");
    assert!(ui.state.editing);
    for key in ["x", "z", "2", "?", "s", "d"] {
        letter(&mut ui, key);
    }
    assert_eq!(ui.presented_focus_key(), Some("reply-release"));
    assert!(
        ui.elements()
            .iter()
            .any(|element| element.key.as_deref() == Some("card-primary") && element.focusable),
        "Typing into an empty reply must make Send available"
    );
    assert!(
        ui.state.triage.is_empty()
            && ui.state.snooze.is_none()
            && !ui.state.show_projects
            && !ui.state.help
    );
    press(&mut ui, Key::Escape);
    assert!(!ui.state.editing);
    letter(&mut ui, "?");
    assert!(ui.state.help);
}

#[test]
fn russian_key_positions_navigate_but_editor_keeps_cyrillic() {
    use rune::PhysicalKeyCode::*;
    let mut ui = native_ui();
    let stroke = |ui: &mut Runtime<State>, text: &str, code, ctrl, shift| {
        ui.key_with(
            KeyEvent {
                key: Key::Text(text.into()),
                mods: Mods {
                    ctrl,
                    shift,
                    ..Default::default()
                },
            },
            code,
            text.chars().next(),
        );
        ui.frame(0.);
    };
    stroke(&mut ui, "ч", KeyX, true, false);
    assert!(ui.state.leader);
    press(&mut ui, Key::Escape);
    stroke(&mut ui, ",", Slash, false, true);
    assert!(ui.state.help);
    press(&mut ui, Key::Escape);
    stroke(&mut ui, "ш", KeyI, false, false);
    stroke(&mut ui, "ы", KeyS, false, false);
    stroke(&mut ui, "ч", KeyX, false, false);
    assert!(ui
        .elements()
        .iter()
        .any(|e| e.text.as_deref() == Some("ыч")));
    assert!(ui.state.triage.is_empty());
    stroke(&mut ui, "ы", KeyS, true, false);
    assert!(!ui
        .elements()
        .iter()
        .any(|e| e.text.as_deref() == Some("Preview only — nothing saved or sent.")));
}

fn command_digit(ui: &mut Runtime<State>, digit: &str) {
    ui.key(KeyEvent {
        key: Key::Text(digit.into()),
        mods: Mods {
            cmd: true,
            logo: true,
            ..Mods::default()
        },
    });
    ui.frame(0.);
}

#[test]
fn command_digits_restore_both_composers_and_drafts() {
    let mut state = State::default();
    fixture(&mut state);
    projects::fixture_sessions(&mut state);
    let selected = state.selected.clone();
    let reply = format!("reply-{}", selected.as_deref().unwrap());
    let followup = "project-followup-demo:ses_builder";
    let mut ui = Runtime::new(state, view, (1080., 800.), Env::default());
    ui.frame(0.);
    ui.update(|_, tx| tx.focus(reply.clone(), false));
    ui.frame(0.);
    letter(&mut ui, "Inbox draft ");
    letter(&mut ui, "2");
    command_digit(&mut ui, "1");
    assert_eq!(ui.presented_focus_key(), Some(reply.as_str()));
    command_digit(&mut ui, "2");
    assert!(ui.state.show_projects);
    ui.update(|_, tx| tx.focus(followup, false));
    ui.frame(0.);
    assert_eq!(ui.presented_focus_key(), Some(followup));
    letter(&mut ui, "1");
    letter(&mut ui, " project draft");
    command_digit(&mut ui, "1");
    assert!(!ui.state.show_projects);
    assert_eq!(ui.state.selected, selected);
    assert_eq!(ui.presented_focus_key(), Some(reply.as_str()));
    assert!(ui
        .elements()
        .iter()
        .any(|e| e.text.as_deref() == Some("Inbox draft 2")));
    command_digit(&mut ui, "2");
    assert_eq!(ui.presented_focus_key(), Some(followup));
    assert!(ui
        .elements()
        .iter()
        .any(|e| e.text.as_deref() == Some("1 project draft")));
}

#[test]
fn command_digits_require_exact_modifiers_and_respect_help() {
    let mut ui = native_ui();
    for (shift, alt, ctrl) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        ui.key(KeyEvent {
            key: Key::Text("2".into()),
            mods: Mods {
                cmd: true,
                shift,
                alt,
                ctrl,
                ..Mods::default()
            },
        });
        ui.frame(0.);
        assert!(!ui.state.show_projects);
    }
    press(&mut ui, Key::Function(1));
    command_digit(&mut ui, "2");
    assert!(ui.state.help && !ui.state.show_projects);
    press(&mut ui, Key::Escape);
    command_digit(&mut ui, "2");
    assert!(ui.state.show_projects);
    command_digit(&mut ui, "1");
    assert!(!ui.state.show_projects);
}

#[test]
fn only_exact_command_enter_sends_from_focused_composers() {
    for (setup, sent) in [
        (
            fixture as fn(&mut State),
            "Preview only — nothing saved or sent.",
        ),
        (fixture_checklist, "Preview only — nothing saved or sent."),
        (fixture_sessions, "Preview · follow-ups are not sent."),
    ] {
        let mut state = State::default();
        setup(&mut state);
        let mut ui = Runtime::new(state, view, (1080., 800.), Env::default());
        ui.frame(0.);
        let preview_sent = |ui: &Runtime<State>| {
            ui.state.notice == sent
                || ui
                    .elements()
                    .iter()
                    .any(|e| e.text.as_deref() == Some(sent))
        };
        let field = if ui.state.show_projects {
            "project-followup-demo:ses_builder".to_owned()
        } else {
            format!("reply-{}", ui.state.selected.as_deref().unwrap())
        };
        ui.update(|_, tx| tx.focus(field.clone(), false));
        ui.frame(0.);
        assert_eq!(ui.presented_focus_key(), Some(field.as_str()));
        letter(&mut ui, "draft");
        press(&mut ui, Key::Enter);
        letter(&mut ui, "second line");
        assert!(ui
            .elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("draft\nsecond line")));
        assert!(!preview_sent(&ui), "plain Enter is a newline");

        for (key, mods) in [
            (
                Key::Text("s".into()),
                Mods {
                    ctrl: true,
                    ..Mods::default()
                },
            ),
            (
                Key::Enter,
                Mods {
                    cmd: true,
                    shift: true,
                    ..Mods::default()
                },
            ),
            (
                Key::Enter,
                Mods {
                    cmd: true,
                    alt: true,
                    ..Mods::default()
                },
            ),
            (
                Key::Enter,
                Mods {
                    cmd: true,
                    ctrl: true,
                    ..Mods::default()
                },
            ),
        ] {
            ui.key(KeyEvent { key, mods });
            ui.frame(0.);
            assert!(!preview_sent(&ui), "{mods:?} must not send");
        }
        ui.key(KeyEvent {
            key: Key::Enter,
            mods: Mods {
                cmd: true,
                logo: true,
                ..Mods::default()
            },
        });
        ui.frame(0.);
        assert!(
            preview_sent(&ui),
            "Cmd+Enter must reach Send with text focus"
        );
    }
}

#[test]
fn shortcuts_wrap_inside_the_dialog_in_both_workspaces() {
    for width in [360., 1080.] {
        for project in [false, true] {
            let mut ui = native_ui();
            ui.set_viewport((width, 680.), 1.);
            if project {
                letter(&mut ui, "2");
            }
            press(&mut ui, Key::Function(1));
            let [x, _, w, _] = ui.presented("keys-scroll").unwrap().0;
            for el in ui
                .elements()
                .iter()
                .filter(|e| e.path.contains("keys-scroll") && e.text.is_some())
            {
                assert!(
                    el.rect[0] >= x - 1. && el.rect[0] + el.rect[2] <= x + w + 1.,
                    "{:?} outside shortcut list at {width} pt",
                    el.text
                );
            }
        }
    }
}

#[test]
fn rendered_keyboard_help_shows_command_enter_for_send() {
    let mut ui = native_ui();
    letter(&mut ui, "i");
    letter(&mut ui, "Ready to send");
    press(&mut ui, Key::Escape);
    assert!(ui.find("keyboard-help").is_none());
    tap(&mut ui, "footer-keys");
    assert!(ui.find("keys").is_some());
    let dialog = ui.presented("keys").unwrap().0;
    let footer = ui.presented("keyboard-legend").unwrap().0;
    assert!(dialog[1] + dialog[3] <= footer[1]);
    press(&mut ui, Key::Escape);
    press(&mut ui, Key::Function(1));
    assert!(ui.find("keys").is_some());
    let elements = ui.elements();
    assert!(elements
        .iter()
        .any(|e| e.text.as_deref() == Some("Send if ready")));
    assert!(elements.iter().any(|e| e.text.as_deref() == Some("⌘↩")));
    assert!(elements.iter().any(|e| e.text.as_deref() == Some("⌘1/⌘2/⌘3")));
    assert!(!elements.iter().any(|e| e.text.as_deref() == Some("s")));
    assert!(!elements.iter().any(|e| {
        e.text
            .as_deref()
            .is_some_and(|text| text.contains("Ctrl-S"))
    }));
}

/// How a cross-tab control is activated in the jump test.
#[derive(Clone, Copy, Debug)]
enum Activate {
    Pointer,
    Return,
    Shortcut(&'static str),
}

/// Activates `key` and renders exactly one frame, as the window would.
fn activate(ui: &mut Runtime<State>, key: &str, how: Activate) {
    match how {
        Activate::Pointer => tap(ui, key),
        Activate::Return | Activate::Shortcut(_) => {
            let target = key.to_owned();
            ui.update(move |_, tx| tx.focus(target, true));
            ui.frame(0.);
            ui.frame(2.);
            press(
                ui,
                match how {
                    Activate::Shortcut(letter) => Key::Text(letter.into()),
                    _ => Key::Enter,
                },
            );
        }
    }
}

/// The frame just rendered is already the final one: nothing leaves, moves or
/// fades, and letting every animation run to its end changes no element.
fn assert_landed(ui: &mut Runtime<State>, what: &str) {
    let shown = |ui: &Runtime<State>| -> Vec<(String, [f32; 4], f32)> {
        ui.elements()
            .into_iter()
            .map(|e| (e.path, e.rect, e.opacity))
            .collect()
    };
    for e in ui.elements() {
        assert!(!e.exiting, "{what}: {} is still fading out", e.path);
        assert!(!e.moving, "{what}: {} is still moving", e.path);
        // Drawn rects snap to device pixels; only a real distance is motion.
        let off = (0..4)
            .map(|i| (e.rect[i] - e.target[i]).abs())
            .fold(0., f32::max);
        assert!(off < 0.5, "{what}: {} is {off} pt from its place", e.path);
    }
    let first = shown(ui);
    ui.frame(2.);
    ui.frame(2.);
    let settled = shown(ui);
    for (a, b) in first.iter().zip(&settled) {
        assert_eq!(a, b, "{what}: the first frame is not the settled frame");
    }
    assert_eq!(
        first.len(),
        settled.len(),
        "{what}: elements changed after the first frame"
    );
}

#[test]
fn cross_tab_jumps_land_on_the_first_frame_like_the_tab_control() {
    let shows = |ui: &Runtime<State>, key: &str| ui.find(key).is_some();
    let modes = [
        (Activate::Pointer, Activate::Pointer, Activate::Pointer),
        (Activate::Return, Activate::Return, Activate::Return),
        (
            Activate::Return,
            Activate::Shortcut("p"),
            Activate::Shortcut("l"),
        ),
    ];
    for (width, (how, visit, open)) in [560., 1080.]
        .into_iter()
        .flat_map(|width| modes.map(|mode| (width, mode)))
    {
        let mut state = State::default();
        fixture(&mut state);
        state.select("verify".into());
        // Projects starts on another project, so the jump must also select.
        projects::open_path(&mut state, "projects/release-demo");
        let mut ui = Runtime::new(state, view, (width, 760.), Env::default());
        ui.frame(0.);
        ui.frame(2.);

        // The reference: the tab control itself.
        activate(&mut ui, "projects-tab", how);
        assert!(ui.state.show_projects, "{how:?}");
        assert!(!shows(&ui, "project-request-review"), "{how:?}");
        assert_landed(&mut ui, &format!("{width} {how:?} Projects tab"));
        activate(&mut ui, "inbox-tab", how);
        assert!(!ui.state.show_projects, "{how:?}");
        assert_landed(&mut ui, &format!("{width} {how:?} Inbox tab"));

        // Inbox card's project → that project in Projects.
        activate(&mut ui, "project-link", visit);
        assert!(ui.state.show_projects, "{visit:?}");
        assert!(shows(&ui, "project-work-needs-you"), "{visit:?}");
        assert!(shows(&ui, "project-request-review"), "{visit:?}");
        assert!(!shows(&ui, "reader-pane"), "{visit:?}");
        assert_landed(&mut ui, &format!("{width} {visit:?} project link"));

        // Project's "Needs you" row → that card selected in the Inbox.
        activate(&mut ui, "project-request-review", open);
        assert!(!ui.state.show_projects, "{open:?}");
        assert_eq!(ui.state.selected.as_deref(), Some("review"), "{open:?}");
        assert!(shows(&ui, "reader-pane"), "{open:?}");
        assert!(shows(&ui, "displayed-review-1"), "{open:?}");
        assert!(!shows(&ui, "project-work-needs-you"), "{open:?}");
        assert_landed(&mut ui, &format!("{width} {open:?} Needs you row"));
    }
}

#[test]
fn keyboard_light_follows_the_control_without_moving_rows() {
    let mut state = State::default();
    fixture(&mut state);
    state.window_visible = true;
    state.window_focused = true;
    let mut ui = Runtime::new(state, view, (1080., 760.), Env::default());
    ui.frame(0.);
    let row = |ui: &Runtime<State>| ui.elements().into_iter()
        .find(|e| e.key.as_deref() == Some("row-release")).unwrap();
    let before = row(&ui);
    ui.update(|_, tx| tx.focus("row-release", true));
    ui.frame(0.);
    assert_eq!(row(&ui).rect, before.rect);
    assert!(row(&ui).loop_phase.is_some());
    ui.update(|_, tx| tx.focus("refresh", false));
    ui.frame(0.);
    assert_eq!(ui.state.focus_light.as_deref(), Some("refresh"));
    ui.frame(0.25);
    assert!(ui.presented_pose("row-release").unwrap().shadows().is_empty());
    assert!(ui.presented_pose("refresh").unwrap().shadows().iter().any(|shadow| shadow.inset));
}

#[test]
fn bitcount_sections_keep_one_size_and_trailing_edge_without_waiting() {
    for width in [220., 267., 420.] {
        for scale in [1., 2.] {
            let mut ui = Runtime::new(
                width,
                |&width, _| {
                    rune::col()
                        .w(width)
                        .px(16.)
                        .child(crate::graphite::section(
                            "Requests",
                            1,
                            crate::graphite::META,
                            0,
                            None,
                        ))
                        .child(crate::graphite::section(
                            "Updates",
                            123,
                            crate::graphite::META,
                            0,
                            None,
                        ))
                        .child(crate::graphite::section(
                            "Settled",
                            3,
                            crate::graphite::META,
                            0,
                            None,
                        ))
                },
                (width, 160.),
                Env::new(false, scale),
            );
            ui.add_font(&include_bytes!("../../assets/BitcountGridSingle.ttf")[..]);
            ui.frame(0.);
            let elements = ui.elements();
            for label in ["REQUESTS", "01", "UPDATES", "123", "SETTLED", "03"] {
                let item = elements
                    .iter()
                    .find(|e| e.text.as_deref() == Some(label))
                    .unwrap();
                let style = item.text_style.as_ref().unwrap();
                assert_eq!(
                    (style.size, style.tracking, style.line_height),
                    (15., 0.5, 24.),
                    "{label} at {width}"
                );
                assert!(!item.text_cut);
                if label.starts_with(|c: char| c.is_ascii_digit()) {
                    assert_eq!(item.rect[0] + item.rect[2], width - 16.);
                }
            }
        }
    }
}
#[test]
fn bitcount_sections_fit_three_digits_and_keep_the_create_slot() {
    fn scene(_: &(), _: &mut rune::Cx<()>) -> rune::El {
        use crate::graphite::{META, section};
        rune::col()
            .w(220.)
            .px(16.)
            .child(section("Waiting for you", 123, META, 0, None))
            .child(section("Forgotten", 123, META, 0, None).child(rune::el().w(32.).key("plus")))
            .child(section("Needs you", 1, META, 0, None))
    }
    let mut ui = Runtime::new((), scene, (220., 180.), Env::new(true, 2.));
    ui.add_font(&include_bytes!("../../assets/BitcountGridSingle.ttf")[..]);
    ui.frame(0.);
    let elements = ui.elements();
    let counts: Vec<_> = elements
        .iter()
        .filter(|e| e.text.as_deref() == Some("123"))
        .collect();
    assert_eq!(counts.len(), 2);
    assert_eq!(counts[0].rect[0] + counts[0].rect[2], 204.);
    let plus = ui.presented("plus").unwrap().0;
    assert_eq!(plus[0] + plus[2], 204.);
    assert_eq!(counts[1].rect[0] + counts[1].rect[2], plus[0] - 4.);
    for item in elements.iter().filter(|e| e.text.is_some()) {
        assert!(!item.text_cut);
        assert_eq!(item.text_style.as_ref().unwrap().size, 15.);
    }
}
