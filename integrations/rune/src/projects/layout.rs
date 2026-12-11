use super::*;
use crate::graphite::{
    mono, Tone, BASE, CLEAR, META, NEUTRAL_BADGE, OFF, OK, PANEL, SELECTED, SIGNAL, TASK_DONE,
    TITLE,
};
use crate::ui::{age, icon_control_tx, session_mosaic, type_glyph};
use rune::{el, row, Cx, Key, LineCap, ScrollFade, ScrollSpec, Shape};

const MARK: f32 = 14.;
const FRAME_INSET: f32 = 8.;
const CONTENT_INSET: f32 = 16.;
const TEXT_INDENT: f32 = 28.;
const CHEVRON_RIGHT: &str = "M6 4l4 4-4 4";
const CHEVRON_DOWN: &str = "M4 6l4 4 4-4";
const CHEVRON_LEFT: &str = "M10 3.5 5.5 8l4.5 4.5";

fn ink(value: impl Into<String>, size: f32, weight: f32, height: f32, tone: Tone) -> El {
    text(value)
        .font(TextStyle::new(size, weight).lh(height))
        .color(paint(tone))
}

fn fact(value: impl Into<String>, height: f32, tone: Tone) -> El {
    mono(value, 11., tone).font(TextStyle::new(11., 400.).mono().lh(height))
}

fn stroke(path: &str, tone: Tone) -> El {
    el().size(16., 16.)
        .shape(Shape::new().stroke_svg(path, 1.5, LineCap::Round, paint(tone)))
}

fn mark(glyph: El, height: f32) -> El {
    row().w(MARK).h(height).center().child(glyph)
}

fn chip(value: impl Into<String>, tone: Tone) -> El {
    row()
        .h(18.)
        .px(6.)
        .center_y()
        .radius(5.)
        .fill(paint(NEUTRAL_BADGE))
        .child(ink(value, 11., 500., 16., tone))
}

fn selected_project(p: &Projects) -> Option<&Summary> {
    let path = p.selected.as_ref()?;
    p.list.iter().find(|project| &project.path == path)
}

fn segment(key: &str, title: &str, count: usize, active: bool, command: &'static str) -> El {
    row()
        .key(key)
        .h(28.)
        .px(10.)
        .gap(6.)
        .center_y()
        .role("tab")
        .label(format!("{title}, {count}"))
        .checked(active)
        .focusable(true)
        .press_on_return()
        .radius(6.)
        .fill(paint(if active { SELECTED } else { CLEAR }))
        .border(1., paint(if active { LINE } else { CLEAR }))
        .hover_fill(paint(SELECTED))
        .focus_ring(2., 0., paint(ACCENT))
        .child(ink(
            title,
            12.5,
            500.,
            20.,
            if active { TITLE } else { SECONDARY },
        ))
        .child(fact(count.to_string(), 20., META))
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            s.projects.reader = true;
            keyboard(s, command, tx);
            crate::ui::sidekick::reconcile(s, tx);
        })
}

pub(crate) fn header(s: &State, compact: bool) -> Option<El> {
    let p = &s.projects;
    let project = selected_project(p)?;
    let mut header = row().key("projects-context").min_w(0.).center_y();
    if compact {
        let back = if s.has_session_history_origin() {
            "Back to inbox card"
        } else {
            "Back to all projects"
        };
        header = header.h(36.).min_h(36.).pl(8.).pr(CONTENT_INSET).child(
            row()
                .key("projects-back")
                .role("button")
                .label(back)
                .help(format!("{back} (h or Esc)"))
                .size(22., 28.)
                .center()
                .radius(6.)
                .hover_fill(paint(SELECTED))
                .focusable(true)
                .press_on_return()
                .focus_ring(2., 0., paint(ACCENT))
                .child(stroke(CHEVRON_LEFT, ACCENT))
                .on_press(|s: &mut State, tx: &mut rune::Tx| {
                    keyboard(s, "h", tx);
                }),
        );
    } else {
        header = header.grow(1.).h_full();
    }
    let (tasks, sessions) =
        p.detail
            .as_ref()
            .map_or(((project.active + project.open) as usize, 0), |d| {
                (
                    // A provisional detail or an outline may not include a task snapshot.
                    if d.provisional {
                        (project.active + project.open) as usize
                    } else {
                        d.tasks.iter().filter(|task| task_rank(task) < 2).count()
                    },
                    d.sessions.len(),
                )
            });
    let mut spacer = el().grow(1.).min_w(8.).h_full();
    if !compact {
        spacer = spacer.window_drag();
    }
    let group = project.group(s.now().timestamp_millis());
    let attention = s.project_attention(&project.path).count();
    let needs_you = attention > 0;
    let state_tone = if needs_you { SIGNAL } else { SECONDARY };
    let state_label = if needs_you {
        format!("{} · needs you", group.title())
    } else {
        group.title().into()
    };
    Some(
        header
            .child(
                row()
                    .min_w(0.)
                    .shrink()
                    .gap(8.)
                    .center_y()
                    .child(
                        ink(&project.name, 13., 600., 18., TITLE)
                            .key("projects-title")
                            .truncate()
                            .help(&project.name),
                    )
                    .child(
                        chip(&state_label, state_tone)
                            .gap(2.)
                            .child(stroke(CHEVRON_DOWN, state_tone))
                            .key(work::STATE_CHIP)
                            .role("button")
                            .label(&state_label)
                            .help("Change work state")
                            .focusable(true)
                            .press_on_return()
                            .hover_fill(paint(SELECTED))
                            .focus_ring(2., 0., paint(ACCENT))
                            .on_press(work::open_status),
                    ),
            )
            .child(spacer)
            .child(
                row()
                    .key("projects-switch")
                    .gap(2.)
                    .child(segment(
                        "projects-tasks-tab",
                        "Tasks",
                        tasks,
                        p.tab == Tab::Tasks,
                        "t",
                    ))
                    .child(segment(
                        "projects-sessions-tab",
                        "Sessions",
                        sessions,
                        p.tab == Tab::Sessions,
                        "m",
                    )),
            ),
    )
}

