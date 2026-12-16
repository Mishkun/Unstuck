use super::*;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

const TABS: [(&str, &str, &str); 3] = [
    ("inbox-tab", "Inbox", "⌘1"),
    ("projects-tab", "Projects", "⌘2"),
    ("sessions-tab", "Sessions", "⌘3"),
];

fn runtime(width: f32, dark: bool) -> Runtime<State> {
    let mut state = State::default();
    fixture(&mut state);
    state.sidebar_width = Some(220.);
    let mut ui = Runtime::new(state, view, (width, 760.), Env::new(dark, 1.));
    ui.frame(0.);
    ui
}

fn press(ui: &mut Runtime<State>, key: Key, cmd: bool) {
    ui.key(KeyEvent {
        key,
        mods: Mods {
            cmd,
            logo: cmd,
            ..Mods::default()
        },
    });
    ui.frame(0.);
}

fn accessible<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node["key"] == key {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|child| accessible(child, key))
}

fn assert_selected(ui: &Runtime<State>, active: &str) {
    let tree = ui.accessibility_json();
    let list = accessible(&tree, "workspace-tabs").unwrap();
    assert_eq!(list["role"], "tab-list");
    for (key, name, shortcut) in TABS {
        let tab = accessible(list, key).unwrap();
        assert_eq!(tab["role"], "tab");
        assert_eq!(tab["name"], name);
        assert_eq!(tab["shortcut"], shortcut);
        let selected = tab["states"]
            .as_array()
            .is_some_and(|s| s.iter().any(|v| v == "selected"));
        assert_eq!(selected, key == active, "{key}");
    }
}

#[test]
fn icon_tabs_align_and_fit_the_minimum_sidebar_and_compact_toolbar() {
    for width in [360., 1080.] {
        for dark in [false, true] {
            let mut ui = runtime(width, dark);
            let elements = ui.elements();
            assert!(
                !elements
                    .iter()
                    .any(|e| e.key.as_deref() == Some("titlebar-brand"))
            );
            assert!(
                !elements
                    .iter()
                    .any(|e| e.path.contains("window-tabs") && e.text.is_some())
            );
            let frames = TABS.map(|(key, _, _)| ui.presented(key).unwrap().0);
            let [x, y, w, h] = frames[0];
            assert_eq!(x, if cfg!(target_os = "macos") { 86. } else { 16. });
            assert!(w >= 28. && h >= 28.);
            assert!(frames[2][0] + w <= 220.);
            assert!(frames[2][0] + w <= ui.presented("refresh").unwrap().0[0]);
            for (i, (key, name, shortcut)) in TABS.into_iter().enumerate() {
                let [left, top, width, height] = frames[i];
                assert_eq!([top, width, height], [y, w, h]);
                if i > 0 {
                    assert!(left >= frames[i - 1][0] + w);
                }
                let (x, y) = ui.find(key).unwrap();
                ui.pointer_move(x, y);
                ui.frame(0.);
                ui.frame(2.);
                let help = format!("{name} ({shortcut})");
                assert_eq!(ui.help_tooltip().map(|(text, _)| text), Some(help.as_str()));
                ui.pointer_down(x, y);
                ui.pointer_up(x, y);
                ui.frame(0.);
                assert_selected(&ui, key);
                assert_eq!(TABS.map(|(k, _, _)| ui.presented(k).unwrap().0), frames);
            }
            assert!(ui.find("sessions-panes").is_some());
            assert_eq!(ui.find("sidebar-divider").is_some(), width >= 740.);
            assert!(ui.find("thread-actions").is_none());
        }
    }
}

#[test]
fn focused_tab_is_distinct_from_selection_until_return() {
    let mut ui = runtime(1080., false);
    ui.update(|_, tx| tx.focus("sessions-tab", true));
    ui.frame(0.);
    assert_eq!(ui.presented_focus_key(), Some("sessions-tab"));
    assert_selected(&ui, "inbox-tab");
    press(&mut ui, Key::Enter, false);
    assert_selected(&ui, "sessions-tab");
    press(&mut ui, Key::Text("1".into()), false);
    assert_selected(&ui, "inbox-tab");
    press(&mut ui, Key::Text("3".into()), false);
    assert_selected(&ui, "sessions-tab");
}

#[test]
fn command_three_preserves_drafts_and_respects_the_help_dialog() {
    let mut ui = runtime(1080., true);
    press(&mut ui, Key::Text("i".into()), false);
    press(&mut ui, Key::Text("3".into()), false);
    assert_eq!(ui.presented_focus_key(), Some("reply-release"));
    press(&mut ui, Key::Text("3".into()), true);
    assert_selected(&ui, "sessions-tab");
    let selected = ui.state.selected.clone();
    press(&mut ui, Key::Text("x".into()), false);
    press(&mut ui, Key::Text("z".into()), false);
    assert!(ui.state.triage.is_empty() && ui.state.snooze.is_none());
    assert_eq!(ui.state.selected, selected);
    press(&mut ui, Key::Function(1), false);
    assert!(
        ui.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("⌘1/⌘2/⌘3"))
    );
    press(&mut ui, Key::Text("2".into()), true);
    assert!(ui.state.help && ui.state.show_sessions);
    press(&mut ui, Key::Escape, false);
    press(&mut ui, Key::Command('2'), true);
    assert_selected(&ui, "projects-tab");
    press(&mut ui, Key::Text("1".into()), true);
    assert_selected(&ui, "inbox-tab");
    assert_eq!(ui.presented_focus_key(), Some("reply-release"));
    assert!(ui.elements().iter().any(|e| e.text.as_deref() == Some("3")));
}

#[test]
fn workspace_icons_keep_square_ink_corners_and_flat_ends() {
    let mut s = State::default();
    fixture(&mut s);
    let mut ui = Runtime::new(s, view, (1080., 760.), Env::new(false, 2.));
    ui.frame(0.);
    let mut missing = vec![];
    for (key, y) in [
        ("inbox-tab", 27usize),
        ("projects-tab", 4),
        ("sessions-tab", 4),
    ] {
        if key == "inbox-tab" {
            press(&mut ui, Key::Text("2".into()), true);
        } else if key == "projects-tab" {
            press(&mut ui, Key::Text("1".into()), true);
        }
        let pixels = ui.capture_subtree_pixels(key).unwrap();
        let (width, height, rgba) = pixels.to_rgba().unwrap();
        let left = (width as usize - 32) / 2;
        let top = (height as usize - 32) / 2;
        let alpha = |x: usize, y: usize| rgba[((top + y) * width as usize + left + x) * 4 + 3];
        // At Retina scale the corner reaches the same column as the vertical edge.
        assert_eq!(alpha(0, y), 0);
        let corner = alpha(2, y);
        if corner < 210 {
            missing.push((key, corner));
        }
        if key == "sessions-tab" {
            // The rear bubble starts at x=12; a round cap spills to its left.
            assert!(alpha(23, 12) < 15);
            assert!(alpha(24, 12) > 210);
        }
    }
    assert!(
        missing.is_empty(),
        "rounded or clipped corners: {missing:?}"
    );
}
