use super::*;
use crate::{sidekick_browser as browser, sidekick_terminal as terminal};
use sidekick::{Layout, Stop};

const EXPAND: &str = "M9.5 3H13v3.5M13 3 9.2 6.8M6.5 13H3V9.5M3 13l3.8-3.8";
const COLLAPSE: &str = "M13 6.5H9.5V3M9.5 6.5 13 3M3 9.5h3.5V13M6.5 9.5 3 13";
const EXTERNAL: &str = "M6.5 3.5h-3v9h9v-3M9 3h4v4M13 3 7.5 8.5";
const BROWSER: &str = "M14 8a6 6 0 1 1-12 0 6 6 0 0 1 12 0ZM2 8h12M8 2c-4 3-4 9 0 12 4-3 4-9 0-12Z";
const TERMINAL: &str = "M2 3h12v10H2ZM4.5 6l2 2-2 2M8 10h3";
const WARNING: &str = "M8 2.5 14.5 13H1.5ZM8 6v2.6M8 10.7v.2";
const TEMPORARY_PROFILE: &str = "Temporary profile · Site data won’t persist";
const ACTION_WIDTH: f32 = 32.;
const TAB_CLOSE_WIDTH: f32 = 28.;

fn action(
    key: &str,
    name: &str,
    path: &str,
    enabled: bool,
    f: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    icon_control_tx(key, name, path, false, enabled, f)
        .w(ACTION_WIDTH)
        .radius(4.)
        .tab_index(-1)
        .preserve_focus_on_press(true)
        .hover_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
        .press_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
}

fn close_action(stop: Stop, name: &str) -> El {
    action(
        &format!("{}-close", stop.key()),
        &format!("Close {name}"),
        "M5 5l6 6m0-6-6 6",
        true,
        move |s, tx| sidekick::close_tab(s, &stop, tx),
    )
    .w(TAB_CLOSE_WIDTH)
    .transition(rune::Transition::none())
}

fn tab(stop: Stop, name: String, selected: bool, temporary_profile: bool, compact: bool) -> El {
    let key = stop.key();
    let mark = match stop {
        Stop::Browser if temporary_profile => WARNING,
        Stop::Browser => BROWSER,
        Stop::Terminal(_) => TERMINAL,
    };
    let tone = if temporary_profile {
        g::SIGNAL
    } else if selected {
        g::ACCENT
    } else {
        g::SECONDARY
    };
    let choose = stop.clone();
    row()
        .key(&key)
        .h(34.)
        .min_w(0.)
        .px(if compact { 0. } else { 5. })
        .center_y()
        .gap(2.)
        .radius(4.)
        .border(0.5, paint(if selected { g::LINE } else { g::CLEAR }))
        .fill(paint(if selected { g::SEGMENT } else { g::CLEAR }))
        .instant_changes()
        .child(
            row()
                .h(30.)
                .gap(6.)
                .px(if compact { 8. } else { 4. })
                .center_y()
                .min_w(0.)
                .role("button")
                .label(&name)
                .help(if temporary_profile {
                    TEMPORARY_PROFILE
                } else {
                    &name
                })
                .focusable(true)
                .tab_index(-1)
                .preserve_focus_on_press(true)
                .radius(3.)
                .hover_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
                .hover_fill(paint(g::SELECTED))
                .child(glyph(mark, tone))
                .children((!compact).then(|| {
                    label(&name, 12.5, 550., if selected { g::TITLE } else { g::BODY })
                        .truncate()
                        .transition(rune::Transition::none())
                }))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    tx.instant();
                    sidekick::choose(s, choose.clone(), tx)
                }),
        )
        .children((!compact).then(|| {
            if selected {
                close_action(stop, &name)
            } else {
                // Keep tab geometry stable when another tab becomes active.
                el().w(TAB_CLOSE_WIDTH)
                    .inert()
                    .transition(rune::Transition::none())
            }
        }))
}