pub(crate) fn open_control(s: &State, compact: bool) -> Option<El> {
    selected_project(&s.projects)?;
    if compact && !s.projects.reader {
        return None;
    }
    Some(icon_control_tx(
        "projects-open-session",
        "Open session externally",
        "M8.8 2.5h4.7v4.7M13.5 2.5 7 9M6.5 4H3v9h9V9.5",
        false,
        keyboard::open_target(s).is_some(),
        |s, tx| {
            keyboard::keyboard(s, "open-external", tx);
        },
    ))
}

fn selection(selected: bool) -> El {
    col()
        .w_full()
        .radius(8.)
        .fill(paint(if selected { SELECTED } else { CLEAR }))
        .border(1., paint(if selected { LINE } else { CLEAR }))
        .hover_fill(paint(SELECTED))
        .focusable(true)
        .focus_ring(2., 0., paint(ACCENT))
        .frame_motion(rune::Anim::INSTANT)
}

fn task_icon(rank: u8, size: f32, dim: bool) -> El {
    // Draw the same ring, half-filled ring and check at both optical sizes.
    let u = size / 14.;
    let center = size / 2.;
    let point = |x: f32, y: f32| [x * u, y * u];
    let circle = |radius: f32, start: f32, end: f32| -> Vec<[f32; 2]> {
        (0..=48)
            .map(|i| {
                let a = start + (end - start) * i as f32 / 48.;
                [center + radius * u * a.cos(), center + radius * u * a.sin()]
            })
            .collect()
    };
    use std::f32::consts::{FRAC_PI_2, TAU};
    let tone = if dim {
        paint(OFF).alpha(0.75)
    } else {
        paint(match rank {
            0 => ACCENT,
            2 => TASK_DONE,
            _ => OFF,
        })
    };
    let shape = if rank == 2 {
        Shape::new().fill(circle(6.75, 0., TAU), tone).stroke(
            vec![point(4., 7.2), point(6.1, 9.3), point(10., 5.1)],
            1.6 * u,
            paint(PANEL),
        )
    } else {
        let ring = Shape::new().stroke(circle(6., 0., TAU), 1.5 * u, tone);
        if rank == 0 {
            ring.fill(circle(4., FRAC_PI_2, 3. * FRAC_PI_2), tone)
        } else {
            ring
        }
    };
    el().size(size, size).shape(shape)
}

fn state_tone(status: &str) -> Tone {
    match status {
        "waiting" => SIGNAL,
        "working" => OK,
        _ => META,
    }
}

fn state_mark(status: &str, waiting_size: f32) -> El {
    match status {
        "working" => el().size(8., 8.).radius(4.).fill(paint(OK)),
        "waiting" => {
            let half = waiting_size / 2.;
            el().size(waiting_size, waiting_size)
                .shape(Shape::new().fill(
                    vec![
                        [half, 0.],
                        [waiting_size, half],
                        [half, waiting_size],
                        [0., half],
                    ],
                    paint(SIGNAL),
                ))
        }
        _ => el().size(7., 7.).radius(3.5).border(1.3, paint(OFF)),
    }
}

