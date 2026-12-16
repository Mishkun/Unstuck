use super::*;
use crate::graphite::{DANGER, META, PANEL, TITLE, WELL};
use rune::{row, text_input, Align, Color, Key, TextEdit, Tx};

#[derive(Default)]
pub(super) struct Creation {
    open: bool,
    title: TextEdit,
    slug: TextEdit,
    request: Option<u64>,
    uncertain: bool,
    error: String,
}

fn transliterate(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        let lower = c.to_lowercase().next().unwrap_or(c);
        // Treat decomposed ё and й like their precomposed forms, as in Rex.
        let lower = match (lower, chars.peek()) {
            ('е', Some('\u{308}')) => {
                chars.next();
                'ё'
            }
            ('и', Some('\u{306}')) => {
                chars.next();
                'й'
            }
            _ => lower,
        };
        result.push_str(match lower {
            'а' => "a",
            'б' => "b",
            'в' => "v",
            'г' => "g",
            'д' => "d",
            'е' => "e",
            'ё' => "yo",
            'ж' => "zh",
            'з' => "z",
            'и' => "i",
            'й' => "y",
            'к' => "k",
            'л' => "l",
            'м' => "m",
            'н' => "n",
            'о' => "o",
            'п' => "p",
            'р' => "r",
            'с' => "s",
            'т' => "t",
            'у' => "u",
            'ф' => "f",
            'х' => "kh",
            'ц' => "ts",
            'ч' => "ch",
            'ш' => "sh",
            'щ' => "shch",
            'ъ' | 'ь' => "",
            'ы' => "y",
            'э' => "e",
            'ю' => "yu",
            'я' => "ya",
            _ => {
                result.push(c);
                continue;
            }
        });
    }
    result
}

fn folder(form: &Creation) -> String {
    if !form.slug.text.trim().is_empty() {
        return transliterate(form.slug.text.trim());
    }
    transliterate(&form.title.text)
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}

fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 80
        && slug.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

fn ready(form: &Creation) -> bool {
    let title = form.title.text.trim();
    form.open
        && !form.uncertain
        && form.request.is_none()
        && !title.is_empty()
        && title.chars().count() <= 120
        && !title.chars().any(char::is_control)
        && valid_slug(&folder(form))
}

pub fn creation_open(s: &State) -> bool {
    s.projects.creation.open
}
pub fn creation_unsaved(s: &State) -> bool {
    let f = &s.projects.creation;
    f.open && (f.request.is_some() || !f.title.text.is_empty() || !f.slug.text.is_empty())
}

pub(super) fn start(s: &mut State, tx: &mut Tx) {
    s.projects.creation.open = true;
    tx.instant();
    tx.focus_when_shown("project-create-title", true);
}

fn cancel(s: &mut State) {
    if s.projects.creation.request.is_none() {
        s.projects.creation = Creation::default();
        s.editing = false;
    }
}

fn submit(s: &mut State) {
    let form = &s.projects.creation;
    if !ready(form) {
        return;
    }
    if s.demo {
        s.projects.creation.error = "Preview only — no project created.".into();
        return;
    }
    let params = json!({"title": form.title.text.trim(), "slug": folder(form)});
    let request = s.request("projects.create", params);
    s.projects.creation.request = request;
    s.projects.creation.error = if request.is_none() {
        "Offline. Connect and try again.".into()
    } else {
        String::new()
    };
}

pub fn receive_create(
    s: &mut State,
    id: u64,
    result: Result<Value, String>,
    unknown: bool,
    tx: &mut Tx,
) {
    let form = &mut s.projects.creation;
    if form.request != Some(id) {
        return;
    }
    form.request = None;
    match result {
        Ok(v) if v["path"].as_str() == Some(&format!("projects/{}", folder(form))) => {
            let path = v["path"].as_str().unwrap().to_owned();
            let name = form.title.text.trim().to_owned();
            *form = Creation::default();
            s.editing = false;
            if !s.projects.list.iter().any(|project| project.path == path) {
                s.projects.list.insert(
                    0,
                    Summary {
                        path: path.clone(),
                        name,
                        status: "backlog".into(),
                        open: 0,
                        active: 0,
                        closed: 0,
                        activity_at: None,
                        live: None,
                        work_state: None,
                        parked_until: None,
                    },
                );
            }
            s.projects.pending_path = None;
            choose(s, &path);
            s.projects.tab = Tab::Sessions;
            if let Some(session_id) = session_creation::qualified_id(&v) {
                session_creation::select_created(s, &path, session_id, tx);
                s.notice.clear();
            } else {
                s.projects.detail.get_or_insert_with(|| Detail {
                    provisional: true,
                    ..Default::default()
                });
                session_creation::partial_project(
                    s,
                    &path,
                    v["sessionWarning"].as_str().unwrap_or(""),
                    v["sessionOutcome"] == "not_started",
                );
                if s.show_projects {
                    tx.focus_when_shown("projects-sessions-tab", true);
                }
            }
            open(s);
        }
        Ok(_) => {
            form.uncertain = true;
            form.error =
                "Creation unconfirmed. Close this form and refresh the project list.".into();
        }
        Err(error) => {
            let error = g::system_copy(&error);
            form.uncertain = unknown;
            form.error = if unknown {
                format!("Creation unconfirmed. Check Projects before trying again. {error}")
            } else {
                error
            };
        }
    }
}

