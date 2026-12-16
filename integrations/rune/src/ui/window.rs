use crate::graphite::FocusLight as _;
use super::*;
use crate::graphite::{
    self as g, mono, paint, ACCENT as BLUE, BASE as QUEUE, HAIR as RULE, META as MUTED, PANEL,
    TITLE as INK,
};
use crate::project_glyph::project_glyph;
use rune::{col, el, row, text, Align, Cx, El, ScrollFade, ScrollSpec, Shape, Side, TextStyle, Tx};
#[path = "identity.rs"]
mod identity;
use identity::{session_icon, source_icon, Identity};
#[path = "approval_tray.rs"]
mod approval_tray;
#[path = "sidekick_view.rs"]
mod sidekick_view;
#[cfg(test)]
#[path = "workspace_tests.rs"]
mod workspace_tests;

const SINGLE_LINE_CONTEXT: f32 = 560.;
const COMPACT_TITLE_ACTIONS: f32 = 390.;
const SIDEBAR_FRAME_INSET: f32 = 8.;
const SIDEBAR_CONTENT_INSET: f32 = 16.;
const SIDEBAR_ITEM_PADDING: f32 = SIDEBAR_CONTENT_INSET - SIDEBAR_FRAME_INSET;

fn label(value: impl Into<String>, size: f32, weight: f32, color: g::Tone) -> El {
    text(value)
        .font(TextStyle::new(size, weight))
        .color(paint(color))
}
fn control(key: &str, name: &str, selected: bool, action: impl Fn(&mut State) + 'static) -> El {
    control_face(
        key,
        name,
        selected,
        label(name, 12.5, 500., if selected { INK } else { g::BODY }),
        action,
    )
}
fn workspace_tab(s: &State, index: u8, key: &str, name: &str, path: &str) -> El {
    let selected = match index {
        2 => s.show_projects,
        3 => s.show_sessions,
        _ => !s.show_projects && !s.show_sessions,
    };
    // Rune's plain stroke bevels non-round joins. Specify both ends and joins.
    let style = rune::StrokeStyle::new()
        .with_cap(rune::LineCap::Butt)
        .with_join(rune::LineJoin::Miter);
    let face = el().size(16., 16.).shape(Shape::new().stroke_svg_styled(
        path,
        1.5,
        &style,
        paint(if selected { BLUE } else { g::SECONDARY }),
    ));
    control_shape(key, name, selected, face)
        .w(36.)
        .px(0.)
        .role("tab")
        .checked(selected)
        .shortcut_hint(format!("⌘{index}"))
        .help(format!("{name} (⌘{index})"))
        .border_sides(
            [0., 0., 2., 0.],
            paint(if selected { BLUE } else { g::CLEAR }),
        )
        .radius(3.)
        .instant_changes()
        .hover_fill(paint(g::SELECTED))
        .press_fill(paint(g::SEGMENT))
        // Let switch_view remember the outgoing editor before the press moves focus.
        .preserve_focus_on_press(true)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.instant();
            s.switch_view(index, tx);
        })
}
fn control_face(
    key: &str,
    name: &str,
    selected: bool,
    face: El,
    action: impl Fn(&mut State) + 'static,
) -> El {
    control_shape(key, name, selected, face)
        .hover_fill(paint(g::SELECTED))
        .press_fill(paint(g::SEGMENT))
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            tx.instant();
            action(s);
        })
}

fn control_shape(key: &str, name: &str, selected: bool, face: El) -> El {
    row()
        .key(key)
        .role("button")
        .label(name)
        .focusable(true)
        .press_on_return()
        .h(28.)
        .px(10.)
        .center()
        .radius(4.)
        .fill(paint(if selected { g::SEGMENT } else { g::CLEAR }))
        .focus_light()
        .child(face)
}
static UNSTUCK_MARK: rune::Icon = rune::Icon::svg(
    "unstuck-mark",
    include_str!("../../../menubar/inbox-tray.svg"),
);

fn brand_mark(key: &'static str, size: f32, tone: g::Tone) -> El {
    rune::icon(&UNSTUCK_MARK, size)
        .key(key)
        .icon_one_color()
        .color(paint(tone))
}
fn glyph(path: &str, tone: g::Tone) -> El {
    el().size(16., 16.)
        .shape(Shape::new().stroke_svg(path, 1.5, rune::LineCap::Round, paint(tone)))
}
fn icon_control(
    key: &str,
    name: &str,
    path: &str,
    selected: bool,
    action: impl Fn(&mut State) + 'static,
) -> El {
    icon_control_tx(key, name, path, selected, true, move |s, _| action(s))
}