fn project_mark(status: &str) -> El {
    let tone = match status {
        "done" | "backlog" => OFF,
        "waiting" | "blocked" => SIGNAL,
        _ => ACCENT,
    };
    if status == "done" {
        stroke("M4 8.5 6.7 11 12 5.4", tone)
    } else {
        el().size(6.5, 6.5).radius(3.25).fill(paint(tone))
    }
}

fn count_cell(rank: u8, kind: &str, value: u64, path: &str) -> El {
    row()
        .key(format!("project-{kind}-{path}"))
        .w(40.)
        .h(16.)
        .center_y()
        .gap(4.)
        .child(task_icon(rank, 11., value == 0))
        .child(
            fact(value.to_string(), 16., META)
                .truncate()
                .color(if value == 0 {
                    paint(OFF).alpha(0.75)
                } else {
                    paint(META)
                }),
        )
}

fn catalog_row(
    project: &Summary,
    selected: bool,
    show_live: bool,
    now: i64,
    attention: usize,
) -> El {
    let path = project.path.clone();
    let key = format!("project-{path}");
    let mut desc = format!(
        "{}, {}, {} active, {} open, {} closed tasks",
        project.name,
        project.group(now).title(),
        project.active,
        project.open,
        project.closed
    );
    let mut counts = row()
        .h(16.)
        .center_y()
        .ml(TEXT_INDENT)
        .min_w(0.)
        .child(count_cell(0, "active", project.active, &path))
        .child(count_cell(1, "open", project.open, &path))
        .child(count_cell(2, "closed", project.closed, &path));
    if let Some(live) = &project.live {
        for (status, count) in [("waiting", live.waiting), ("working", live.working)] {
            if count == 0 {
                continue;
            }
            desc.push_str(&format!(", {count} {status}"));
            if show_live && attention == 0 {
                counts = counts.child(
                    row()
                        .key(format!("project-{status}-{path}"))
                        .center_y()
                        .gap(5.)
                        .mr(10.)
                        .child(state_mark(status, 8.))
                        .child(fact(count.to_string(), 16., state_tone(status)).truncate()),
                );
            }
        }
    }
    if attention > 0 {
        counts = counts.child(fact(format!("needs you · {attention}"), 16., SIGNAL).truncate());
    }
    let group = project.group(now);
    let trailing = if group == work::Group::Parked {
        project
            .parked_until
            .and_then(DateTime::from_timestamp_millis)
            .map(|until| format!("until {}", until.with_timezone(&Local).format("%a %d %b")))
            .unwrap_or_else(|| "until you resume".into())
    } else {
        age(project.activity_at, now)
    };
    selection(selected)
        .key(key.clone())
        .px(FRAME_INSET)
        .py(7.)
        .gap(4.)
        .role("button")
        .label(&desc)
        .help(desc)
        .press_on_return()
        .on_focus_change({
            let path = path.clone();
            move |s: &mut State, focused, _| {
                if focused {
                    keyboard::browse_project(s, &path);
                }
            }
        })
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            tx.instant();
            open_path(s, &path);
            if s.projects.reader {
                keyboard::focus_reader(s, tx);
            }
        })
        .child(
            row()
                .gap(MARK)
                .w_full()
                .child(mark(
                    if attention > 0 {
                        state_mark("waiting", 8.)
                    } else if group == work::Group::Forgotten {
                        el().size(8., 8.).radius(4.).border(1.3, paint(SIGNAL))
                    } else if group == work::Group::Parked {
                        stroke("M6 4v8M10 4v8", META)
                    } else {
                        project_mark(&group.title().to_ascii_lowercase())
                    },
                    18.,
                ))
                .child(
                    ink(
                        &project.name,
                        13.,
                        500.,
                        18.,
                        if group.finished() { META } else { TITLE },
                    )
                    .key(format!("project-title-{}", project.path))
                    .grow(1.)
                    .min_w(0.)
                    .min_h(18.)
                    .max_lines(2),
                ),
        )
        .child(
            counts
                .child(el().grow(1.).min_w(0.))
                .child(fact(trailing, 16., META).key(format!("project-age-{}", project.path))),
        )
}