pub fn creation_dialog(s: &State, width: f32) -> El {
    let f = &s.projects.creation;
    let dialog_width = (width - 24.).clamp(0., 410.);
    let locked = f.request.is_some() || f.uncertain;
    let slug = folder(f);
    let hint = if !f.error.is_empty() {
        f.error.clone()
    } else if f.request.is_some() {
        "Creating project and linked session…".into()
    } else if valid_slug(&slug) {
        format!("projects/{slug}")
    } else {
        "Use lowercase letters, digits and hyphens for the folder.".into()
    };
    let field = |editor: &TextEdit, key: &str, name: &str, placeholder: &str| {
        text_input(editor, TextStyle::new(14., 450.).lh(18.))
            .key(key)
            .label(name)
            .placeholder(placeholder, paint(META))
            .w_full()
            .h(36.)
            .single_line()
            .align_y(Align::Center)
            .px(10.)
            .radius(4.)
            .color(paint(TITLE))
            .caret_color(paint(ACCENT))
            .fill(paint(WELL))
            .border(1., paint(LINE))
            .focus_ring(g::FOCUS_WIDTH, 0., g::paint(g::FOCUS))
            .read_only(locked)
            .disabled(locked)
    };
    let dialog = col()
        .key("project-create-dialog")
        .role("dialog")
        .label("New project")
        .w(dialog_width)
        .padding(16.)
        .gap(8.)
        .radius(5.)
        .fill(paint(PANEL))
        .border(1., paint(LINE))
        .modal(false, cancel)
        .key_layer(|s: &mut State, event, tx| {
            if event.key == Key::Escape {
                cancel(s);
                tx.focus_when_shown("project-create-open", true);
                return true;
            }
            false
        })
        .child(
            text("New project")
                .font(TextStyle::new(20., 600.).lh(26.))
                .color(paint(TITLE))
                .wrap_anywhere(),
        )
        .child(g::caption("PROJECT TITLE", META))
        .child(
            field(
                &f.title,
                "project-create-title",
                "Project title",
                "What are you working on?",
            )
            .on_edit(|s: &mut State| &mut s.projects.creation.title),
        )
        .child(g::caption("FOLDER NAME · OPTIONAL", META))
        .child(
            field(
                &f.slug,
                "project-create-slug",
                "Project folder name",
                "Generated from the title",
            )
            .on_edit(|s: &mut State| &mut s.projects.creation.slug),
        )
        // Keep a three-line status area in every state; the full message remains on hover.
        .child(
            g::mono(&hint, 11., if f.error.is_empty() { META } else { DANGER })
                .font(TextStyle::new(11., 450.).mono().lh(16.))
                .wrap_anywhere()
                .role("status")
                .w_full()
                .h(48.)
                .max_lines(3)
                .help_when_truncated(hint),
        )
        .child(
            (if dialog_width >= 216. {
                row().justify_end()
            } else {
                col()
            })
            .gap(8.)
            .child(
                button("project-create-submit", "Create project", ready(f))
                    .disabled(!ready(f))
                    .on_press(submit),
            )
            .child(
                button(
                    "project-create-cancel",
                    if f.uncertain { "Close" } else { "Cancel" },
                    false,
                )
                .w(64.)
                .disabled(f.request.is_some())
                .on_press(cancel),
            ),
        );
    col()
        .absolute(0., 0.)
        .w_full()
        .h_full()
        .center()
        .fill(Color::BLACK.alpha(0.17))
        .child(dialog)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn russian_titles_and_custom_folders_produce_readable_slugs() {
        let mut f = Creation::default();
        f.title.text = "Агент дома: встреча".into();
        assert_eq!(folder(&f), "agent-doma-vstrecha");
        f.title.text = "Ёж, Й Х Ц Ч Ш Щ Ъ Ы Ь Э Ю Я".into();
        assert_eq!(folder(&f), "yozh-y-kh-ts-ch-sh-shch-y-e-yu-ya");
        f.slug.text = "  Съёмка-42  ".into();
        assert_eq!(folder(&f), "syomka-42");
        f.slug.text = "Новый/проект".into();
        assert!(!valid_slug(&folder(&f)));
        f.slug.text = "РАИ\u{306}ОН-Е\u{308}Ж".into();
        assert_eq!(folder(&f), "rayon-yozh");
    }

    #[test]
    fn dialog_layout_stays_fixed_during_creation_and_errors() {
        for width in [1080., 210.] {
            let mut s = State::default();
            s.projects.creation.open = true;
            let mut rt = rune::Runtime::new(
                s,
                |s, cx| {
                    col()
                        .w_full()
                        .h_full()
                        .child(creation_dialog(s, cx.window_size().0))
                },
                (width, 500.),
                rune::Env::default(),
            );
            let layout = |rt: &mut rune::Runtime<State>| {
                rt.settle_all();
                rt.frame(0.);
                [
                    "project-create-dialog",
                    "project-create-title",
                    "project-create-slug",
                    "project-create-submit",
                    "project-create-cancel",
                ]
                .map(|key| rt.presented(key).unwrap().0)
            };
            let initial = layout(&mut rt);
            assert_eq!(initial[1][3], 36.);
            rt.state.projects.creation.title.text = "Агент дома: встреча".into();
            assert_eq!(layout(&mut rt), initial);
            rt.state.projects.creation.request = Some(1);
            assert_eq!(layout(&mut rt), initial);
            let error = "Не удалось создать проект. ".repeat(32);
            receive_create(
                &mut rt.state,
                1,
                Err(error.clone()),
                false,
                &mut Tx::default(),
            );
            assert_eq!(layout(&mut rt), initial);
            rt.state.projects.creation.request = Some(2);
            receive_create(&mut rt.state, 2, Err(error), true, &mut Tx::default());
            assert_eq!(layout(&mut rt), initial);
        }
    }

    #[test]
    fn both_dialog_fields_center_the_text_runs() {
        let mut s = State::default();
        s.projects.creation.title.text = "Агент дома".into();
        s.projects.creation.slug.text = "Встреча".into();
        let mut rt = rune::Runtime::new(
            s,
            |s, _| col().w_full().h_full().child(creation_dialog(s, 500.)),
            (500., 500.),
            rune::Env::default(),
        );
        rt.frame(0.);
        let tree = rt.accessibility_tree();
        for (key, value) in [
            ("project-create-title", "Агент дома"),
            ("project-create-slug", "Встреча"),
        ] {
            let [_, field_y, _, field_h] = rt.presented(key).unwrap().0;
            let run = tree
                .nodes
                .iter()
                .filter(|(_, node)| node.value() == Some(value))
                .filter_map(|(_, node)| node.bounds())
                .find(|bounds| bounds.height() < f64::from(field_h))
                .expect("inline text-run bounds");
            let center_delta = (run.y0 + run.y1) / 2. - f64::from(field_y + field_h / 2.);
            assert!(center_delta.abs() < 1., "{key}: {center_delta}");
        }
    }

    #[test]
    fn new_project_stays_reachable_without_a_visible_group() {
        for (loaded, failed) in [(false, false), (false, true), (true, false)] {
            let mut s = State::default();
            crate::ui::fixture_projects(&mut s);
            s.projects.list.clear();
            s.projects.loaded = loaded;
            s.projects.list_error = failed.then(|| "Offline".into());
            let mut rt = rune::Runtime::new(s, crate::ui::view, (840., 640.), rune::Env::default());
            rt.frame(0.);
            let (x, y) = rt.find("project-create-open").unwrap();
            assert!(x < 288. && y < 200.);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.);
            assert_eq!(rt.presented_focus_key(), Some("project-create-title"));
        }
    }

    #[test]
    fn creation_is_explicit_and_handles_late_results_without_duplicate_requests() {
        let mut s = State::default();
        crate::ui::fixture_projects(&mut s);
        let (backend, req, _responses) = crate::backend::Backend::test_channels();
        s.test_history_backend(backend);
        s.demo = false;
        let mut rt = rune::Runtime::new(s, crate::ui::view, (1080., 760.), rune::Env::default());
        rt.frame(0.);
        let tap = |rt: &mut rune::Runtime<State>, k: &str| {
            let (x, y) = rt.find(k).expect(k);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.);
        };
        let type_key = |rt: &mut rune::Runtime<State>, key| {
            rt.key(rune::KeyEvent {
                key,
                mods: Default::default(),
            });
            rt.frame(0.);
        };
        tap(&mut rt, "project-create-open");
        assert_eq!(rt.presented_focus_key(), Some("project-create-title"));
        type_key(&mut rt, rune::Key::Text("Агент дома: встреча".into()));
        assert_eq!(folder(&rt.state.projects.creation), "agent-doma-vstrecha");
        assert!(req.try_recv().is_err());
        tap(&mut rt, "project-create-submit");
        let (id, request) = req.try_recv().unwrap();
        assert_eq!(
            request["params"],
            json!({"title":"Агент дома: встреча","slug":"agent-doma-vstrecha"})
        );
        submit(&mut rt.state);
        receive_create(
            &mut rt.state,
            id + 1,
            Ok(json!({"path":"projects/wrong"})),
            false,
            &mut Tx::default(),
        );
        assert!(req.try_recv().is_err() && rt.state.projects.creation.request == Some(id));
        receive_create(
            &mut rt.state,
            id,
            Err("Disconnected".into()),
            true,
            &mut Tx::default(),
        );
        assert!(!ready(&rt.state.projects.creation));
        assert!(creation_unsaved(&rt.state));
        cancel(&mut rt.state);
        assert!(!creation_open(&rt.state));

        rt.state.projects.creation = Creation {
            open: true,
            title: TextEdit::new("Агент дома: встреча"),
            slug: TextEdit::new("Встреча-42"),
            ..Creation::default()
        };
        submit(&mut rt.state);
        let (id, request) = req.try_recv().unwrap();
        assert_eq!(request["params"]["slug"], "vstrecha-42");
        rt.update(|s, tx| {
            receive_create(
                s,
                id,
                Ok(json!({
                    "path": "projects/vstrecha-42",
                    "sessionID": "[\"local\",\"session\",\"ses_new\"]"
                })),
                false,
                tx,
            );
        });
        assert!(!creation_open(&rt.state));
        assert_eq!(
            rt.state.projects.selected.as_deref(),
            Some("projects/vstrecha-42")
        );
        assert!(rt.state.projects.tab == Tab::Sessions);
        assert_eq!(
            rt.state.projects.selected_session.as_deref(),
            Some("[\"local\",\"session\",\"ses_new\"]")
        );
        rt.frame(0.);
        assert_eq!(
            rt.presented_focus_key(),
            Some("project-session-[\"local\",\"session\",\"ses_new\"]")
        );
        assert!(rt
            .find("project-session-[\"local\",\"session\",\"ses_new\"]")
            .is_some());
        assert!(rt
            .find("project-followup-[\"local\",\"session\",\"ses_new\"]")
            .is_some());
        assert_eq!(req.try_recv().unwrap().1["method"], "projects.list");
    }

    #[test]
    fn partial_creation_selects_project_and_keeps_the_warning_without_resubmitting() {
        for outcome in ["not_started", "unknown"] {
            let mut s = State::default();
            crate::ui::fixture_projects(&mut s);
            let (backend, req, _responses) = crate::backend::Backend::test_channels();
            s.test_history_backend(backend);
            s.demo = false;
            s.projects.creation = Creation {
                open: true,
                title: TextEdit::new("A project"),
                ..Creation::default()
            };
            submit(&mut s);
            let (id, _) = req.try_recv().unwrap();
            receive_create(
                &mut s,
                id,
                Ok(json!({
                    "path": "projects/a-project",
                    "sessionWarning": "Check the native session after reconnecting.",
                    "sessionOutcome": outcome
                })),
                false,
                &mut Tx::default(),
            );

            assert!(!creation_open(&s));
            assert_eq!(s.projects.selected.as_deref(), Some("projects/a-project"));
            assert!(s.projects.tab == Tab::Sessions);
            assert!(s.projects.selected_session.is_none());
            assert!(s.notice.starts_with("Project created."));
            assert_eq!(req.try_recv().unwrap().1["method"], "projects.list");
            submit(&mut s);
            assert!(req.try_recv().is_err());
            let mut rt = rune::Runtime::new(s, crate::ui::view, (640., 600.), rune::Env::default());
            rt.frame(0.);
            assert!(rt.find("footer-notice").is_some());
            rt.update(|s, tx| {
                keyboard(s, "t", tx);
            });
            rt.frame(0.);
            assert!(rt.find(session_creation::BUTTON).is_none());
            rt.update(|s, _| {
                s.projects.detail_request = Some(42);
                received(
                    s,
                    42,
                    "projects.detail",
                    Ok(json!({"tasks": [], "sessions": []})),
                );
            });
            rt.frame(0.);
            let (x, y) = rt.find(session_creation::BUTTON).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.);
            if outcome == "not_started" {
                assert_eq!(
                    req.try_recv().unwrap().1["method"],
                    "projects.session.create"
                );
            }
            assert!(req.try_recv().is_err());
        }
    }
}