pub(crate) fn icon_control_tx(
    key: &str,
    name: &str,
    path: &str,
    selected: bool,
    enabled: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let control = control_shape(
        key,
        name,
        selected,
        glyph(
            path,
            if !enabled {
                g::OFF
            } else if selected {
                BLUE
            } else {
                g::SECONDARY
            },
        ),
    )
    .w(32.)
    .px(0.)
    .frame_motion(rune::Anim::INSTANT)
    .help(name);
    if enabled {
        control
            .hover_fill(paint(g::SELECTED))
            .press_fill(paint(g::SEGMENT))
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                tx.instant();
                action(s, tx);
            })
    } else {
        control.disabled(true)
    }
}
fn toolbar(s: &State, width: f32, compact: bool) -> El {
    let layout = sidekick::layout(s, width);
    if let Some(layout) = &layout
        && layout.expanded
    {
        return row()
            .key("toolbar")
            .w_full()
            .h(44.)
            .child(sidekick_view::header(s, layout));
    }
    let sidebar = layout
        .as_ref()
        .map(|layout| layout.queue)
        .filter(|queue| *queue > 0.)
        .or_else(|| (!compact).then(|| sidebar_width(s, width)));
    let project_open = s
        .show_projects
        .then(|| projects::open_control(s, compact))
        .flatten();
    let compact_detail =
        compact && (project_open.is_some() || s.show_sessions && s.sessions.reader);
    let mut tabs = row()
        .key("window-tabs")
        .h_full()
        .center_y()
        .fill(paint(if compact_detail { PANEL } else { QUEUE }))
        .frame_motion(rune::Anim::INSTANT)
        .window_drag();
    if sidebar != Some(sidekick::RAIL_WIDTH) {
        let segments = row()
            .key("workspace-tabs")
            .role("tablist")
            .label("Workspace")
            .gap(4.)
            .center_y()
            .child(workspace_tab(
                s, 1, "inbox-tab", "Inbox",
                "M1.75 8.75 4.25 2.75H11.75L14.25 8.75V13.25H1.75ZM1.75 8.75H5.5L6.5 10.75H9.5L10.5 8.75H14.25",
            ))
            .child(workspace_tab(
                s, 2, "projects-tab", "Projects",
                "M1.75 2.75H6L8 4.75H14.25V13.25H1.75Z",
            ))
            .child(workspace_tab(
                s, 3, "sessions-tab", "Sessions",
                "M1.75 2.75H10.25V8.75H5.25L1.75 10.75ZM12 6.25H14.25V14L10.75 12H6.25V10.5",
            ));
        // Leave only the native traffic lights to the left of the tabs.
        tabs = tabs
            .pl(if cfg!(target_os = "macos") { 86. } else { 16. })
            .child(segments);
    }
    if let Some(sidebar) = sidebar {
        tabs = tabs.w(sidebar);
    }
    tabs = tabs.instant_changes();
    let project_header = if s.show_projects && !compact {
        projects::header(s, false)
    } else {
        None
    };
    let mut header = row()
        .key("window-actions")
        .grow(1.)
        .min_w(0.)
        .h_full()
        .pl(g::READER_INSET)
        // A centered toolbar glyph ends about 10 pt inside its hit frame.
        .pr(g::READER_INSET - 10.)
        .gap(if project_header.is_some() { 16. } else { 6. })
        .center_y()
        .fill(paint(
            if project_header.is_some() || compact_detail || !compact && !s.show_projects {
                PANEL
            } else {
                QUEUE
            },
        ))
        .frame_motion(rune::Anim::INSTANT)
        .window_drag();
    let selected = if !s.show_projects && !s.show_sessions && (!compact || s.compact_reader) {
        s.selected_row()
    } else {
        None
    };
    if let Some(context) = project_header {
        header = header.child(context);
    } else if let (Some(selected), Some(sidebar)) = (selected, sidebar) {
        let pane_width = layout
            .as_ref()
            .map_or(width - sidebar, |layout| layout.card);
        let breadcrumb = reader_context(s, selected, row().min_w(0.).grow(1.).gap(6.).center_y());
        let breadcrumb = if pane_width >= SINGLE_LINE_CONTEXT {
            breadcrumb
                .child(
                    label("›", 14., 450., MUTED)
                        .key("reader-context-separator")
                        .transition(rune::Transition::none()),
                )
                .child(
                    reader_identity(s, selected, &Identity::from_row(selected), false)
                        .transition(rune::Transition::none()),
                )
        } else {
            breadcrumb
        };
        header = header.child(breadcrumb);
    } else {
        header = header.child(el().grow(1.).min_w(0.));
    }
    let mut utilities = row().key("window-utilities").gap(2.).center_y();
    if s.show_projects {
        if let Some(open) = project_open {
            utilities = utilities.child(open);
        }
    } else if let Some(selected) = selected.filter(|_| !compact || width >= COMPACT_TITLE_ACTIONS) {
        utilities = utilities.child(thread_actions(s, selected));
    }
    let updated = if s.show_projects {
        projects::last_updated(s)
    } else if s.show_sessions {
        None
    } else {
        s.synced
    };
    let refresh_help = updated.map_or_else(
        || "Refresh (r)".to_owned(),
        |at| format!("Refresh (r) · Last synced {}", at.format("%H:%M")),
    );
    utilities = utilities.child(
        icon_control(
            "refresh",
            "Refresh",
            "M13.5 6a5.7 5.7 0 1 0 .1 4M13.5 2.5V6h-3.6",
            false,
            State::refresh_tab,
        )
        .help(refresh_help),
    );
    if (selected.is_some() || sidekick::visible(s) || s.show_projects && sidekick::can_open(s))
        && (!compact || width >= COMPACT_TITLE_ACTIONS)
    {
        utilities = utilities.child(sidekick_toggle(s));
    }
    let mut toolbar = row()
        .key("toolbar")
        .instant_entrances()
        .h(44.)
        .w_full()
        .child(tabs)
        .child(header.child(utilities));
    if let Some(layout) = &layout {
        toolbar = toolbar.child(sidekick_view::header(s, layout));
    }
    toolbar
}
pub(crate) fn age(at: Option<i64>, now: i64) -> String {
    let Some(at) = at.filter(|n| *n > 0) else {
        return String::new();
    };
    let minutes = (now - at).max(0) / 60000;
    if minutes == 0 {
        "now".into()
    } else if minutes < 60 {
        format!("{minutes}m")
    } else if minutes < 1440 {
        format!("{}h", minutes / 60)
    } else {
        format!("{}d", minutes / 1440)
    }
}
pub(crate) fn session_mosaic(id: &str, title: &str) -> El {
    session_icon(
        &Identity::from_row(&json!({"sessionID":id,"title":title})),
        false,
    )
}
fn queue_row(s: &State, r: &Value, compact: bool, rail: bool) -> El {
    let id = field(r, "id").to_owned();
    let active = s.selected.as_ref() == Some(&id);
    let approval = approvals::is_approval(r);
    let receipt = s.approvals.receipt(&id);
    let read = receipt.is_some()
        || !approval
            && s.read
                .contains(&(id.clone(), r["revision"].as_i64().unwrap_or(1)));
    let body = field(r, "body");
    let (preview, more) = if approval {
        approvals::queue_title(r)
    } else {
        (queue_preview(body), String::new())
    };
    let identity = Identity::from_row(r);
    let waiting = is_waiting(s, r);
    let (elapsed, age_tone) = if let Some(receipt) = receipt {
        (receipt.decision.status().to_owned(), g::OK)
    } else {
        (
            age(r["createdAt"].as_i64(), s.now().timestamp_millis()),
            if waiting { g::SIGNAL } else { MUTED },
        )
    };
    let has_terminal = crate::sidekick_terminal::has_tabs(s, r);
    let dot = || el().size(5., 5.).radius(3.).fill(paint(g::OK));
    let mut sub = row()
        .gap(5.)
        .center_y()
        .min_w(0.)
        .child(session_icon(&identity, false).key(format!("row-session-{id}")))
        .child(source_icon(&identity).key(format!("row-host-{id}")));
    if has_terminal {
        sub = sub.child(dot());
    }
    sub = sub
        .child(el().grow(1.))
        .child(mono(&elapsed, 11., age_tone));
    let session = identity.session_description();
    let host = identity.host_description();
    let title_tone = if read && !active { MUTED } else { INK };
    let title = label(&preview, 13., 500., title_tone).key(format!("row-body-{id}"));
    let visible_title = if approval {
        let mut line = row()
            .w_full()
            .min_w(0.)
            .gap(4.)
            .child(title.shrink().min_w(0.).truncate());
        if !more.is_empty() {
            line = line.child(label(&more, 13., 500., title_tone).key(format!("row-more-{id}")));
        }
        line
    } else {
        // Receipts can become unknown during progressive refresh; preserve glyph metrics.
        title.wrap().max_lines(2)
    };
    let readable_title = if more.is_empty() {
        preview
    } else {
        format!("{preview} {more}")
    };
    let type_icon = if receipt.is_some() {
        approval_tray::check_mark()
    } else {
        type_glyph(r, waiting, read)
    };
    let mut tile = row()
        .key(format!("row-{id}"))
        .role("button")
        .label(format!(
            "{readable_title} · {} · {session} · {host} · {}{}",
            field(r, "priority"),
            elapsed,
            if read && !approval { " · Read" } else { "" }
        ))
        .focusable(true)
        .press_on_return()
        .w_full()
        .min_h(52.)
        .radius(4.)
        .py(7.)
        .px(SIDEBAR_ITEM_PADDING)
        .gap(if rail { 5. } else { 14. })
        .center_y()
        .fill(paint(if active { g::SELECTED } else { QUEUE }))
        .border(1., paint(if active { g::LINE } else { g::CLEAR }))
        .hover_fill(paint(g::SELECTED))
        .focus_light()
        // Refresh and focus must not interpolate row geometry or crossfade text.
        .frame_motion(rune::Anim::INSTANT)
        .transition_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
        .chain_on_focus_change({
            let id = id.clone();
            move |s: &mut State, focused, tx| {
                if focused {
                    approvals::focus_card(s, &id);
                    if sidekick::visible(s) && s.approvals.receipt(&id).is_none() {
                        s.select(id.clone());
                        sidekick::reconcile(s, tx);
                    }
                }
            }
        })
        .on_press({
            let id = id.clone();
            move |s: &mut State, tx: &mut Tx| {
                tx.instant();
                if s.approvals.receipt(&id).is_some() && s.selected.as_deref() != Some(&id) {
                    return;
                }
                s.select(id.clone());
                sidekick::reconcile(s, tx);
                if tx.by_keys() || compact {
                    tx.focus_when_shown("reader-pane", tx.by_keys());
                }
            }
        });
    if rail {
        tile = tile
            .child(
                type_icon
                    .key(format!("queue-type-{id}"))
                    .transition(rune::Transition::none()),
            )
            .child(
                session_icon(&identity, false)
                    .key(format!("row-session-{id}"))
                    .transition(rune::Transition::none()),
            );
        if has_terminal {
            tile = tile.child(dot().transition(rune::Transition::none()));
        }
    } else {
        tile = tile
            .child(
                col()
                    .transition(rune::Transition::none())
                    .w(14.)
                    .pb(14.)
                    .child(type_icon.key(format!("queue-type-{id}"))),
            )
            .child(
                col()
                    .transition(rune::Transition::none())
                    .grow(1.)
                    .min_w(0.)
                    .gap(3.)
                    .child(visible_title)
                    .child(sub),
            );
    }
    if waiting {
        let surface = paint(if active { g::SELECTED } else { QUEUE });
        tile = tile
            .linear_gradient(
                90.,
                [
                    (
                        0.,
                        paint(if active {
                            g::WAIT_SELECTED
                        } else {
                            g::WAIT_BASE
                        }),
                    ),
                    (0.36, surface),
                    (1., surface),
                ],
            )
            .child(el().absolute(0., 12.).size(3., 28.).fill(paint(g::SIGNAL)));
    }
    if receipt.is_some() {
        tile.opacity(0.65)
    } else {
        tile
    }
}
/// The idle handoff published the session's final message on its behalf.
pub(crate) fn captured(r: &Value) -> bool {
    field(&r["card"], "origin") == "capture"
}
pub(crate) fn type_glyph(r: &Value, blocker: bool, read: bool) -> El {
    let kind = field(&r["card"], "kind");
    // The paths have different left bearings. Move only the ink so the
    // 14 pt slot still holds the text next to each mark in place.
    let (path, left) = match kind {
        _ if approvals::is_approval(r) => (
            "M6.5 8a2.5 2.5 0 1 1-3.54 3.54A2.5 2.5 0 0 1 6.5 8ZM6.5 8l5.2-5.2m-2.8 2.8 1.8 1.8",
            0.5,
        ),
        // Captured from the session: a message bubble inside capture corners.
        _ if captured(r) => (
            "M1.6 4.2V1.6h2.6M9.8 1.6h2.6v2.6M12.4 9.8v2.6H9.8M4.2 12.4H1.6V9.8M4.2 4.4h5.6v3.6H7.4L5.6 9.8V8H4.2Z",
            0.,
        ),
        "decision" => ("M7 1.6 12.4 7 7 12.4 1.6 7Z", 0.5),
        "checklist" => (
            "M1.8 3.6h1.6M1.8 7h1.6M1.8 10.4h1.6M6 3.6h6.2M6 7h6.2M6 10.4h6.2",
            0.75,
        ),
        "review" => (
            "M1.2 7C2.8 4.2 4.8 3 7 3s4.2 1.2 5.8 4C11.2 9.8 9.2 11 7 11S2.8 9.8 1.2 7ZM5.3 7a1.7 1.7 0 1 0 3.4 0a1.7 1.7 0 1 0-3.4 0",
            0.25,
        ),
        _ if priority(r) == 2 => ("M3 1.8h8v10.4H3ZM5.2 5h3.6M5.2 7.4h3.6", 2.),
        _ => ("M2 2.6h10v7H6.2L3.6 12V9.6H2Z", 1.),
    };
    let ink = Shape::new().stroke_svg(
        path,
        1.25,
        rune::LineCap::Round,
        paint(if read {
            MUTED
        } else if blocker {
            g::SIGNAL
        } else {
            g::SECONDARY
        }),
    );
    el().size(14., 14.)
        .child(el().absolute(-left, 0.).size(14., 14.).shape(ink))
}
fn empty_panel(title: &str, detail: &str) -> El {
    empty_panel_with_mark(
        title,
        detail,
        el().size(34., 34.)
            .center()
            .child(brand_mark("empty-queue-brand", 28., g::DECORATIVE)),
    )
}
fn empty_panel_with_mark(title: &str, detail: &str, mark: El) -> El {
    let panel = col()
        .grow(1.)
        .min_w(0.)
        .center()
        .padding(24.)
        .gap(10.)
        .child(mark)
        .child(label(title, 20., 610., INK).wrap());
    if detail.is_empty() {
        panel
    } else {
        panel.child(label(detail, 14., 400., MUTED).wrap().max_w(340.))
    }
}
fn empty_queue(s: &State) -> El {
    if !s.stale.is_empty() && !s.loaded {
        return empty_panel("Inbox unavailable", "Check the connection and refresh.");
    }
    if !s.loaded || (s.synced.is_none() && s.has_pending("snapshot.progressive")) {
        return empty_panel("Connecting…", "");
    }
    if s.hidden {
        return empty_panel(
            "Nothing hidden",
            "Archived and snoozed messages appear here.",
        );
    }
    let upcoming = s
        .rows
        .iter()
        .filter_map(|r| s.hidden_state(r)?.get("until")?.as_i64())
        .collect::<Vec<_>>();
    if let Some(next) = upcoming
        .iter()
        .min()
        .and_then(|at| DateTime::from_timestamp_millis(*at))
    {
        return empty_panel(
            "You’re caught up",
            &format!(
                "{} snoozed. Next returns {}.",
                upcoming.len(),
                next.with_timezone(&Local).format("%a %H:%M")
            ),
        );
    }
    empty_panel("You’re caught up", "")
}
fn is_waiting(s: &State, row: &Value) -> bool {
    priority(row) == 0
        && s.approvals.receipt(field(row, "id")).is_none()
        && (field(row, "source") == "native" || field(row, "disposition") == "open")
        && s.hidden_state(row).is_none()
}
fn sidebar(s: &State, compact: bool, rail: bool, width: f32) -> El {
    let rows = s.queue();
    let hidden = s.hidden;
    let mut contents = col()
        .key("queue-scroll")
            .on_scroll_offset(s.track_scroll("queue-scroll"))
        .grow(1.)
        .min_h(0.)
        .px(SIDEBAR_FRAME_INSET)
        .pb(14.)
        .gap(2.)
        .scroll(ScrollSpec::default())
        .scroll_edge_fade(9.);
    let mut group = None;
    let mut urgency = None;
    for r in rows.iter() {
        let rank = priority(r);
        if urgency != Some(rank) {
            urgency = Some(rank);
            group = None;
            let waiting_count = if rank == 0 && !hidden {
                rows.iter().filter(|v| is_waiting(s, v)).count()
            } else {
                0
            };
            let retained_approval = !hidden
                && s.selected
                    .as_deref()
                    .is_some_and(|id| s.approvals.receipt(id).is_some());
            let title = match rank {
                0 if waiting_count > 0 || retained_approval => "Waiting for you",
                0 => "Blocking",
                1 => "Requests",
                _ => "Updates",
            };
            let tone = match rank {
                0 => g::SIGNAL,
                1 => BLUE,
                _ => g::SECONDARY,
            };
            let count = if rank == 0 && !hidden {
                waiting_count
            } else {
                rows.iter().filter(|row| priority(row) == rank).count()
            };
            let heading = g::section(
                title,
                count,
                tone,
                Some(width - SIDEBAR_CONTENT_INSET * 2.),
                Some(format!("section-count-{rank}")),
            )
            .key(format!("queue-urgency-{rank}"))
            .h(30.)
            .px(SIDEBAR_ITEM_PADDING);
            contents = contents.child(if rail {
                if waiting_count > 0 {
                    row()
                        .key(format!("queue-urgency-{rank}"))
                        .h(28.)
                        .center()
                        .border_sides([0.; 4], paint(RULE))
                        .child(
                            mono(waiting_count.to_string(), 12., g::SIGNAL)
                                .transition(rune::Transition::none()),
                        )
                } else {
                    el().key(format!("queue-urgency-{rank}"))
                        .transition(rune::Transition::none())
                        .h(9.)
                        .border_sides([1., 0., 0., 0.], paint(RULE))
                }
            } else {
                heading
            });
        }
        let next = queue_project(r);
        if !rail && group.as_ref() != Some(&next) && (!next.0 || group.is_some()) {
            let first = group.is_none();
            let key = format!("queue-project-{rank}-{next:?}");
            let mut heading = row()
                .key(&key)
                .transition(rune::Transition::none())
                .h(if first { 26. } else { 32. })
                .pt(if first { 0. } else { 8. })
                .gap(15.)
                .center_y()
                .px(SIDEBAR_ITEM_PADDING);
            if let Some(glyph) = row_project_glyph(r) {
                heading = heading.child(glyph.key(format!("{key}-glyph")));
            }
            contents = contents.child(
                heading.child(
                    label(queue_project_label(r), 12., 600., BLUE)
                        .help(queue_project_label(r))
                        .truncate(),
                ),
            );
            group = Some(next);
        }
        contents = contents.child(queue_row(s, r, compact, rail));
    }
    if rows.is_empty() && compact {
        contents = contents.child(empty_queue(s));
    }
    let mut sidebar = col().h_full().min_h(0.).fill(paint(QUEUE)).pt(8.);
    if hidden && !rail {
        sidebar = sidebar.child(
            label("Archived & snoozed", 20., 600., INK)
                .key("queue-archived-heading")
                .transition(rune::Transition::none())
                .pl(20.),
        );
    }
    let archived = if hidden {
        "Back to inbox"
    } else {
        "Archived & snoozed"
    };
    sidebar.child(contents).child(
        row()
            .instant_changes()
            .px(SIDEBAR_FRAME_INSET)
            .h(48.)
            .border_sides([1., 0., 0., 0.], paint(RULE))
            .center_y()
            .child(if rail {
                icon_control(
                    "hidden-toggle",
                    archived,
                    "M2 3h12v3H2ZM3 6v7h10V6M6 8.5h4",
                    hidden,
                    State::hidden_view,
                )
            } else {
                control_face(
                    "hidden-toggle",
                    archived,
                    hidden,
                    row()
                        .center_y()
                        .gap(6.)
                        .child(label(
                            archived,
                            12.5,
                            500.,
                            if hidden { BLUE } else { g::BODY },
                        ))
                        .child(mono("X", 11., MUTED)),
                    State::hidden_view,
                )
                .help(format!("{archived} (Shift-X)"))
                .px(SIDEBAR_ITEM_PADDING)
            })
            .child(el().grow(1.).transition(rune::Transition::none()))
            .children((!hidden && !rail).then(|| {
                let action = if s.include_settled {
                    "Hide settled messages"
                } else {
                    "Include settled messages"
                };
                icon_control(
                    "settled-filter",
                    action,
                    "M2 3h12M4 7h8M6.5 11h3",
                    s.include_settled,
                    State::toggle_settled,
                )
                .transition(rune::Transition::none())
                .checked(s.include_settled)
                .help(format!("{action} (Shift-H)"))
            })),
    )
}
fn sidekick_toggle(s: &State) -> El {
    let target = projects::sidekick_open_name(s)
        .map(|name| format!("Open {} in sidekick", g::session_title(name)));
    icon_control_tx(
        "open-session",
        if sidekick::visible(s) {
            "Close sidekick"
        } else {
            target.as_deref().unwrap_or("Open sidekick (o)")
        },
        "M2 3h12v10H2ZM9.8 3v10",
        sidekick::visible(s),
        sidekick::visible(s) || sidekick::can_open(s),
        |s, tx| {
            if sidekick::visible(s) {
                sidekick::close(s, tx);
            } else {
                sidekick::open(s, tx);
            }
        },
    )
    .preserve_focus_on_press(true)
    .hover_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
    .press_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
}

