use super::*;

fn image() -> Value {
    json!({"id":"first","name":"fixture.png","mime":"image/png","data":"fixture-bytes"})
}

#[test]
fn restored_images_enable_attachment_only_send_and_discard_clears_them() {
    let mut s = State::default();
    crate::ui::fixture(&mut s);
    let id = s.selected.clone().unwrap();
    let e = entry(&mut s, &id);
    e.generation = 0;
    let revision = e.revision;
    s.cards.pending.insert(
        42,
        Pending {
            draft_id: s.cards.entries[&id].request_id.clone(),
            target: id.clone(),
            generation: 0,
            revision,
            mutation: false,
            step: None,
        },
    );
    received(
        &mut s,
        42,
        "draft.get",
        Ok(json!({"text":"\u{fffc}","kind":"followup","requestID":"image-id","images":[image()]})),
    );
    let e = &s.cards.entries[&id];
    assert_eq!(draft(e)["images"], json!([image()]));
    assert!(can_send(s.selected_row().unwrap(), e));
    s.cards.pending.insert(
        43,
        Pending {
            draft_id: s.cards.entries[&id].request_id.clone(),
            target: id.clone(),
            generation: 0,
            revision,
            mutation: true,
            step: None,
        },
    );
    received(&mut s, 43, "reply", Ok(json!({"status":"admitted"})));
    assert_eq!(composer::count(&s.cards.entries[&id]), 0);
    assert!(!can_send(s.selected_row().unwrap(), &s.cards.entries[&id]));
    composer::restore(
        entry(&mut s, &id),
        &json!({"text":"\u{fffc}","images":[image()]}),
    );
    assert!(can_send(s.selected_row().unwrap(), &s.cards.entries[&id]));
    s.cards.pending.insert(
        44,
        Pending {
            draft_id: s.cards.entries[&id].request_id.clone(),
            target: id.clone(),
            generation: 0,
            revision,
            mutation: true,
            step: None,
        },
    );
    received(&mut s, 44, "draft.discard", Ok(Value::Null));
    assert_eq!(composer::count(&s.cards.entries[&id]), 0);
}

#[test]
fn native_remove_control_removes_only_selected_image_without_sending() {
    for size in [(1080., 760.), (560., 740.)] {
        let mut state = State::default();
        crate::ui::fixture(&mut state);
        let id = state.selected.clone().unwrap();
        let e = entry(&mut state, &id);
        composer::restore(
            e,
            &json!({"text":"See \u{fffc} and \u{fffc}","images":[
                image(), {"id":"second","name":"second.png","mime":"image/png","data":"second"}
            ]}),
        );
        e.text.set_selection(4, 15);
        let mut ui = rune::Runtime::new(state, crate::ui::view, size, rune::Env::default());
        ui.frame(0.);
        let key = format!("reply-{id}");
        ui.update(|_, tx| tx.focus(key, false));
        ui.frame(1. / 60.);
        ui.frame(1. / 60.);
        assert!(ui.find("card-attach-images").is_some());
        let ([_, _, width, height], _) = ui.presented("reply-image-remove-first").unwrap();
        assert!(width >= 28. && height >= 28.);
        let (x, y) = ui.find("reply-image-remove-first").unwrap();
        ui.pointer_down(x, y);
        ui.frame(1. / 60.);
        assert!(ui.state.cards.entries[&id].text.focused);
        assert!(ui.presented("reply-image-remove-first").is_some());
        ui.pointer_up(x, y);
        ui.frame(1. / 60.);
        let e = &ui.state.cards.entries[&id];
        assert_eq!(composer::count(e), 1);
        assert_eq!(draft(e)["images"][0]["name"], "second.png");
        assert!(!e.settled);
        assert_eq!(e.generation, 1);
        assert!(ui.state.cards.pending.is_empty());
        ui.key(rune::KeyEvent {
            key: rune::Key::Command('z'),
            mods: rune::Mods {
                cmd: true,
                logo: true,
                ..Default::default()
            },
        });
        ui.frame(1. / 60.);
        let e = &ui.state.cards.entries[&id];
        assert_eq!(draft(e)["text"], "See \u{fffc} and \u{fffc}");
        assert_eq!(draft(e)["images"][0], image());
    }
}