pub(super) fn header(s: &State, layout: &Layout) -> El {
    let mut header = row()
        .key("sidekick-header")
        .w(layout.pane)
        .min_w(layout.pane)
        .frame_motion(sidekick::snap_curve())
        .h_full()
        .center_y()
        .px(8.)
        .gap(5.)
        .fill(paint(g::PANEL))
        .border_sides([0., 0., 0.5, 0.5], paint(g::HAIR))
        .window_drag();
    if layout.expanded {
        if cfg!(target_os = "macos") {
            header = header.pl(86.);
        }
        if s.show_projects {
            if let Some((id, name)) = projects::sidekick_session(s) {
                header = header.child(
                    label(format!("{} · {}", crate::ui::session_host::label(id), g::session_title(name)), 12., 500., g::SECONDARY)
                        .max_w((layout.pane * 0.28).max(64.))
                        .truncate()
                        .shrink(),
                );
            }
        } else if let Some(item) = s.selected_row() {
            header = header.child(
                row()
                    .gap(7.)
                    .center_y()
                    .max_w((layout.pane * 0.28).max(64.))
                    .min_w(0.)
                    .shrink()
                    .child(type_glyph(item, is_waiting(s, item), false))
                    .child(
                        label(queue_preview(field(item, "body")), 12., 500., g::SECONDARY)
                            .truncate(),
                    ),
            );
        }
    }
    let active = sidekick::active(s);
    let browser_active = active == Some(Stop::Browser);
    let temporary_profile = browser_active && browser::temporary_profile(s);
    let mut has_browser_tab = false;
    if active.is_some() {
        let mut tabs = row()
            .key("sidekick-tabs")
            .min_w(0.)
            .shrink()
            .center_y()
            .gap(2.)
            .scroll_x();
        let stops = sidekick::stops(s);
        // The minimum split leaves 108 pt for tabs. Keep Browser, Terminal
        // and Close visible together; moving Close would shift both targets.
        let compact = !layout.expanded
            && layout.pane < 388.
            && stops.len() == 2
            && stops[0].0 == Stop::Browser;
        let mut close = None;
        for (stop, name) in stops {
            let selected = active.as_ref() == Some(&stop);
            let is_browser = stop == Stop::Browser;
            has_browser_tab |= is_browser;
            if compact && selected {
                close = Some(close_action(stop.clone(), &name));
            }
            tabs = tabs.child(tab(
                stop,
                name,
                selected,
                is_browser && temporary_profile,
                compact,
            ));
        }
        header = header.child(tabs).children(close);
        if terminal::selected_session(s).is_some() {
            header = header.child(action(
                "sidekick-add-terminal",
                "New terminal",
                "M8 3.5v9M3.5 8h9",
                true,
                sidekick::add_terminal,
            ));
        }
    }
    header = header.child(
        row()
            .key("sidekick-header-spacer")
            .grow(1.)
            .min_w(0.)
            .h(28.)
            .children(temporary_profile.then(|| {
                row()
                    .pin(Some(0.), Some(0.), Some(0.), Some(0.))
                    .center_y()
                    .justify_end()
                    .child(
                        g::caption("Temporary profile", g::SIGNAL)
                            .key("sidekick-temporary-profile")
                            .help(TEMPORARY_PROFILE)
                            .shrink()
                            .truncate(),
                    )
            })),
    );
    if has_browser_tab {
        let external = if browser_active
            && let Some(target) = sidekick::target(s)
            && browser::can_open_external(s, &target)
        {
            action(
                "sidekick-open-external",
                "Open in default browser",
                EXTERNAL,
                true,
                move |s, tx| browser::external(s, &target, tx),
            )
        } else {
            el().key("sidekick-external-spacer").w(ACTION_WIDTH).inert()
        };
        header = header.child(external);
    }
    let (title, glyph) = if layout.expanded {
        ("Restore split", COLLAPSE)
    } else {
        ("Expand sidekick", EXPAND)
    };
    let can_collapse = layout.pane >= sidekick::min_split_width(s.show_projects);
    if !layout.expanded || can_collapse {
        header = header.child(action(
            "sidekick-expand",
            title,
            glyph,
            true,
            sidekick::expand,
        ));
    }
    if layout.expanded {
        header = header.child(action(
            "sidekick-close",
            "Close sidekick",
            "M4 4l8 8m0-8-8 8",
            true,
            sidekick::close,
        ));
    }
    header
}

pub(super) fn body(s: &State, cx: &mut Cx<State>, layout: &Layout) -> El {
    let height = (cx.window_size().1 - 44. - 32.).max(1.);
    let content = match sidekick::displayed(s) {
        Some(Stop::Browser) => browser::pane(s, cx).key("sidekick-browser-body"),
        Some(Stop::Terminal(_)) => {
            terminal::pane(s, cx, (layout.pane, height)).key("sidekick-terminal-body")
        }
        None => col()
            .key("sidekick-empty")
            .grow(1.)
            .min_w(0.)
            .center()
            .padding(16.)
            .child(
                label(
                    g::system_copy(projects::sidekick_reason(s).unwrap_or(if s.show_projects {
                        "No terminal open"
                    } else {
                        "Nothing open for this session"
                    })),
                    14.,
                    400.,
                    g::META,
                )
                .wrap_anywhere(),
            ),
    };
    col()
        .key(sidekick::FOCUS)
        .role("region")
        .label("Sidekick")
        .focusable(sidekick::active(s).is_some())
        .no_focus_ring()
        .on_key(|_: &mut State, _, tx| tx.focused() == Some(sidekick::FOCUS))
        .frame_motion(sidekick::snap_curve())
        .on_focus_within_change(sidekick::focus_changed)
        .w_full()
        .h_full()
        .grow(1.)
        .min_w(0.)
        .min_h(0.)
        .clip_rounded(0.)
        .fill(paint(g::BASE))
        .border_sides(
            [0., 0., 0., 0.5],
            paint(if s.sidekick.focus { g::ACCENT } else { g::HAIR }),
        )
        .child(content)
}

pub(super) fn divider(layout: &Layout, width: f32, projects: bool) -> El {
    rune_kit::SplitPane::horizontal((width - layout.pane) / width, el(), el())
        .key("sidekick-split")
        .handle_key("sidekick-divider")
        .label("Resize sidekick")
        .min_sizes(
            sidekick::min_split_width(projects) - sidekick::MIN_PANE,
            sidekick::MIN_PANE,
        )
        .divider_width(0.)
        .handle_size(10.)
        .tab_stop(false)
        .on_change_tx(move |s: &mut State, ratio, tx| {
            sidekick::resize(s, width, Some(width * (1. - ratio)), tx)
        })
        .on_double_press_tx(move |s: &mut State, tx| sidekick::resize(s, width, None, tx))
        .build(&rune_kit::Kit::neutral(g::is_dark()))
        .pin(Some(0.), Some(0.), Some(0.), Some(0.))
}