fn thread_actions(s: &State, r: &Value) -> El {
    let tools = row()
        .key("thread-actions")
        .center_y()
        .gap(2.)
        .frame_motion(rune::Anim::INSTANT);
    let item = read_item(r);
    if s.hidden {
        tools.child(icon_control(
            "restore",
            "Restore",
            "M2 7h3l1.5 2h3L11 7h3v6H2ZM8 6.5V1.5M5.7 3.8 8 1.5l2.3 2.3",
            false,
            move |s| {
                s.restore_item(item.clone());
            },
        ))
    } else {
        let (archive_name, archive_help) = archive_scope(r);
        tools
            .child(
                icon_control(
                    "archive",
                    archive_name,
                    "M1.5 2.5h13V6h-13ZM3 6v7h10V6M6.4 8.6h3.2",
                    false,
                    move |s| s.archive_item(item.clone()),
                )
                .help(archive_help),
            )
            .child(
                icon_control(
                    "snooze",
                    "Snooze for…",
                    "M8 1.5a6.5 6.5 0 1 1 0 13 6.5 6.5 0 1 1 0-13ZM8 4v4l2.7 1.6",
                    s.snooze.is_some(),
                    |s| s.open_snooze(false),
                )
                .on_press(|s: &mut State, tx: &mut rune::Tx| {
                    s.open_snooze(false);
                    s.snooze_animated = !tx.by_keys();
                    if s.snooze_animated {
                        tx.animated();
                    } else {
                        tx.instant();
                    }
                }),
            )
    }
}