#[test]
fn hover_exposes_remove_without_selecting_or_covering_the_next_token_or_text() {
    thread_local! {
        static SELECTION: std::cell::Cell<Option<[f32; 4]>> = const { std::cell::Cell::new(None) };
    }
    fn view(s: &State, cx: &mut Cx<State>) -> El {
        let selection = s.selected.as_ref().and_then(|id| {
            cx.field_selection_rects(&format!("reply-{id}"))
                .into_iter()
                .next()
        });
        SELECTION.set(selection);
        crate::ui::view(s, cx)
    }
    for dimensions in [(1080., 760.), (560., 740.)] {
        let mut state = State::default();
        crate::ui::fixture(&mut state);
        let id = state.selected.clone().unwrap();
        let field = format!("reply-{id}");
        let e = entry(&mut state, &id);
        composer::restore(
            e,
            &json!({"text":"A \u{fffc}\u{fffc} next\nZ \u{fffc} end","images":[
                image(), {"id":"second","name":"two.png","mime":"image/png","data":"dHdv"},
                {"id":"third","name":"three.png","mime":"image/png","data":"dGhyZWU="}
            ]}),
        );
        let mut ui = rune::Runtime::new(state, view, dimensions, rune::Env::default());
        ui.frame(0.);
        ui.update(|_, tx| tx.focus(field.clone(), false));
        ui.frame(0.);
        let [first, second, third] = ["first", "second", "third"].map(|token| {
            ui.update(|s, _| {
                let e = entry(s, &id);
                let range = e.text.pills().find(|(_, key)| *key == token).unwrap().0;
                e.text.set_selection(range.start, range.end);
            });
            ui.frame(0.);
            SELECTION.get().unwrap()
        });
        ui.update(|s, _| entry(s, &id).text.set_caret(0));
        ui.frame(0.);
        let center = |[x, y, w, h]: [f32; 4]| (x + w / 2., y + h / 2.);
        let shell = ui.presented("reply-shell").unwrap().0;
        assert!(ui.find("reply-image-remove-first").is_none());
        ui.pointer_move(center(first).0, center(first).1);
        ui.frame(0.);
        let first_remove = ui
            .presented("reply-image-remove-first")
            .expect("hover reveals ×")
            .0;
        assert_eq!(ui.state.cards.entries[&id].text.range(), (0, 0));
        assert_eq!(&first_remove[2..], &[28., 28.]);
        assert!(first_remove[0] + first_remove[2] <= second[0]);
        assert!(first_remove[1] + first_remove[3] <= third[1] + 0.5);
        ui.pointer_move(center(first_remove).0, center(first_remove).1);
        ui.frame(0.);
        assert_eq!(
            ui.presented("reply-image-remove-first").unwrap().0,
            first_remove
        );
        assert_eq!(ui.presented("reply-shell").unwrap().0, shell);
        ui.pointer_move(center(second).0, center(second).1);
        ui.frame(0.);
        assert!(ui.find("reply-image-remove-first").is_none());
        let second_remove = ui.presented("reply-image-remove-second").unwrap().0;
        let text_point = (second[0] + second[2] + 6., center(second).1);
        assert!(second_remove[0] + second_remove[2] < text_point.0);
        ui.pointer_move(text_point.0, text_point.1);
        ui.frame(0.);
        assert!(ui.find("reply-image-remove-second").is_none());
        ui.pointer_down(text_point.0, text_point.1);
        ui.pointer_up(text_point.0, text_point.1);
        ui.frame(0.);
        assert_eq!(composer::count(&ui.state.cards.entries[&id]), 3);
        assert!(ui.state.cards.entries[&id].text.focus > 0);
        ui.pointer_move(center(first).0, center(first).1);
        ui.frame(0.);
        let point = center(ui.presented("reply-image-remove-first").unwrap().0);
        ui.pointer_move(point.0, point.1);
        ui.frame(0.);
        let previous_caret = ui.state.cards.entries[&id].text.focus;
        ui.pointer_down(point.0, point.1);
        ui.frame(0.);
        assert!(ui.state.cards.entries[&id].text.focused);
        assert!(ui.presented("reply-image-remove-first").is_some());
        ui.pointer_up(point.0, point.1);
        ui.frame(0.);
        let e = &ui.state.cards.entries[&id];
        assert_eq!(draft(e)["images"][0]["id"], "second");
        assert_eq!(e.text.focus, previous_caret - "fixture.png".len());
        ui.key(rune::KeyEvent {
            key: rune::Key::Command('z'),
            mods: rune::Mods {
                cmd: true,
                logo: true,
                ..Default::default()
            },
        });
        ui.frame(0.);
        let e = &ui.state.cards.entries[&id];
        assert_eq!(e.text.focus, previous_caret);
        assert_eq!(draft(e)["images"][0], image());
    }
}

const TINY_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==";

fn image_clipboard(text: &str) -> rune::ClipboardContent {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    rune::ClipboardContent::new(text)
        .with_image(rune::ClipboardImage::from_png(STANDARD.decode(TINY_PNG).unwrap()).unwrap())
}