fn catalog(s: &State, width: f32) -> El {
    let p = &s.projects;
    let now = s.now().timestamp_millis();
    let done = work::catalog_rows(p, now, work::Group::Done).count();
    let dropped = work::catalog_rows(p, now, work::Group::Dropped).count();
    let mut queue = col().min_h(0.).fill(paint(BASE)).child(
        row()
            .h(40.)
            .pl(CONTENT_INSET)
            .pr(FRAME_INSET)
            .pt(8.)
            .pb(4.)
            .gap(8.)
            .center_y()
            .child(ink("Projects", 15., 600., 20., TITLE))
            .child(fact(
                if p.loaded {
                    (p.list.len() - done - dropped).to_string()
                } else {
                    String::new()
                },
                20.,
                META,
            ))
            .child(el().grow(1.))
            .child(icon_control_tx(
                "project-create-open",
                "New project",
                "M8 3v10M3 8h10",
                false,
                true,
                new_project::start,
            )),
    );
    let message = if !p.loaded {
        Some(if let Some(error) = &p.list_error {
            format!("Projects unavailable: {error}\nUse Refresh in the toolbar to retry.")
        } else {
            "Loading projects…".into()
        })
    } else if p.list.is_empty() {
        Some("No projects yet. Projects in Agent Home appear here after refresh.".into())
    } else {
        None
    };
    if let Some(message) = message {
        queue = queue.child(small(message).key("projects-loading").px(CONTENT_INSET));
    }
    let mut entries = col().w_full().px(FRAME_INSET);
    for group in work::Group::ALL {
        let rows: Vec<_> = work::catalog_rows(p, now, group).collect();
        if rows.is_empty() || group.finished() && !p.work.expanded {
            continue;
        }
        entries = entries.child(
            row()
                .key(format!("projects-group-{}", group.title()))
                .h(30.)
                .pl(FRAME_INSET)
                .pt(10.)
                .pb(4.)
                .gap(8.)
                .child(fact(
                    group.title(),
                    16.,
                    if group == work::Group::Forgotten {
                        SIGNAL
                    } else {
                        META
                    },
                ))
                .child(fact(rows.len().to_string(), 16., META)),
        );
        for project in rows {
            entries = entries.child(catalog_row(
                project,
                p.selected.as_ref() == Some(&project.path),
                width >= 300.,
                now,
                s.project_attention(&project.path).count(),
            ));
        }
    }
    queue = queue.child(
        col()
            .key("projects-queue-scroll")
            .grow(1.)
            .min_h(0.)
            .scroll(ScrollSpec::default())
            .scroll_fade(ScrollFade::strength(16.))
            .child(entries),
    );
    if done + dropped > 0 {
        queue = queue.child(
            row()
                .key(work::SETTLED)
                .role("button")
                .label(format!("Done {done}, Dropped {dropped}"))
                .expanded(p.work.expanded)
                .focusable(true)
                .press_on_return()
                .border(1., paint(LINE))
                .focus_ring(2., 0., paint(ACCENT))
                .hover_fill(paint(SELECTED))
                .h(35.)
                .center_y()
                .pl(CONTENT_INSET)
                .gap(8.)
                .on_press(keyboard::toggle_finished)
                .child(stroke(
                    if p.work.expanded {
                        CHEVRON_DOWN
                    } else {
                        CHEVRON_RIGHT
                    },
                    META,
                ))
                .child(fact(format!("Done {done}"), 18., META))
                .child(fact(format!("Dropped {dropped}"), 18., META)),
        );
    }
    queue
}

fn row_target(s: &mut State, key: &str) {
    s.projects.reader = true;
    s.projects.cursor = Some(key.to_owned());
}

fn enter(event: &rune::KeyEvent) -> bool {
    event.key == Key::Enter && event.mods == rune::Mods::default()
}

fn task_session_line(owners: &[&Session], task_key: &str) -> El {
    let session = owners[0];
    let tone = state_tone(&session.status);
    let description = format!("Go to session: {} · {}", session.name(), session.status);
    let key = task_key.to_owned();
    let mut line = row()
        .key(format!("{task_key}-session"))
        .h(18.)
        .gap(6.)
        .center_y()
        .min_w(0.)
        .label(&description)
        .help(description)
        .on_press(move |s: &mut State, tx: &mut rune::Tx| keyboard::jump(s, &key, tx))
        .child(session_mosaic(&session.id, session.name()))
        .child(ink(session.name(), 12.5, 400., 18., SECONDARY).truncate())
        .child(
            row()
                .gap(5.)
                .center_y()
                .child(state_mark(&session.status, 8.))
                .child(fact(&session.status, 18., tone)),
        );
    if let Some(goal) = &session.goal {
        line = line.child(fact(format!("· goal {}", label(&goal.status)), 18., META));
    }
    if owners.len() > 1 {
        line = line.child(fact(format!("+{}", owners.len() - 1), 18., META));
    }
    line
}

fn dependencies(task: &Task, detail: &Detail) -> El {
    let mut value = String::from("needs ");
    let mut spans = Vec::new();
    for (index, id) in task.deps.iter().enumerate() {
        if index > 0 {
            value.push_str(" · ");
        }
        let at = value.len();
        value.push_str(id);
        if let Some(dep) = detail.tasks.iter().find(|task| &task.id == id) {
            if task_rank(dep) == 2 {
                value.push_str(" ✓");
            } else if task_rank(task) == 1 {
                spans.push(rune::Span::new(at, value.len()).color(paint(SIGNAL)));
            }
        }
    }
    fact(&value, 16., META)
        .pt(2.)
        .truncate()
        .help(value)
        .spans(spans)
}