fn row_project_glyph(row: &Value) -> Option<El> {
    project_glyph(field(&row["projects"][0], "path"))
}

fn reader_context(s: &State, r: &Value, leading: El) -> El {
    let project = project(r);
    let waiting = is_waiting(s, r);
    let answered = s.approvals.receipt(field(r, "id")).is_some();
    let (kind, kind_tone) = if answered {
        ("Answered", g::OK)
    } else if field(&r["card"], "kind") == "checklist" {
        ("Checklist", g::META)
    } else if waiting {
        ("Waiting for you", g::SIGNAL)
    } else {
        (
            match field(&r["card"], "kind") {
                _ if captured(r) => "Captured",
                "decision" => "Decision",
                "review" => "Review",
                "question" => "Question",
                _ if approvals::is_approval(r) => "Approval",
                _ => "Update",
            },
            g::META,
        )
    };
    let mark = if answered {
        approval_tray::check_mark()
    } else {
        type_glyph(r, waiting, false)
    };
    let mut context = leading
        .child(mark.key("reader-context-icon").min_w(14.))
        .child(label(kind, 11.5, 550., kind_tone).key("reader-context-kind"));
    if !project.is_empty() {
        context = context.child(mono("·", 11., MUTED));
        if let Some(glyph) = row_project_glyph(r) {
            context = context.child(glyph.key("reader-context-project-glyph"));
        }
    }
    if local_project_path(r).is_some() {
        let link = label(project, 12., 500., BLUE)
            .help("View project")
            .key("project-link")
            .shrink()
            .truncate()
            .role("link")
            .focusable(true)
            .press_on_return()
            .focus_light()
            .on_press(State::visit_linked_project);
        context = context.child(link);
    } else if !project.is_empty() {
        context = context.child(
            label(project, 12., 500., MUTED)
                .shrink()
                .truncate()
                .help(project),
        );
    }
    context
}

