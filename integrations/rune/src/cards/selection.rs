use super::*;

/// Apply to the reader's outer content container, excluding the reply composer.
/// Rune routes right-click, Menu and Shift+F10 to this handler. Caret browsing
/// supports keyboard selection; the native popup supports arrows/Return/Escape.
pub(crate) fn reader_selection(reader: El) -> El {
    reader
        .selection_group(true)
        .caret_browsing(true)
        .on_selection_change(|s: &mut State, change, tx| {
            if change.dragging() {
                return;
            }
            tx.instant();
            s.cards.reader_quote = change
                .selection()
                .filter(|selection| !selection.text().is_empty())
                .and_then(|selection| {
                    s.selected
                        .clone()
                        .map(|id| (id, selection.text().to_owned()))
                });
        })
        .on_secondary_press(|s: &mut State, p, tx| {
            let Some(selection) = tx.text_selection().filter(|v| !v.text().is_empty()) else {
                return;
            };
            let quote = selection.text().to_owned();
            let Some(id) = s.selected.clone() else { return };
            let enabled = quote_available(s, &id);
            let menu = rune::PopupMenu::new()
                .item(rune::PopupItem::new("copy", "Copy"))
                .item(rune::PopupItem::new("quote", "Quote in private reply").enabled(enabled));
            tx.popup_menu(
                menu,
                (p.x, p.y),
                move |s: &mut State, picked, tx| match picked {
                    Some("copy") => tx.copy(&quote),
                    Some("quote") if s.selected.as_deref() == Some(id.as_str()) => {
                        if insert_quote(s, &id, &quote) {
                            tx.clear_text_selection();
                            tx.focus(format!("reply-{id}"), true);
                        }
                    }
                    _ => {}
                },
            );
        })
}

/// Mounted by footer above the composer. Keeps selection/focus on mouse-down,
/// so clicking cannot unmount the toolbar before its mouse-up action.
pub(super) fn quote_toolbar(s: &State) -> Option<El> {
    let (id, quote) = s.cards.reader_quote.as_ref()?;
    if s.selected.as_ref() != Some(id) || !quote_available(s, id) {
        return None;
    }
    let (id, quote) = (id.clone(), quote.clone());
    Some(
        row().w_full().child(
            button("Quote in reply", false, |_| {})
                .key("reader-quote")
                .keeps_text_selection()
                .fill(paint(SELECTED))
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    if s.selected.as_ref() == Some(&id) && insert_quote(s, &id, &quote) {
                        s.cards.reader_quote = None;
                        tx.clear_text_selection();
                        tx.focus(format!("reply-{id}"), true);
                    }
                }),
        ),
    )
}

fn quote_available(s: &State, id: &str) -> bool {
    let Some(row) = s.rows.iter().find(|row| str_at(row, "id") == id) else {
        return false;
    };
    let Some(e) = s.cards.entries.get(id) else {
        return false;
    };
    !native(row)
        && !e.busy
        && !e.settled
        && !e.uncertain
        && !(str_at(row, "priority") == "ack" && str_at(row, "disposition") == "open")
        && (str_at(&row["card"], "kind") != "checklist" || e.followup)
}

