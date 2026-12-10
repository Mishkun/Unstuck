use super::*;
use crate::{sidekick_browser as browser, sidekick_terminal as terminal};
use sidekick::{Layout, Stop};

const EXPAND: &str = "M9.5 3H13v3.5M13 3 9.2 6.8M6.5 13H3V9.5M3 13l3.8-3.8";
const COLLAPSE: &str = "M13 6.5H9.5V3M9.5 6.5 13 3M3 9.5h3.5V13M6.5 9.5 3 13";
const EXTERNAL: &str = "M6.5 3.5h-3v9h9v-3M9 3h4v4M13 3 7.5 8.5";
const BROWSER: &str = "M14 8a6 6 0 1 1-12 0 6 6 0 0 1 12 0ZM2 8h12M8 2c-4 3-4 9 0 12 4-3 4-9 0-12Z";
const TERMINAL: &str = "M2 3h12v10H2ZM4.5 6l2 2-2 2M8 10h3";

fn action(
    key: &str,
    name: &str,
    path: &str,
    enabled: bool,
    f: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    icon_control_tx(key, name, path, false, enabled, f)
        .tab_index(-1)
        .preserve_focus_on_press(true)
        .hover_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
        .press_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
}

fn tab(stop: Stop, name: String, selected: bool) -> El {
    let key = stop.key();
    let mark = match stop {
        Stop::Browser => BROWSER,
        Stop::Terminal(_) => TERMINAL,
    };
    let choose = stop.clone();
    let mut tab = row()
        .key(&key)
        .h(34.)
        .min_w(0.)
        .px(5.)
        .center_y()
        .gap(2.)
        .border_sides([0., 0., if selected { 2. } else { 0. }, 0.], paint(BLUE))
        .fill(paint(if selected { g::SEGMENT } else { g::CLEAR }))
        .child(
            row()
                .h(30.)
                .gap(6.)
                .px(4.)
                .center_y()
                .min_w(0.)
                .role("button")
                .label(&name)
                .focusable(true)
                .tab_index(-1)
                .preserve_focus_on_press(true)
                .hover_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
                .hover_fill(paint(g::SELECTED))
                .child(glyph(mark, if selected { BLUE } else { g::SECONDARY }))
                .child(label(&name, 12.5, 550., INK).truncate())
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    sidekick::choose(s, choose.clone(), tx)
                }),
        );
    if selected {
        let title = format!("Close {name}");
        tab = tab.child(
            action(
                &format!("{key}-close"),
                &title,
                "M5 5l6 6m0-6-6 6",
                true,
                move |s, tx| {
                    sidekick::close_tab(s, &stop, tx);
                },
            )
            .w(22.),
        );
    }
    tab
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
        .fill(paint(QUEUE))
        .border_sides([0., 0., 1., 1.], paint(RULE))
        .window_drag();
    if layout.expanded {
        if cfg!(target_os = "macos") {
            header = header.pl(86.);
        }
        if s.show_projects {
            if let Some((_, name)) = projects::sidekick_session(s) {
                header = header.child(
                    label(name, 12., 500., MUTED)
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
                    .child(label(queue_preview(field(item, "body")), 12., 500., MUTED).truncate()),
            );
        }
    }
    let active = sidekick::active(s);
    if active.is_some() {
        let mut tabs = row()
            .key("sidekick-tabs")
            .min_w(0.)
            .shrink()
            .center_y()
            .gap(2.)
            .scroll_x();
        for (stop, name) in sidekick::stops(s) {
            let selected = active.as_ref() == Some(&stop);
            tabs = tabs.child(tab(stop, name, selected));
        }
        header = header.child(tabs);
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
    header = header.child(el().grow(1.));
    if active == Some(Stop::Browser) && browser::temporary_profile(s) {
        header = header.child(
            label(
                "Temporary profile · Site data won’t persist",
                11.,
                500.,
                MUTED,
            )
            .key("sidekick-temporary-profile")
            .min_w(0.)
            .shrink()
            .truncate(),
        );
    }
    if active == Some(Stop::Browser)
        && let Some(target) = sidekick::target(s)
        && browser::can_open_external(s, &target)
    {
        header = header.child(action(
            "sidekick-open-external",
            "Open in default browser",
            EXTERNAL,
            true,
            move |s, tx| browser::external(s, &target, tx),
        ));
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
                    projects::sidekick_reason(s).unwrap_or(if s.show_projects {
                        "No terminal open"
                    } else {
                        "Nothing open for this session"
                    }),
                    14.,
                    400.,
                    MUTED,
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
        .fill(paint(PANEL))
        .border_sides(
            [0., 0., 0., 1.],
            paint(if s.sidekick.focus { BLUE } else { RULE }),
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