fn reader_identity(s: &State, r: &Value, identity: &Identity, leading: bool) -> El {
    let linked = project_history_session(r).is_some();
    let name = label(
        &identity.name,
        12.,
        450.,
        if linked { BLUE } else { g::SECONDARY },
    )
    .key("reader-session-name")
    .truncate();
    let name = if linked {
        name.help(format!("View history · {}", identity.session_description()))
            .role("link")
            .focusable(true)
            .press_on_return()
            .focus_light()
            .on_press(State::visit_linked_session)
    } else {
        name.help(identity.session_description())
    };
    row()
        .key("reader-identity")
        .min_w(140.)
        .shrink()
        .gap(4.)
        .center_y()
        .child(session_icon(identity, leading).key("reader-session-icon"))
        .child(name)
        .child(
            row().w(56.).min_w(56.).center().child(
                label(s.session_status_text(), 11., 500., s.session_status_tone())
                    .key("reader-session-status")
                    .px(4.)
                    .py(2.)
                    .radius(4.)
                    .fill(paint(g::NEUTRAL_BADGE))
                    .max_lines(1)
                    .role("status")
                    .help(s.session_status_description()),
            ),
        )
        .child(source_icon(identity).key("reader-source-icon"))
        .child(
            label(crate::ui::session_host::reader_label(field(r, "sessionID"), &identity.host), 11., 550., g::SECONDARY)
                .key("reader-host-name")
                .min_w(36.)
                .max_w(112.)
                .truncate()
                .help(identity.host_description()),
        )
}

fn compact_back(s: &State) -> El {
    let waiting = s.queue().into_iter().filter(|v| is_waiting(s, v)).count();
    control_face(
        "back-queue",
        &format!("‹ Inbox · {waiting} waiting"),
        false,
        row()
            .gap(4.)
            .center_y()
            .child(label("‹ Inbox ·", 12.5, 500., g::BODY))
            .child(label(
                format!("{waiting} waiting"),
                12.5,
                500.,
                if waiting > 0 { g::SIGNAL } else { g::META },
            )),
        |s| s.compact_reader = false,
    )
    .w(138.)
    .border(1., paint(g::LINE))
}

fn reader_surface(pane: El) -> El {
    pane.fill(paint(PANEL))
        .corners([0., 0., g::READER_RADIUS, g::READER_RADIUS])
        .clip_rounded(g::READER_RADIUS)
}