fn task_row(p: &Projects, task: &Task, detail: &Detail) -> El {
    let key = keyboard::task_key(&task.id);
    let rank = task_rank(task);
    let selected = p.cursor.as_ref() == Some(&key);
    let mut item = selection(selected)
        .key(key.clone())
        .px(FRAME_INSET)
        .py(6.)
        .role("button")
        .label(format!("{} · {}", task.title, task.id))
        .on_focus_change({
            let key = key.clone();
            move |s: &mut State, focused, _| {
                if focused {
                    row_target(s, &key);
                }
            }
        })
        .on_press({
            let key = key.clone();
            move |s: &mut State, tx: &mut rune::Tx| {
                s.projects.reader = true;
                keyboard::focus(s, key.clone(), tx);
            }
        })
        .on_key({
            let key = key.clone();
            move |s: &mut State, event, tx| {
                if !enter(event) {
                    return false;
                }
                if keyboard::open_target(s).is_some_and(keyboard::local_session) {
                    keyboard::keyboard(s, "open-external", tx);
                } else if s.demo {
                    keyboard::jump(s, &key, tx);
                }
                true
            }
        })
        .child(
            row()
                .w_full()
                .gap(MARK)
                .child(mark(task_icon(rank, 14., false), 20.))
                .child(
                    ink(
                        &task.title,
                        14.,
                        400.,
                        20.,
                        if rank == 2 { META } else { TITLE },
                    )
                    .grow(1.)
                    .min_w(0.)
                    .min_h(20.)
                    .wrap_anywhere(),
                )
                .child(
                    fact(&task.id, 20., META)
                        .h(20.)
                        .self_start()
                        .key(format!("{key}-id")),
                ),
        );
    let owners = keyboard::task_sessions(task, detail);
    if !owners.is_empty() {
        item = item.child(task_session_line(&owners, &key).ml(TEXT_INDENT));
    }
    if !task.deps.is_empty() {
        item = item.child(
            dependencies(task, detail)
                .key(format!("{key}-needs"))
                .ml(TEXT_INDENT),
        );
    }
    item
}

fn group_heading(title: &str, count: usize, unclaimed: usize) -> El {
    let mut header = row()
        .h(36.)
        .pt(12.)
        .pb(4.)
        .px(FRAME_INSET)
        .gap(8.)
        .center_y()
        .child(ink(title, 15., 600., 20., TITLE))
        .child(fact(count.to_string(), 20., META));
    if unclaimed > 0 {
        header =
            header
                .child(el().grow(1.))
                .child(fact(format!("{unclaimed} unclaimed"), 20., META));
    }
    header
}

fn tasks(p: &Projects, detail: &Detail) -> El {
    let mut list = col().w_full().px(FRAME_INSET).pt(4.);
    for (rank, title) in ["In progress", "Open", "Closed"].into_iter().enumerate() {
        let tasks: Vec<_> = detail
            .tasks
            .iter()
            .filter(|task| task_rank(task) as usize == rank)
            .collect();
        if tasks.is_empty() {
            continue;
        }
        if rank == 2 {
            let open = keyboard::closed_expanded(p);
            list = list.child(
                selection(p.cursor.as_deref() == Some(keyboard::CLOSED))
                    .key(keyboard::CLOSED)
                    .mt(8.)
                    .h(32.)
                    .px(FRAME_INSET)
                    .role("button")
                    .label(format!("Closed {}", tasks.len()))
                    .expanded(open)
                    .help(if open {
                        "Collapse closed tasks"
                    } else {
                        "Expand closed tasks"
                    })
                    .press_on_return()
                    .on_focus_change(|s: &mut State, focused, _| {
                        if focused {
                            row_target(s, keyboard::CLOSED);
                        }
                    })
                    .on_press(keyboard::toggle_closed)
                    .child(
                        row()
                            .h_full()
                            .center_y()
                            .gap(MARK)
                            .child(mark(
                                stroke(if open { CHEVRON_DOWN } else { CHEVRON_RIGHT }, META),
                                20.,
                            ))
                            .child(
                                row()
                                    .center_y()
                                    .gap(8.)
                                    .child(ink(title, 15., 600., 20., TITLE))
                                    .child(fact(tasks.len().to_string(), 20., META)),
                            ),
                    ),
            );
            if !open {
                continue;
            }
        } else {
            let unclaimed = if rank == 1 {
                tasks.iter().filter(|task| task.owners.is_empty()).count()
            } else {
                0
            };
            list = list.child(group_heading(title, tasks.len(), unclaimed));
        }
        for task in tasks {
            list = list.child(task_row(p, task, detail));
        }
    }
    list
}