fn insert_quote(s: &mut State, id: &str, quote: &str) -> bool {
    if quote.is_empty() || !quote_available(s, id) {
        return false;
    }
    let e = entry(s, id);
    // Append rather than replace any selected draft text. Quote each line so a
    // multiline selection cannot accidentally become unquoted reply prose.
    if !e.text.text.is_empty() {
        e.text.text.push_str("\n\n");
    }
    for line in quote.lines() {
        e.text.text.push_str("> ");
        e.text.text.push_str(line);
        e.text.text.push('\n');
    }
    e.text.text.push('\n');
    let end = e.text.text.len();
    e.text.set_selection(end, end);
    changed(s, id);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_mouse_selection_exposes_quote_and_click_preserves_draft() {
        let mut s = State::default();
        crate::ui::fixture(&mut s);
        let id = s.selected.clone().unwrap();
        entry(&mut s, &id).text = edit("existing private draft");
        let mut ui =
            rune::Runtime::new(s, crate::ui::view, (1080., 760.), rune::Env::new(false, 1.));
        ui.frame(0.);
        let text = ui
            .elements()
            .into_iter()
            .find(|e| {
                e.role == "text"
                    && e.text
                        .as_deref()
                        .is_some_and(|t| t.starts_with("Build 184 passed"))
            })
            .expect("reader brief");
        let [x, y, _, _] = text.rect;
        ui.pointer_down(x + 2., y + 10.);
        ui.pointer_move(x + 130., y + 10.);
        ui.pointer_up(x + 130., y + 10.);
        ui.frame(0.);
        ui.frame(1. / 60.);
        let selected = ui.selected_text().expect("mouse selection");
        let (x, y) = ui.find("reader-quote").expect("visible quote toolbar");
        ui.pointer_down(x, y);
        ui.frame(0.);
        assert!(
            ui.find("reader-quote").is_some(),
            "toolbar survives mouse-down"
        );
        ui.pointer_up(x, y);
        ui.frame(0.);
        let e = &ui.state.cards.entries[&id];
        assert_eq!(
            e.text.text,
            format!("existing private draft\n\n> {selected}\n\n")
        );
        assert!(!e.settled && !e.busy);
        assert!(ui.find("reader-quote").is_none());
    }

    #[test]
    fn reader_markdown_selection_and_keyboard_popup_quote_end_to_end() {
        fn view(s: &State, cx: &mut Cx<State>) -> El {
            col()
                .w_full()
                .child(reader_selection(
                    col()
                        .key("reader")
                        .w_full()
                        .focusable(true)
                        .child(markdown_title("A **title**", None))
                        .child(markdown("Body with *emphasis*.", None))
                        .child(markdown("History with `code`.", None)),
                ))
                .child(footer(s, true, cx))
        }
        let mut s = State::default();
        crate::ui::fixture(&mut s);
        let id = s.selected.clone().unwrap();
        let mut ui = rune::Runtime::new(s, view, (720., 760.), rune::Env::new(false, 1.));
        ui.frame(0.);
        ui.update(|_, tx| {
            tx.focus("reader", true);
            tx.select_all_text("reader");
        });
        ui.frame(0.);
        let selected = ui.selected_text().unwrap();
        assert!(
            selected.contains("title") && selected.contains("Body") && selected.contains("History"),
            "{selected}"
        );
        ui.key(rune::KeyEvent {
            key: rune::Key::Function(10),
            mods: rune::Mods {
                shift: true,
                ..Default::default()
            },
        });
        ui.frame(0.);
        assert!(
            ui.popup_menu().is_some(),
            "Shift+F10 must expose selection popup"
        );
        ui.resolve_popup(Some("quote")).unwrap();
        ui.frame(0.);
        let e = &ui.state.cards.entries[&id];
        assert!(e.text.text.starts_with("> A title"));
        assert!(e.text.text.contains("> History with code."));
        assert!(!e.settled && !e.busy);
        assert_eq!(
            ui.presented_focus_key(),
            Some(format!("reply-{id}").as_str())
        );
    }

    #[test]
    fn quote_preserves_selected_draft_and_never_sends() {
        let mut s = State::default();
        crate::ui::fixture(&mut s);
        let id = s.selected.clone().unwrap();
        entry(&mut s, &id).text = edit("existing draft");
        entry(&mut s, &id).text.set_selection(0, 8);
        assert!(insert_quote(&mut s, &id, "first line\nsecond line"));
        let e = &s.cards.entries[&id];
        assert_eq!(
            e.text.text,
            "existing draft\n\n> first line\n> second line\n\n"
        );
        assert_eq!(e.generation, 1);
        assert!(!e.settled && !e.busy);
        assert!(s.cards.pending.is_empty());
        entry(&mut s, &id).settled = true;
        assert!(!insert_quote(&mut s, &id, "cannot change sent reply"));
    }
}
