use super::{State, SURFACE_KEY};
use browser_pane::{BrowserHost, EmbedKeyOutcome};
use rune::{Ime, Key, KeyEvent, Tx};

pub(crate) fn ime(s: &mut State, ime: &Ime, tx: &mut Tx) -> bool {
    let Some((host, tab)) = focused_tab(s, tx) else {
        return false;
    };
    if host.send_tab_ime(tab, ime) {
        tx.live_only();
        return true;
    }
    false
}

pub(super) fn key_up(s: &mut State, tab: u64, event: &KeyEvent, tx: &mut Tx) -> bool {
    let host = &mut s.sidekick_browser.host;
    if cfg!(target_os = "macos")
        && host
            .tab(tab)
            .is_some_and(|tab| !tab.prompts.has_blocking_modal())
        && let Some(params) = named_event(event, false)
    {
        // Never send the broken native release, even if the CDP call cannot be queued.
        let _ = host.send_cdp(tab, "Input.dispatchKeyEvent", params, None);
    } else if host.embed_key(tab, event, false) == EmbedKeyOutcome::Ignored {
        return false;
    }
    tx.live_only();
    true
}

pub(super) fn repeat(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !cfg!(target_os = "macos") || !tx.key_repeat() {
        return false;
    }
    let Some((host, tab)) = focused_tab(s, tx) else {
        return false;
    };
    let Some(params) = named_event(event, true) else {
        return false;
    };
    // Keep the first press on the native surface path, including its user-gesture
    // bookkeeping. The pinned macOS engine translates zero-character named releases
    // into a second keydown. Its native wire also has no repeat bit.
    if host
        .send_cdp(tab, "Input.dispatchKeyEvent", params, None)
        .is_err()
    {
        return false; // The native repeat can still edit if CDP is unavailable.
    }
    tx.live_only();
    true
}

fn focused_tab<'a>(s: &'a mut State, tx: &Tx) -> Option<(&'a mut BrowserHost, u64)> {
    if tx.focused() != Some(SURFACE_KEY) {
        return None;
    }
    let browser = &mut s.sidekick_browser;
    let tab = browser.active()?.tab.ok()?;
    if browser.host.tab(tab)?.prompts.has_blocking_modal() {
        return None;
    }
    Some((&mut browser.host, tab))
}

fn named_event(event: &KeyEvent, repeat: bool) -> Option<serde_json::Value> {
    let (name, windows) = match event.key {
        Key::Backspace => ("Backspace", 0x08),
        // Shift+Delete is handled as Cut by the browser host.
        Key::Delete if !event.mods.shift => ("Delete", 0x2e),
        Key::Tab => ("Tab", 0x09),
        Key::Escape => ("Escape", 0x1b),
        Key::Left => ("ArrowLeft", 0x25),
        Key::Right => ("ArrowRight", 0x27),
        Key::Up => ("ArrowUp", 0x26),
        Key::Down => ("ArrowDown", 0x28),
        Key::Home => ("Home", 0x24),
        Key::End => ("End", 0x23),
        Key::PageUp => ("PageUp", 0x21),
        Key::PageDown => ("PageDown", 0x22),
        // The native host ignores Alt+Fn. CDP reserves Shift+F10 for the
        // context menu, so leave that chord on the native path too.
        Key::Function(n @ 1..=12) if !event.mods.alt && !(n == 10 && event.mods.shift) => {
            const NAMES: [&str; 12] = [
                "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
            ];
            (NAMES[usize::from(n - 1)], 0x70 + n - 1)
        }
        _ => return None,
    };
    let mods = browser_pane::protocol::pack_mods(event.mods);
    use browser_pane::protocol::{MOD_ALT, MOD_CMD, MOD_CTRL, MOD_SHIFT};
    // DevTools uses a different bit order from the engine's native wire.
    let modifiers = ((mods & MOD_SHIFT) << 3)
        | (mods & MOD_CTRL)
        | ((mods & MOD_ALT) >> 2)
        | ((mods & MOD_CMD) >> 1);
    Some(serde_json::json!({
        "type": if repeat { "rawKeyDown" } else { "keyUp" },
        "key": name,
        "code": name,
        "windowsVirtualKeyCode": windows,
        "modifiers": modifiers,
        "autoRepeat": repeat,
    }))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use rune::Mods;

    #[test]
    fn editing_releases_and_repeats_are_allowed_with_native_modifiers() {
        let held = Mods {
            shift: true,
            ctrl: true,
            alt: true,
            cmd: true,
            logo: true,
        };
        for (key, name) in [
            (Key::Backspace, "Backspace"),
            (Key::Tab, "Tab"),
            (Key::Escape, "Escape"),
            (Key::Left, "ArrowLeft"),
            (Key::Right, "ArrowRight"),
            (Key::Up, "ArrowUp"),
            (Key::Down, "ArrowDown"),
            (Key::Home, "Home"),
            (Key::End, "End"),
            (Key::PageUp, "PageUp"),
            (Key::PageDown, "PageDown"),
        ] {
            let event = KeyEvent { key, mods: held };
            for (repeat, phase) in [(false, "keyUp"), (true, "rawKeyDown")] {
                let params = named_event(&event, repeat).unwrap();
                assert_eq!(params["type"], phase);
                assert_eq!(params["key"], name);
                assert_eq!(params["code"], name);
                assert_eq!(params["modifiers"], 15);
                assert_eq!(params["autoRepeat"], repeat);
                browser_pane::policy::check_cdp("Input.dispatchKeyEvent", &params, true).unwrap();
            }
        }
    }

    #[test]
    fn function_keys_match_native_names_and_leave_reserved_chords_alone() {
        for n in 1..=12 {
            let event = KeyEvent {
                key: Key::Function(n),
                mods: Mods::default(),
            };
            for repeat in [false, true] {
                let params = named_event(&event, repeat).unwrap();
                assert_eq!(params["key"], format!("F{n}"));
                assert_eq!(params["code"], format!("F{n}"));
                assert_eq!(params["windowsVirtualKeyCode"], 0x70 + n - 1);
                browser_pane::policy::check_cdp("Input.dispatchKeyEvent", &params, true).unwrap();
            }
        }
        for (n, mods) in [
            (
                1,
                Mods {
                    alt: true,
                    ..Mods::default()
                },
            ),
            (
                10,
                Mods {
                    shift: true,
                    ..Mods::default()
                },
            ),
            (13, Mods::default()),
        ] {
            let event = KeyEvent {
                key: Key::Function(n),
                mods,
            };
            assert!(named_event(&event, false).is_none());
            assert!(named_event(&event, true).is_none());
        }
    }

    #[test]
    fn preserves_enter_text_and_clipboard_routing() {
        let plain = Mods::default();
        let shift = Mods {
            shift: true,
            ..plain
        };
        let delete = named_event(
            &KeyEvent {
                key: Key::Delete,
                mods: plain,
            },
            false,
        )
        .unwrap();
        assert_eq!(delete["key"], "Delete");
        assert_eq!(delete["windowsVirtualKeyCode"], 46);
        for (key, mods) in [
            (Key::Delete, shift),
            (Key::Enter, plain),
            (Key::Text("ф".into()), plain),
            (Key::Command('v'), plain),
        ] {
            assert!(named_event(&KeyEvent { key, mods }, false).is_none());
        }
    }
}