fn session_row(p: &Projects, session: &Session, captain: bool, main: bool) -> El {
    let id = session.id.clone();
    let key = keyboard::session_key(&id);
    let selected = keyboard::recipient(p).is_some_and(|s| s.id == id);
    let expanded = p.history.expanded(&id);
    let mut title = row().h(20.).center_y().grow(1.).min_w(0.).gap(8.);
    if captain {
        title = title.child(
            fact("Captain", 20., ACCENT)
                .key(format!("captain-session-{id}"))
                .help("Designated project captain"),
        );
    }
    if main {
        title = title.child(
            fact("Main", 20., ACCENT)
                .key(format!("main-session-{id}"))
                .help("Project orchestrator"),
        );
    }
    title = title.child(ink(session.name(), 14., 400., 20., TITLE).truncate());
    let mut trailing = row().gap(8.).center_y();
    let host = session.remote_host();
    if let Some(host) = &host {
        trailing = trailing.child(
            chip(host, SECONDARY)
                .key(format!("{key}-host"))
                .help(format!("Verified session on {host}")),
        );
    }
    if let Some(goal) = &session.goal {
        let tone = match goal.status.as_str() {
            "active" => OK,
            "paused" => SIGNAL,
            _ => SECONDARY,
        };
        trailing = trailing
            .child(chip(format!("goal {}", label(&goal.status)), tone).key(format!("{key}-goal")));
    }
    trailing = trailing.child(
        row()
            .w(52.)
            .h(20.)
            .center_y()
            .justify_end()
            .key(format!("{key}-state"))
            .child(fact(&session.status, 20., state_tone(&session.status))),
    );
    let disclosure_key = session_history::disclosure_key(&id);
    let disclosure = row()
        .key(disclosure_key.clone())
        .size(24., 20.)
        .center()
        .role("button")
        .label(format!(
            "{} history for {}",
            if expanded { "Hide" } else { "Show" },
            session.name()
        ))
        .help("Toggle session history")
        .expanded(expanded)
        .focusable(true)
        .press_on_return()
        .radius(5.)
        .hover_fill(paint(SEGMENT))
        .focus_ring(2., 0., paint(ACCENT))
        .child(stroke(
            if expanded {
                CHEVRON_DOWN
            } else {
                CHEVRON_RIGHT
            },
            SECONDARY,
        ))
        .on_press({
            let id = id.clone();
            move |s: &mut State, tx: &mut rune::Tx| {
                session_history::toggle(s, &id);
                tx.focus_when_shown(disclosure_key.clone(), tx.by_keys());
                crate::ui::sidekick::reconcile(s, tx);
            }
        });
    let first = row()
        .h(20.)
        .center_y()
        .gap(MARK)
        .child(mark(state_mark(&session.status, 10.), 20.))
        .child(title)
        .child(trailing)
        .child(disclosure);
    let external_key = key.clone();
    let mut item = selection(selected)
        .key(key.clone())
        .px(FRAME_INSET)
        .py(6.)
        .role("button")
        .label(format!(
            "{}{}{} · {}{}",
            if captain { "Captain · " } else { "" },
            if main { "Main · " } else { "" },
            session.name(),
            session.status,
            host.as_deref()
                .map_or_else(String::new, |host| format!(" · {host}"))
        ))
        .help(if keyboard::local_session(session) {
            "Enter to open session externally"
        } else {
            &id
        })
        .on_focus_change({
            let id = id.clone();
            move |s: &mut State, focused, tx| {
                if focused {
                    keyboard::select_session(s, &id);
                    crate::ui::sidekick::reconcile(s, tx);
                }
            }
        })
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            s.projects.reader = true;
            keyboard::focus(s, key.clone(), tx);
        })
        .on_key(move |s: &mut State, event, tx| {
            tx.focused() == Some(external_key.as_str())
                && enter(event)
                && keyboard::keyboard(s, "open-external", tx)
        })
        .on_double_press(move |s: &mut State| {
            if keyboard::open_target(s).is_some_and(|session| session.id == id) {
                open_session(s, id.clone());
            }
        })
        .child(first);
    if let Some(goal) = &session.goal {
        item = item.child(
            ink(&goal.objective, 12.5, 400., 18., SECONDARY)
                .h(36.)
                .ml(TEXT_INDENT)
                .max_lines(2)
                .help(&goal.objective),
        );
    }
    let mut section = col()
        .key(format!("project-session-section-{}", session.id))
        .min_w(0.)
        .child(item);
    if let Some(history) = session_history::view(p, &session.id) {
        section = section.child(history);
    }
    section
}