#[test]
fn field_and_reader_paste_use_the_saved_caret_and_keep_image_undo_atomic() {
    let mut state = State::default();
    crate::ui::fixture(&mut state);
    let id = state.selected.clone().unwrap();
    let field = format!("reply-{id}");
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 760.), rune::Env::default());
    ui.frame(0.);
    ui.update(|_, tx| tx.focus(field.clone(), false));
    ui.frame(0.);
    ui.paste("Compare with baseline.");
    ui.frame(0.);
    for _ in 0..14 {
        ui.key(rune::KeyEvent {
            key: rune::Key::Left,
            mods: Default::default(),
        });
        ui.frame(0.);
    }
    assert_eq!(ui.state.cards.entries[&id].text.focus, 8);
    ui.paste_content(image_clipboard(""));
    ui.frame(0.);
    let e = &ui.state.cards.entries[&id];
    assert_eq!(draft(e)["text"], "Compare \u{fffc} with baseline.");
    assert_eq!(draft(e)["images"][0]["data"], TINY_PNG);
    // The automatic space and the token are a single undo step.
    ui.key(rune::KeyEvent {
        key: rune::Key::Command('z'),
        mods: rune::Mods {
            cmd: true,
            logo: true,
            ..Default::default()
        },
    });
    ui.frame(0.);
    assert_eq!(
        draft(&ui.state.cards.entries[&id])["text"],
        "Compare with baseline."
    );
    ui.update(|_, tx| tx.focus("reader-pane", false));
    ui.frame(0.);
    ui.paste_content(image_clipboard(""));
    ui.frame(0.);
    assert_eq!(
        draft(&ui.state.cards.entries[&id])["text"],
        "Compare \u{fffc} with baseline."
    );
    assert!(ui.state.cards.entries[&id].text.focused);
    ui.key(rune::KeyEvent {
        key: rune::Key::Left,
        mods: Default::default(),
    });
    ui.frame(0.);
    ui.key(rune::KeyEvent {
        key: rune::Key::Backspace,
        mods: Default::default(),
    });
    ui.frame(0.);
    assert!(draft(&ui.state.cards.entries[&id])["images"].is_null());
    ui.paste_content(image_clipboard("plain text"));
    ui.frame(0.);
    let draft = draft(&ui.state.cards.entries[&id]);
    assert!(draft["images"].is_null());
    assert_eq!(draft["text"], "Compare plain text with baseline.");
}

#[test]
fn drop_routes_only_the_reader_and_uses_pointer_then_saved_caret() {
    let mut state = State::default();
    crate::ui::fixture(&mut state);
    let id = state.selected.clone().unwrap();
    let field = format!("reply-{id}");
    entry(&mut state, &id).text = edit("Before after");
    let (backend, requests, responses) = crate::backend::Backend::test_channels();
    state.test_history_backend(backend);
    state.demo = false;
    let mut ui = rune::Runtime::new(state, crate::ui::view, (1080., 760.), rune::Env::default());
    ui.frame(0.);
    let directory = tempfile::tempdir().unwrap();
    let png = directory.path().join("drop.png");
    std::fs::write(&png, b"placeholder used only for the path preflight").unwrap();
    let ([x, y, width, _], _) = ui.presented(&field).unwrap();
    let pointer = (0..width as i32)
        .map(|px| (x + px as f32, y + 11.))
        .find(|(px, py)| ui.text_offset_at(&field, *px, *py) == Some(7))
        .unwrap();
    let queue_point = ui.find("row-release").unwrap();
    ui.drop_files(vec![png.clone()], Some(queue_point));
    ui.frame(0.);
    assert!(!requests
        .try_iter()
        .any(|(_, req)| req["method"] == "images.import"));
    ui.drop_files(vec![png.clone()], Some(pointer));
    ui.frame(0.);
    let (rpc, request) = requests
        .try_iter()
        .find(|(_, req)| req["method"] == "images.import")
        .unwrap();
    assert_eq!(request["params"]["messageID"], id);
    let image = json!({"name":"drop.png","mime":"image/png","data":TINY_PNG});
    responses
        .send(crate::backend::Response {
            id: rpc,
            partial: false,
            result: Some(json!({"images":[image.clone()]})),
            error: None,
            error_detail: None,
        })
        .unwrap();
    ui.update(|state, tx| {
        crate::ui::poll(state, true, tx);
    });
    ui.frame(0.);
    let snapshot = draft(&ui.state.cards.entries[&id]);
    assert_eq!(snapshot["text"], "Before \u{fffc} after");
    assert!(ui.state.cards.entries[&id].text.focused);
    let first = &snapshot["images"][0];
    assert!(first["id"].is_string());
    let reader_point = ui.find("reader-pane").unwrap();
    ui.drop_files(vec![png], Some(reader_point));
    ui.frame(0.);
    let (rpc, request) = requests
        .try_iter()
        .find(|(_, req)| req["method"] == "images.import")
        .unwrap();
    assert_eq!(request["params"]["images"][0], *first);
    responses
        .send(crate::backend::Response {
            id: rpc,
            partial: false,
            result: Some(json!({"images":[first, image]})),
            error: None,
            error_detail: None,
        })
        .unwrap();
    ui.update(|state, tx| {
        crate::ui::poll(state, true, tx);
    });
    ui.frame(0.);
    let snapshot = draft(&ui.state.cards.entries[&id]);
    assert_eq!(snapshot["text"], "Before \u{fffc} \u{fffc} after");
    assert_ne!(snapshot["images"][0]["id"], snapshot["images"][1]["id"]);
}