fn reader(s: &State, cx: &mut Cx<State>, compact: bool) -> El {
    let Some(r) = s.selected_row() else {
        if s.queue().is_empty() {
            return reader_surface(empty_queue(s));
        }
        return reader_surface(empty_panel_with_mark(
            "Select a message",
            "",
            brand_mark("empty-reader-brand", 34., g::SECONDARY),
        ));
    };
    let identity = Identity::from_row(r);
    let width = cx.window_size().0;
    let pane_width = reader_width(s, width, compact);
    let mut scroll = col()
        .key("reader-scroll")
            .on_scroll_offset(s.track_scroll("reader-scroll"))
        .radius(g::READER_RADIUS)
        .focus_light()
        .chain_on_focus_change(|s: &mut State, focused, _| s.selecting_text = focused)
        .grow(1.)
        .min_h(0.)
        .scroll(ScrollSpec::default())
        // A 16 pt linear taper with a half-point transparent toe keeps
        // the contrast under 10% in the final 2 pt before the composer.
        .scroll_fade(
            ScrollFade::strength(16.).with_end(
                ScrollFade::strength(16.)
                    .full_at(1.)
                    .stops(&[(0.03125, 0.)]),
            ),
        )
        .scroll_margin(16.);
    let identity_row = || {
        row()
            .key("reader-wrapped-identity")
            .transition(rune::Transition::none())
            .w_full()
            .px(g::READER_INSET)
            .child(reader_identity(s, r, &identity, true))
    };
    if compact {
        let controls = row()
            .w_full()
            .px(g::READER_INSET)
            .gap(8.)
            .center_y()
            .child(compact_back(s));
        let context = reader_context(s, r, row().min_w(0.).shrink().gap(5.).center_y());
        let header = col().w_full().gap(6.);
        let header = if width < COMPACT_TITLE_ACTIONS {
            header
                .child(
                    controls
                        .child(el().grow(1.))
                        .child(thread_actions(s, r))
                        .child(sidekick_toggle(s)),
                )
                .child(context.px(g::READER_INSET))
        } else {
            header.child(controls.child(context))
        };
        scroll = scroll.child(header.child(identity_row()));
    } else if pane_width < SINGLE_LINE_CONTEXT {
        scroll = scroll.child(identity_row());
    }
    let mut content = col()
        .key("reader-content")
        .w_full()
        .px(g::READER_INSET)
        .pt(6.)
        .pb(20.)
        .gap(10.);
    if approvals::is_approval(r) {
        let width = pane_width - 2. * g::READER_INSET;
        return reader_surface(
            col()
                .grow(1.)
                .min_w(0.)
                .min_h(0.)
                .child(
                    col()
                        .key("reader-pane")
                        .radius(g::READER_RADIUS)
                        .role("region")
                        .label("Approval tray")
                        .focusable(true)
                        .no_focus_ring()
                        .grow(1.)
                        .min_h(0.)
                        .child(scroll.child(approval_tray::content(s, r, content, width))),
                )
                .child(approval_tray::footer(s, width)),
        );
    }
    let (heading, rest) = if field(&r["card"], "kind") == "goal" {
        // The queue body is a triage summary. The goal renderer owns the
        // outcome headline and discloses the original assignment separately.
        ("", "")
    } else {
        reader::split_message(field(r, "body"))
    };
    let message = cards::message_target(r);
    let mut intro = col().key("reader-message").w_full().gap(8.);
    if !heading.is_empty() {
        intro = intro.child(cards::markdown_title(heading, message));
    }
    if !rest.is_empty() {
        intro = intro.child(cards::markdown(rest, message));
    }
    if !heading.is_empty() || !rest.is_empty() {
        content = content.child(intro);
    }
    if let Some(hidden) = s.hidden_state(r) {
        let when = hidden["until"]
            .as_i64()
            .and_then(DateTime::from_timestamp_millis)
            .map(|at| {
                format!(
                    "Snoozed until {}",
                    at.with_timezone(&Local).format("%a %d %b, %H:%M")
                )
            })
            .unwrap_or_else(|| "Archived".into());
        content = content.child(label(when, 13., 550., BLUE));
    }
    content = content.child(cards::view(s, cx));
    if let Some(thread) = reader::history(s, r, || session_icon(&identity, false)) {
        content = content.child(thread);
    }
    let id = field(r, "id").to_owned();
    let revision = r["revision"].as_i64().unwrap_or(1);
    let pane = col()
        .key(if s.selection_fallback {
            format!("fallback-{id}-{revision}")
        } else {
            format!("displayed-{id}-{revision}")
        })
        .on_visible(move |s: &mut State, visible, tx| {
            if visible
                && tx.window_visible()
                && s.selected_row().is_some_and(|r| {
                    field(r, "id") == id && r["revision"].as_i64().unwrap_or(1) == revision
                })
            {
                s.mark_displayed();
            }
        })
        .grow(1.)
        .min_w(0.)
        .min_h(0.)
        .child(cards::reader_zone(
            s,
            col()
                .key("reader-pane")
                .radius(g::READER_RADIUS)
                .role("region")
                .label("Thread content")
                .focusable(true)
                .focus_light()
                .chain_on_focus_change(|s: &mut State, focused, _| s.reading = focused)
                .grow(1.)
                .min_h(0.)
                .child(cards::reader_selection(scroll.child(content))),
        ))
        .child(cards::footer(s, compact, cx));
    reader_surface(pane)
}
fn snooze_menu(s: &State, index: usize, reduced: bool, anchor: &str, compact: bool) -> El {
    let mut menu = col()
        .key("snooze-menu")
        .role("dialog")
        .label("Snooze for")
        .w(220.)
        .px(4.)
        .py(6.)
        .gap(2.)
        .anchored_fit(anchor, Side::Bottom, Align::End, 6.)
        .fill(paint(PANEL))
        .radius(5.)
        .border(1., paint(g::POPOVER_BORDER))
        .shadow(
            12.,
            28.,
            rune::Color::BLACK.alpha(if g::is_dark() { 0.5 } else { 0.16 }),
        )
        .modal(true, |s: &mut State| s.snooze = None)
        .key_layer(move |s, e, tx| keyboard::key(s, e, tx, compact));
    if s.snooze_animated {
        let ease = g::EASE_OUT;
        menu = menu
            .transition(if reduced {
                rune::Transition::opacity()
            } else {
                rune::Transition::scale_anchor(0.97, rune::Vec2::new(1., 0.))
            })
            .transition_motion(
                rune::Curve::tween(0.14, ease),
                rune::Curve::tween(0.10, ease),
            );
    } else {
        menu = menu.transition_motion(rune::Anim::INSTANT, rune::Anim::INSTANT);
    }
    for (i, name) in ["One hour", "Tomorrow", "Next week"].iter().enumerate() {
        let time = deadline(i, s.now())
            .map(|at| {
                at.format(if i == 2 { "%a %H:%M" } else { "%H:%M" })
                    .to_string()
            })
            .unwrap_or_default();
        menu = menu.child(
            row()
                .key(format!("snooze-{i}"))
                .role("button")
                .label(*name)
                .focusable(true)
                .chain_on_focus_change(move |s: &mut State, focused, _| {
                    if focused && let Some((_, index)) = s.snooze.as_mut() {
                        *index = i;
                    }
                })
                .h(32.)
                .center_y()
                .px(9.)
                .gap(6.)
                .radius(4.)
                .fill(paint(if index == i { g::SEGMENT } else { PANEL }))
                .hover_fill(paint(g::SEGMENT))
                .focus_light()
                .child(label(*name, 13., 500., INK))
                .child(el().grow(1.))
                .child(mono(time, 11., MUTED))
                .on_press(move |s: &mut State| s.confirm_snooze(i)),
        );
    }
    menu
}
fn legend(s: &State, width: f32, compact: bool) -> El {
    let embedded = s.sidekick.focus && sidekick::visible(s);
    let active = sidekick::active(s).filter(|_| embedded);
    let mode = if active == Some(sidekick::Stop::Browser) {
        "BROWSER"
    } else if matches!(active, Some(sidekick::Stop::Terminal(_))) {
        "TERMINAL"
    } else if s.close_prompt {
        "CONFIRM"
    } else if s.help {
        "HELP"
    } else if s.snooze.is_some() {
        "SNOOZE"
    } else if let Some(mode) = projects::work::menu_mode(s).filter(|_| s.show_projects) {
        mode
    } else if s.editing {
        "INSERT"
    } else if s.selecting_text {
        "VISUAL"
    } else if s.leader {
        "CTRL-X"
    } else {
        "NORMAL"
    };
    let mut bar = row()
        .key("keyboard-legend")
        .instant_changes()
        .w_full()
        .min_h(32.)
        .center_y()
        .px(12.)
        .gap(14.)
        .fill(paint(QUEUE))
        .border_sides([1., 0., 0., 0.], paint(RULE))
        .child(g::caption(mode, BLUE));
    let modal = s.close_prompt || s.help || s.snooze.is_some() || projects::work::menu_open(s);
    let pinned = !embedded && !s.editing && !s.selecting_text && !s.leader && !modal;
    let keys = || {
        control_face(
            "footer-keys",
            "Keyboard shortcuts",
            false,
            mono("?  keys", 11., INK),
            |s| s.help = true,
        )
        .px(4.)
        .help("Keyboard shortcuts (? or F1)")
    };
    let project_error = if s.show_projects {
        projects::refresh_error(s)
    } else {
        None
    };
    let contextual_reason = s.show_projects && project_error.is_none() && s.notice.is_empty();
    let status = if s.show_projects {
        project_error.as_deref().unwrap_or_else(|| {
            if s.notice.is_empty() {
                projects::sidekick_reason(s).unwrap_or_default()
            } else {
                &s.notice
            }
        })
    } else if s.show_sessions || !s.notice.is_empty() {
        &s.notice
    } else {
        &s.stale
    };
    let status_copy = g::system_copy(status);
    let status = status_copy.as_str();
    let notice = (!embedded && !status.is_empty() && !modal && !s.leader).then(|| {
        let mut line = row().h(24.).min_w(0.).grow(1.).center_y().gap(6.);
        if !contextual_reason {
            line = line
                .child(glyph("M8 1.8 15 14H1ZM8 6v3.5M8 11.6v.2", g::SIGNAL).key("footer-warning"));
        }
        line.child(
            label(status, 12., 450., INK)
                .key("footer-notice")
                .role("status")
                .label(status)
                .help(status)
                .truncate()
                .min_w(0.)
                .grow(1.),
        )
    });
    bar = if s.leader {
        bar.py(7.)
            .flex_wrap()
            .key_layer(move |s, e, tx| keyboard::key(s, e, tx, compact))
    } else {
        bar.h(32.)
    };
    let approval = !s.show_projects && !s.show_sessions && approvals::selected(s);
    let mut space = width - if pinned && !approval { 230. } else { 100. };
    let mut hints = if embedded {
        sidekick::focused_hints(s)
    } else if s.help {
        vec![("j/k", "Scroll"), ("Esc", "Close help")]
    } else {
        keyboard::screen_hints(s, compact)
    };
    if s.show_projects && pinned {
        // Keep the embedded terminal discoverable before work actions consume the row.
        hints.sort_by_key(|(key, _)| match *key {
            "o / ⌘]" | "⌘W" => 0,
            "z" | "d" | "x" | "b" => 1,
            _ => 2,
        });
    }
    for (key, action) in hints {
        if pinned
            && !approval
            && !(s.show_projects && matches!(key, "d" | "l / Enter" | "Enter"))
            && !matches!(
                key,
                "j/k"
                    | "l"
                    | "a"
                    | "c"
                    | "x"
                    | "z"
                    | "b"
                    | "o"
                    | "⌘W"
                    | "o / Enter"
                    | "o / ⌘]"
                    | "h / Esc"
            )
        {
            continue;
        }
        let action = match key {
            "i" => "Edit",
            "d" if !s.show_projects => "Done",
            "u" => "Unable",
            "w" if !s.leader => "Save step",
            "-" => "Reopen",
            _ => action,
        };
        let estimate = (key.chars().count() + action.chars().count()) as f32 * 7. + 24.;
        if !s.leader && estimate > space {
            continue;
        }
        space -= estimate;
        let mut hint = row()
            .gap(5.)
            .center_y()
            .child(g::key_label(key, INK))
            .child(label(action, 11.5, 450., MUTED));
        if key == "o / ⌘]"
            && let Some(name) = projects::sidekick_open_name(s)
        {
            hint = hint.help(format!("Open {} in sidekick", g::session_title(name)));
        }
        bar = bar.child(hint);
    }
    if let Some(notice) = notice {
        bar = bar.child(notice);
    } else {
        bar = bar.child(el().grow(1.));
    }
    if pinned {
        bar = bar.child(keys());
    } else if embedded && width >= 820. {
        let destination = if active == Some(sidekick::Stop::Browser) {
            "page"
        } else {
            "terminal"
        };
        bar = bar.child(label(
            format!("All other keys go to the {destination}"),
            11.5,
            450.,
            MUTED,
        ));
    }
    bar
}
pub(crate) fn reader_width(s: &State, width: f32, compact: bool) -> f32 {
    if let Some(layout) = sidekick::layout(s, width) {
        layout.card
    } else if compact {
        width
    } else {
        width - sidebar_width(s, width)
    }
}