fn overview(context: &work::WorkContext) -> El {
    let mut why = col()
        .key("project-work-context")
        .radius(8.)
        .px(8.)
        .py(3.)
        .fill(paint(CARD))
        .border(1., paint(LINE));
    for (field, key) in [
        (work::Field::Goal, work::GOAL),
        (work::Field::Fear, work::FEAR),
    ] {
        let line = field.current(context);
        let title = line.map_or("None set", |line| line.text.as_str());
        let mut detail = col()
            .grow(1.)
            .min_w(0.)
            .gap(2.)
            .child(ink(title, 13., 500., 18., BODY).wrap());
        if let Some(reason) = line.and_then(|line| line.reason.as_deref()) {
            detail = detail.child(small(reason));
        }
        why = why.child(
            row()
                .key(key)
                .gap(8.)
                .min_h(34.)
                .px(6.)
                .py(7.)
                .role("button")
                .label(format!("{}: {title}", field.label()))
                .focusable(true)
                .press_on_return()
                .radius(6.)
                .hover_fill(paint(SELECTED))
                .focus_ring(2., 0., paint(ACCENT))
                .on_focus_change(move |s: &mut State, focused, _| {
                    if focused {
                        row_target(s, key);
                    }
                })
                .on_press(move |s: &mut State, tx: &mut rune::Tx| work::open_context(s, field, tx))
                .child(fact(field.label(), 18., META).w(62.))
                .child(detail)
                .child(
                    fact(line.map_or("—", |line| line.source.as_str()), 18., META)
                        .max_w(112.)
                        .truncate(),
                ),
        );
    }
    col()
        .w_full()
        .px(CONTENT_INSET)
        .pt(10.)
        .gap(10.)
        .child(why)
        .child(
            col()
                .key("project-work-done-when")
                .gap(3.)
                .child(fact("Done when", 18., META))
                .child(
                    ink(
                        context.done_when.as_deref().unwrap_or("None set"),
                        13.,
                        400.,
                        19.,
                        BODY,
                    )
                    .wrap(),
                ),
        )
}

fn needs_you(s: &State, path: &str) -> Option<El> {
    let requests: Vec<_> = s
        .project_attention(path)
        .filter_map(|request| Some((request["id"].as_str()?, request)))
        .collect();
    if requests.is_empty() {
        return None;
    }
    let mut rows = col()
        .key("project-work-needs-you")
        .px(CONTENT_INSET)
        .pt(10.)
        .gap(4.)
        .child(fact(format!("Needs you · {}", requests.len()), 18., SIGNAL));
    for (id, request) in requests {
        let title = request["body"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| request["title"].as_str())
            .unwrap_or(id);
        let elapsed = age(request["createdAt"].as_i64(), s.now().timestamp_millis());
        let id = id.to_owned();
        let key = keyboard::request_key(&id);
        let label = if elapsed.is_empty() {
            title.to_owned()
        } else {
            format!("{title} · {elapsed}")
        };
        rows = rows.child(
            row()
                .key(key.clone())
                .min_h(28.)
                .gap(8.)
                .center_y()
                .role("button")
                .label(label)
                .focusable(true)
                .press_on_return()
                .radius(5.)
                .hover_fill(paint(SELECTED))
                .focus_ring(2., 0., paint(ACCENT))
                .child(type_glyph(request, true, false).key(format!("project-request-type-{id}")))
                .child(ink(title, 13., 450., 18., BODY).grow(1.).min_w(0.).wrap())
                .child(fact(elapsed, 18., META).key(format!("project-request-age-{id}")))
                .on_focus_change(move |s: &mut State, focused, _| {
                    if focused {
                        row_target(s, &key);
                    }
                })
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    keyboard::open_request(s, &id, tx)
                }),
        );
    }
    Some(rows)
}

fn reader(s: &State, compact: bool, cx: &Cx<State>) -> El {
    let p = &s.projects;
    let mut pane = col()
        .key("projects-panel")
        // A disappearing outline row hands focus to its reader, not to another project.
        .role("region")
        .label("Project details")
        .focusable(true)
        .on_focus_change(|s: &mut State, focused, _| {
            if focused {
                s.projects.reader = true;
            }
        })
        .grow(1.)
        .min_w(0.)
        .min_h(0.)
        .fill(paint(PANEL));
    let Some(project) = selected_project(p) else {
        return pane.child(
            small("Select a project to explore tasks, dependencies, and originating sessions.")
                .px(CONTENT_INSET)
                .pt(12.),
        );
    };
    if compact {
        pane = pane.child(header(s, true).unwrap());
    }
    let preview = showing_preview(s);
    let with_composer = !preview && session_actions::composer_available(s);
    let details_pending = p
        .detail
        .as_ref()
        .is_none_or(|detail| detail.preview || p.tab == Tab::Tasks && detail.provisional);
    let mut content = col().w_full();
    if details_pending && (p.detail_request.is_some() || p.list_request.is_some()) {
        content = content.child(
            small(if preview {
                "Checking live session details…"
            } else {
                "Loading project details…"
            })
            .px(CONTENT_INSET)
            .pt(8.),
        );
    }
    if details_pending && let Some(error) = &p.detail_error {
        let path = project.path.clone();
        content = content.child(
            col()
                .px(CONTENT_INSET)
                .py(8.)
                .gap(8.)
                .child(small(format!("Details unavailable: {error}")))
                .child(
                    button("projects-detail-retry", "Retry details", false)
                        .on_press(move |s: &mut State| select(s, path.clone())),
                ),
        );
    }
    if let Some(warning) = p.detail.as_ref().and_then(|detail| detail.warning.as_ref()) {
        content = content.child(small(warning.clone()).px(CONTENT_INSET).py(8.));
    }
    if p.tab == Tab::Tasks {
        if let Some(context) = p
            .detail
            .as_ref()
            .and_then(|detail| detail.work_context.as_ref())
        {
            content = content.child(overview(context));
        }
        if let Some(needs) = needs_you(s, &project.path) {
            content = content.child(needs);
        }
    }
    if let Some(detail) = &p.detail {
        if p.tab == Tab::Tasks {
            if empty_tasks(p) {
                content = content.child(
                    col()
                        .px(CONTENT_INSET)
                        .pt(12.)
                        .child(session_creation::empty_state(p, &project.path)),
                );
            } else if !detail.tasks.is_empty() {
                content = content.child(tasks(p, detail));
            } else if preview {
                content = content.child(small("No tasks listed.").px(CONTENT_INSET).pt(8.));
            }
            if !with_composer
                && project.work_state(s.now().timestamp_millis()) == work::WorkState::Active
            {
                content = content.child(
                    small(session_actions::captain_notice(p))
                        .key("project-captain-unavailable")
                        .px(CONTENT_INSET)
                        .pt(8.),
                );
            }
        } else {
            if detail.sessions.is_empty() {
                content = content.child(
                    small("No linked sessions. Link a session to this project to see it here.")
                        .px(CONTENT_INSET)
                        .pt(8.),
                );
            }
            let mut rows = col().w_full().px(FRAME_INSET).pt(4.);
            for session in keyboard::sessions(detail) {
                rows = rows.child(session_row(
                    p,
                    session,
                    detail.captain_id() == Some(session.id.as_str()),
                    detail.main_session_id.as_ref() == Some(&session.id),
                ));
            }
            content = content.child(rows);
        }
    }
    let tab = if p.tab == Tab::Tasks {
        "tasks"
    } else {
        "sessions"
    };
    let mut scroll = col()
        .key(format!("project-reader-{}-{tab}", project.path))
        .grow(1.)
        .min_h(0.)
        .scroll(ScrollSpec::default())
        .scroll_margin(16.);
    if with_composer {
        scroll = scroll.scroll_fade(
            ScrollFade::strength(16.).with_end(
                ScrollFade::strength(16.)
                    .full_at(1.)
                    .stops(&[(0.03125, 0.)]),
            ),
        );
    }
    pane = pane.child(scroll.child(content.pb(20.)));
    if with_composer {
        pane = pane.child(session_actions::composer(s, cx));
    }
    pane
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let width = cx.window_size().0;
    let sidekick_queue = crate::ui::sidekick::project_queue(s, width);
    let compact = sidekick_queue.map_or(width < 740., |queue| queue == 0.);
    let mut panes = row().key("projects-native").instant_entrances().min_w(0.);
    if compact {
        return panes.child(
            if s.projects.reader && selected_project(&s.projects).is_some() {
                reader(s, true, cx)
            } else {
                catalog(s, width).w_full()
            },
        );
    }
    let queue = sidekick_queue.unwrap_or_else(|| crate::ui::sidebar_width(s, width));
    panes = panes
        .child(catalog(s, queue).w(queue).min_w(queue))
        .child(reader(s, false, cx));
    if sidekick_queue.is_none() {
        panes = panes.child(crate::ui::sidebar_split(s, width, el(), el()).pin(
            Some(0.),
            Some(0.),
            Some(0.),
            Some(0.),
        ));
    }
    panes
}