pub(crate) fn sidebar_width(s: &State, width: f32) -> f32 {
    s.sidebar_width
        .unwrap_or_else(|| (width * 340. / 1080.).clamp(288., 370.))
        .clamp(220., (width - 380.).max(220.))
}

pub(crate) fn sidebar_split(s: &State, width: f32, queue: El, reader: El) -> El {
    fn set(s: &mut State, points: Option<f32>) {
        s.sidebar_width = points;
        #[cfg(target_os = "macos")]
        if !s.demo {
            opencode_inbox::macos_status::set_sidebar_width(points);
        }
    }
    rune_kit::SplitPane::horizontal(sidebar_width(s, width) / width, queue, reader)
        .key("sidebar-split")
        .handle_key("sidebar-divider")
        .label("Resize sidebar")
        .min_sizes(220., 380.)
        .divider_width(0.)
        .handle_size(10.)
        .tab_stop(false)
        .on_change_tx(move |s: &mut State, ratio, tx| {
            tx.instant();
            set(s, Some(width * ratio));
        })
        .on_double_press_tx(|s: &mut State, tx: &mut Tx| {
            tx.instant();
            set(s, None);
        })
        .build(&rune_kit::Kit::neutral(g::is_dark()))
        .grow(1.)
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    g::use_system_appearance(cx.system_dark());
    cx.foreground(paint(g::BODY));
    cx.focus_ring(g::FOCUS_WIDTH, -g::FOCUS_WIDTH, paint(g::FOCUS));
    g::focus_context(
        s.focus_light.clone(),
        s.focus_motion_active() && !cx.is_reduced_motion() && !cx.system_increased_contrast(),
    );
    let width = cx.window_size().0;
    let sidekick_layout = sidekick::layout(s, width);
    let compact = if s.show_projects {
        sidekick_layout
            .as_ref()
            .map_or(width < 740., |layout| layout.queue == 0.)
    } else {
        sidekick_layout.is_none() && width < 740.
    };
    let pane = if s.show_sessions {
        let panes = row().key("sessions-panes").instant_entrances().min_w(0.);
        if compact {
            panes.child(if s.sessions.reader {
                super::sessions::reader(s, true, cx).w_full()
            } else {
                super::sessions::sidebar(s, true, cx).w_full()
            })
        } else {
            let queue = sidebar_width(s, width);
            panes
                .child(super::sessions::sidebar(s, false, cx).w(queue).min_w(queue))
                .child(super::sessions::reader(s, false, cx).grow(1.).min_w(0.))
                .child(sidebar_split(s, width, el(), el()).pin(
                    Some(0.),
                    Some(0.),
                    Some(0.),
                    Some(0.),
                ))
        }
    } else if s.show_projects {
        let mut panes = row().key("projects-panes").instant_entrances().min_w(0.);
        if !sidekick_layout
            .as_ref()
            .is_some_and(|layout| layout.expanded)
        {
            panes = panes.child(projects::view(s, cx).grow(1.).min_w(0.));
        }
        if let Some(layout) = &sidekick_layout {
            panes = mount_sidekick(s, cx, layout, width, panes);
        }
        panes
    } else if compact {
        if s.compact_reader && s.selected.is_some() {
            reader(s, cx, true)
        } else {
            sidebar(s, true, false, width).w_full()
        }
    } else {
        // Divider controls overlay the panes so opening the sidekick does not
        // reparent the queue and reader, or reset their focus and scroll state.
        let mut panes = row().key("inbox-panes").instant_entrances().min_w(0.);
        if !sidekick_layout
            .as_ref()
            .is_some_and(|layout| layout.expanded)
        {
            let queue = sidekick_layout
                .as_ref()
                .map_or_else(|| sidebar_width(s, width), |layout| layout.queue);
            panes = panes
                .child(
                    sidebar(s, false, queue == sidekick::RAIL_WIDTH, queue)
                        .key("sidekick-queue")
                        .w(queue)
                        .min_w(queue),
                )
                .child(reader(s, cx, false).grow(1.).min_w(0.));
        }
        if let Some(layout) = &sidekick_layout {
            panes = mount_sidekick(s, cx, layout, width, panes);
        } else {
            panes = panes.child(sidebar_split(s, width, el(), el()).pin(
                Some(0.),
                Some(0.),
                Some(0.),
                Some(0.),
            ));
        }
        panes
    };
    let mut root = col()
        .key("window")
        .on_layout_tx(sidekick::window_layout)
        .on_paste_content(|s: &mut State, content, tx| {
            if s.show_sessions || sidekick::embedded_focus(s, tx) {
                return;
            }
            if s.show_projects {
                projects::pane_paste(s, content, tx);
            } else {
                cards::reader_paste(s, content, tx);
            }
        })
        .on_key_preview(move |s: &mut State, e, tx| {
            if !s.show_sessions && sidekick::chord(s, e, tx) {
                return true;
            }
            if sidekick::embedded_focus(s, tx) {
                return false;
            }
            s.notice.clear();
            keyboard::workspace_chord(s, e, tx)
                || (!s.show_sessions && approvals::preview_key(s, e, tx, compact))
                || keyboard::send_chord(s, e, compact)
        })
        .on_window_focus(|s: &mut State, focused, tx| {
            s.window_focused = focused;
            crate::sidekick_terminal::window_focus(s, focused);
            if focused {
                if !s.show_sessions && !sidekick::embedded_focus(s, tx) {
                    cards::preview_focus(s, tx);
                }
            } else {
                s.leader = false;
            }
        })
        .w_full()
        .h_full()
        .fill(paint(QUEUE))
        .key_layer(move |s, e, tx| keyboard::key(s, e, tx, compact))
        .child(toolbar(s, width, compact));
    root = root.child(pane.grow(1.).min_h(0.));
    root = root.child(legend(s, width, compact));
    if let Some((_, index)) = &s.snooze {
        let anchor = if compact && !s.compact_reader {
            format!("row-{}", s.selected.as_deref().unwrap_or(""))
        } else {
            "snooze".into()
        };
        root = root.child(snooze_menu(
            s,
            *index,
            cx.is_reduced_motion(),
            &anchor,
            compact,
        ));
    }
    if s.help {
        let help = col()
            .key("keys")
            .role("dialog")
            .label("Keyboard shortcuts")
            .w((width - 32.).min(432.))
            .padding(14.)
            .gap(8.)
            .anchored_fit("keyboard-legend", Side::Top, Align::End, 5.)
            .fill(paint(g::CARD))
            .radius(6.)
            .border(1., paint(g::POPOVER_BORDER))
            .shadow(5., 16., rune::Color::BLACK.alpha(0.14))
            .modal(true, |s: &mut State| s.help = false)
            .key_layer(move |s, e, tx| keyboard::key(s, e, tx, compact))
            .child(label("Keyboard shortcuts", 16., 630., INK));
        let mut list = col()
            .key("keys-scroll")
            .w_full()
            .h((cx.window_size().1 - 150.).clamp(90., 460.))
            .gap(5.)
            .scroll(Default::default());
        for (section, bindings) in keyboard::reference(s, compact) {
            list = list.child(
                row()
                    .pt(8.)
                    .gap(8.)
                    .center_y()
                    .child(g::caption(section, BLUE))
                    .child(el().grow(1.).h(1.).fill(paint(g::LINE))),
            );
            for (binding, name) in bindings {
                list = list.child(
                    row()
                        .w_full()
                        .gap(10.)
                        .child(if binding.contains('↩') {
                            g::key_label(binding, BLUE).w(124.).wrap()
                        } else {
                            mono(binding, 11.5, BLUE).w(124.).wrap()
                        })
                        .child(label(name, 13., 450., INK).min_w(0.).grow(1.).wrap()),
                );
            }
        }
        root = root.child(help.child(list));
    }
    if s.show_projects
        && let Some(menu) = projects::work::menu(s, width, compact)
    {
        root = root.child(menu);
    }
    if s.show_projects && projects::creation_open(s) {
        root = root.child(projects::creation_dialog(s, width));
    }
    for dialog in crate::sidekick_terminal::dialogs(s, cx) {
        root = root.child(dialog);
    }
    if s.close_prompt {
        let quit = s.quit_after_prompt;
        let action = if quit {
            "Quit without saving"
        } else {
            "Close window"
        };
        let dialog=col().key("unsaved-dialog").role("dialog").label("Unsaved edits")
            .padding(20.).gap(14.).w(340.).radius(6.).fill(paint(g::CARD)).border(1.,paint(RULE))
            .shadow(8.,30.,rune::Color::BLACK.alpha(0.20))
            .modal(false,|s:&mut State|s.close_prompt=false)
            .key_layer(move |s,e,tx|keyboard::key(s,e,tx,compact))
            .child(label("Keep your unsaved edits?",19.,630.,INK))
            .child(label(if quit { "Some edits have not been saved. Quitting discards those changes." } else { "Some edits have not been saved. Closing hides the window; you can return to your edits." },14.,450.,MUTED).wrap())
            .child(row().gap(8.).child(control("keep-editing","Keep editing",true,|s|s.close_prompt=false))
                .child(row().padding(7.).role("button").key("discard-close").label(action).focusable(true).press_on_return()
                    .focus_light()
                    .child(label(action,13.,520.,if quit {g::DANGER} else {INK})).on_press(move |s: &mut State, tx: &mut rune::Tx|{s.close_prompt=false; if quit {tx.quit()} else {tx.close_window()}})));
        root = root.child(
            col()
                .absolute(0., 0.)
                .w_full()
                .h_full()
                .center()
                .fill(rune::Color::BLACK.alpha(0.17))
                .child(dialog),
        );
    }
    root
}

fn mount_sidekick(
    s: &State,
    cx: &mut Cx<State>,
    layout: &sidekick::Layout,
    width: f32,
    mut panes: El,
) -> El {
    panes = panes.child(
        sidekick_view::body(s, cx, layout)
            .w(layout.pane)
            .min_w(layout.pane)
            .grow(0.),
    );
    if !layout.expanded {
        panes = panes.child(sidekick_view::divider(layout, width, s.show_projects));
    }
    panes
}
