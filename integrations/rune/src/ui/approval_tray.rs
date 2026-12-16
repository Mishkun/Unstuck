use super::*;
use approvals::{Decision, Mode, Receipt};
use rune::text_input;

const CARD_INSET: f32 = 12.;
const CONTROL_HEIGHT: f32 = 28.;

pub(super) fn check_mark() -> El {
    el().size(14., 14.)
        .min_w(14.)
        .shape(Shape::new().stroke_svg(
            "M12.4 7a5.4 5.4 0 1 1-10.8 0 5.4 5.4 0 1 1 10.8 0ZM4.4 7.1l1.8 1.8 3.4-3.6",
            1.25,
            rune::LineCap::Round,
            paint(g::OK),
        ))
}

fn button(
    key: &str,
    title: &str,
    shortcut: &str,
    primary: bool,
    enabled: bool,
    height: f32,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let tone = if !enabled {
        g::OFF
    } else if primary {
        g::ON_PRIMARY
    } else {
        INK
    };
    let mut face = row()
        .gap(8.)
        .center_y()
        .child(label(title, 13., 450., tone));
    if !shortcut.is_empty() {
        face = face.child(
            text(shortcut)
                .font(TextStyle::new(11., 400.).lh(16.25))
                .color(if primary && enabled {
                    paint(tone).alpha(0.90)
                } else {
                    paint(MUTED)
                }),
        );
    }
    let button = control_shape(key, title, false, face)
        .h(height)
        .radius(4.)
        .disabled(!enabled);
    if primary {
        let button = cards::primary_button(button, enabled);
        if enabled {
            button.on_press(action)
        } else {
            button
        }
    } else {
        let button = button.fill(paint(g::PANEL)).border(1., paint(g::LINE));
        if enabled {
            button
                .hover_fill(paint(g::SELECTED))
                .press_fill(paint(g::SEGMENT))
                .on_press(action)
        } else {
            button
        }
    }
}

fn approval_button(
    id: &str,
    decision: Decision,
    title: &str,
    shortcut: &str,
    primary: bool,
    enabled: bool,
) -> El {
    let id = id.to_owned();
    button(
        &format!("approval-{}-{id}", decision.status()),
        title,
        shortcut,
        primary,
        enabled,
        CONTROL_HEIGHT,
        move |s, tx| approvals::activate(s, tx, &id, decision),
    )
}

fn scope(id: &str, rules: &[String], armed: bool, width: f32) -> El {
    let mut scope = row()
        .key(format!("approval-scope-{id}"))
        .max_w(width)
        .min_h(CONTROL_HEIGHT)
        .center_y()
        .gap(6.)
        .flex_wrap()
        .child(g::caption(
            "Always:",
            if armed { g::SIGNAL } else { g::SECONDARY },
        ));
    for rule in rules {
        scope = scope.child(
            mono(rule, 12., INK)
                .wrap_anywhere()
                .max_w(width)
                .min_h(22.)
                .align_y(Align::Center)
                .px(6.)
                .py(2.)
                .radius(4.)
                .fill(paint(g::WELL))
                .border(1., paint(if armed { g::SIGNAL } else { g::LINE })),
        );
    }
    if rules.is_empty() {
        scope = scope.child(label("No rules", 12., 400., MUTED));
    }
    scope
}

fn note(s: &State, enabled: bool) -> El {
    let field = text_input(&s.approvals.note, TextStyle::new(13., 400.).lh(18.))
        .key(approvals::NOTE)
        .label("Rejection note")
        .placeholder("What should it do instead?", paint(MUTED))
        .h(CONTROL_HEIGHT)
        .min_w(0.)
        .grow(1.)
        .single_line()
        .align_y(Align::Center)
        .px(10.)
        .radius(4.)
        .color(paint(INK))
        .caret_color(paint(g::ACCENT))
        .selection_color(paint(g::ACCENT).alpha(0.26))
        .fill(paint(g::WELL))
        .border(1., paint(g::LINE))
        .focus_border(paint(g::ACCENT))
        .focus_ring(g::FOCUS_WIDTH, 1., g::paint(g::FOCUS))
        .read_only(!enabled)
        .on_focus_change(|s: &mut State, focused, _| s.editing = focused)
        .on_edit(|s: &mut State| &mut s.approvals.note);
    if s.demo {
        field.on_mount(|_: &mut State, tx| tx.focus_when_shown(approvals::NOTE, true))
    } else {
        field
    }
}

fn rule_count(r: &Value) -> String {
    let count = approvals::resources(r, "save").count();
    format!("{count} {}", if count == 1 { "rule" } else { "rules" })
}

fn receipt_view(r: &Value, receipt: &Receipt, name: &str) -> El {
    let status = match receipt.decision {
        Decision::Once => "Allowed once.".into(),
        Decision::Always => format!("Saved {} and allowed.", rule_count(r)),
        Decision::Reject => "Rejected.".into(),
    };
    let delivery = format!("Delivered to {name} · {}", receipt.time.format("%H:%M"));
    row()
        .key(format!("approval-receipt-{}", field(r, "id")))
        .role("status")
        .min_h(CONTROL_HEIGHT)
        .gap(6.)
        .center_y()
        .child(check_mark())
        .child(label(status, 12.5, 550., INK))
        .child(
            mono(&delivery, 11., MUTED)
                .min_w(0.)
                .truncate()
                .help(delivery),
        )
}

fn answers(s: &State, r: &Value, focused: bool, width: f32) -> El {
    let id = field(r, "id");
    let enabled = approvals::answerable(s, id);
    let mode = if focused {
        s.approvals.mode(id)
    } else {
        Mode::Rest
    };
    let shortcut = |value| if focused { value } else { "" };
    let cancel = || {
        button(
            &format!("approval-cancel-{id}"),
            "Cancel",
            "esc",
            false,
            true,
            CONTROL_HEIGHT,
            approvals::cancel,
        )
    };
    let mut buttons = row().gap(6.).center_y();
    buttons = match mode {
        Mode::Rest => buttons
            .child(approval_button(
                id,
                Decision::Reject,
                "Reject",
                shortcut("n"),
                false,
                enabled,
            ))
            .child(approval_button(
                id,
                Decision::Always,
                "Always allow",
                shortcut("a"),
                false,
                enabled,
            ))
            .child(approval_button(
                id,
                Decision::Once,
                "Allow once",
                shortcut("y"),
                focused,
                enabled,
            )),
        Mode::Always => buttons.child(cancel()).child(approval_button(
            id,
            Decision::Always,
            &format!("Save {} and allow", rule_count(r)),
            "↩",
            true,
            enabled,
        )),
        Mode::Reject => {
            let id = id.to_owned();
            buttons.child(cancel()).child(button(
                &format!("approval-rejected-{id}"),
                "Reject",
                "↩",
                true,
                enabled,
                CONTROL_HEIGHT,
                move |s, _| approvals::answer(s, &id, Decision::Reject),
            ))
        }
    };
    let mut bar = row()
        .key(format!("approval-actions-{id}"))
        .w_full()
        .gap(6.)
        .min_h(CONTROL_HEIGHT)
        .center_y();
    if mode == Mode::Reject {
        return bar.child(note(s, enabled)).child(buttons);
    }
    if focused {
        // Keep the rules readable at narrow widths, even for an unbroken pattern.
        // The entire scope moves above the right-aligned buttons when it needs room.
        let shell = matches!(field(&r["permission"], "action"), "shell" | "bash");
        let verb = approvals::verb(r);
        let rules: Vec<_> = approvals::resources(r, "save")
            .map(|pattern| {
                if shell {
                    pattern.to_owned()
                } else {
                    format!("{verb} {pattern}")
                }
            })
            .collect();
        let control_width = 306.;
        let scope_width = 50.
            + rules
                .iter()
                .map(|rule| 18. + 7.4 * rule.chars().count() as f32)
                .sum::<f32>();
        if scope_width + control_width > width {
            return col()
                .w_full()
                .gap(6.)
                .child(scope(id, &rules, mode == Mode::Always, width))
                .child(bar.child(el().grow(1.)).child(buttons));
        }
        bar = bar.child(scope(
            id,
            &rules,
            mode == Mode::Always,
            width - control_width,
        ));
    }
    bar.child(el().grow(1.)).child(buttons)
}

fn card(s: &State, r: &Value, width: f32) -> El {
    let id = field(r, "id");
    let identity = Identity::from_row(r);
    let permission = &r["permission"];
    let directory = permission["directory"]
        .as_str()
        .unwrap_or_else(|| field(r, "directory"));
    let project = project(r);
    let receipt = s.approvals.receipt(id);
    let focused = receipt.is_none() && s.selected.as_deref() == Some(id);
    // Let the name take its natural width. Metadata only takes the space left
    // over, and the directory only takes what the project and source leave.
    let mut context = row()
        .grow(1.)
        .min_w(0.)
        .h(18.)
        .gap(6.)
        .center_y()
        .clip_rounded(0.);
    if !project.is_empty() {
        context = context.child(
            label(format!("· {project}"), 12.5, 400., g::SECONDARY)
                .max_w(width * 0.20)
                .min_w(0.)
                .truncate()
                .help(project),
        );
    }
    context = context
        .child(source_icon(&identity))
        .child(
            mono(&identity.host, 11.5, MUTED)
                .max_w(width * 0.16)
                .min_w(0.)
                .truncate()
                .help(identity.host_description()),
        )
        .child(
            mono(directory, 11.5, MUTED)
                .grow(1.)
                .min_w(0.)
                .truncate()
                .help(directory),
        );
    let mut who = row()
        .w_full()
        .min_w(0.)
        .h(18.)
        .gap(6.)
        .center_y()
        .child(session_icon(&identity, false))
        .child(
            label(&identity.name, 13., 600., INK)
                .truncate()
                .help(identity.session_description()),
        )
        .child(context);
    if receipt.is_none() {
        who = who.child(mono(
            age(r["createdAt"].as_i64(), s.now().timestamp_millis()),
            11.,
            g::SIGNAL,
        ));
    }

    let verb = approvals::verb(r);
    let mut requests = col()
        .key(format!("approval-request-{id}"))
        .w_full()
        .min_w(0.);
    for (index, resource) in approvals::resources(r, "resources").enumerate() {
        requests = requests.child(
            row()
                .w_full()
                .min_w(0.)
                .gap(8.)
                .child(
                    mono(verb, 14., MUTED)
                        .font(TextStyle::new(14., 400.).mono().lh(20.))
                        .max_w(width * 0.35)
                        .truncate()
                        .help(verb),
                )
                .child(
                    mono(resource, 14., INK)
                        .font(TextStyle::new(14., 550.).mono().lh(20.))
                        .key(format!("approval-resource-{id}-{index}"))
                        .grow(1.)
                        .min_w(0.)
                        .wrap_anywhere(),
                ),
        );
    }
    if approvals::resources(r, "resources").next().is_none() {
        requests = requests.child(
            mono(verb, 14., INK)
                .font(TextStyle::new(14., 550.).mono().lh(20.))
                .wrap_anywhere(),
        );
    }
    if let Some(message) = permission["message"]
        .as_str()
        .filter(|message| !message.is_empty())
    {
        requests = requests.child(label(message, 13., 400., g::SECONDARY).wrap_anywhere());
    }
    let controls = if let Some(receipt) = receipt {
        receipt_view(r, receipt, &identity.name)
    } else {
        answers(s, r, focused, width)
    };
    col()
        .key(format!("approval-card-{id}"))
        .w_full()
        .min_w(0.)
        .padding(CARD_INSET)
        .gap(8.)
        .radius(4.)
        .fill(paint(if focused { g::PANEL } else { g::BASE }))
        .border(1., paint(if focused { g::ACCENT } else { g::HAIR }))
        .frame_motion(rune::Anim::INSTANT)
        .on_focus_within_change({
            let id = id.to_owned();
            move |s: &mut State, within, _| {
                if within {
                    approvals::focus_card(s, &id);
                }
            }
        })
        .child(who)
        .child(requests)
        .child(
            col()
                .pt(2.)
                .border_sides([1., 0., 0., 0.], paint(g::HAIR))
                .child(controls),
        )
}

pub(super) fn content(s: &State, selected: &Value, body: El, width: f32) -> El {
    let count = approvals::waiting_rows(s).count();
    let title = match count {
        0 => "No approvals waiting".into(),
        1 => "1 approval waiting".into(),
        _ => format!("{count} approvals waiting"),
    };
    let mut body = body.child(
        g::caption(title, if count == 0 { g::META } else { g::SIGNAL })
            .h(31.)
            .align_y(Align::Center)
            .key("approval-tray-title")
            .role("heading"),
    );
    if s.hidden {
        body = body.child(card(s, selected, width - 2. * CARD_INSET));
    } else {
        for r in s
            .queue()
            .into_iter()
            .filter(|row| approvals::is_approval(row))
        {
            body = body.child(card(s, r, width - 2. * CARD_INSET));
        }
    }
    body
}

pub(super) fn footer(s: &State, width: f32) -> El {
    let count = approvals::waiting_rows(s).count();
    if count < 2 || s.hidden {
        return el();
    }
    let enabled = approvals::waiting_rows(s).all(|row| approvals::answerable(s, field(row, "id")));
    let action = button(
        "approval-allow-all",
        &format!("Allow all {count} once"),
        "⇧⌘↩",
        false,
        enabled,
        32.,
        |s, _| approvals::allow_all(s),
    );
    let hint = label(
        "Each session gets its own answer. Rules are never saved in bulk.",
        12.5,
        400.,
        MUTED,
    )
    .wrap();
    let contents = if width >= 600. {
        row().gap(12.).center_y().child(action).child(hint)
    } else {
        col().gap(5.).child(row().child(action)).child(hint)
    };
    col()
        .key("approval-footer")
        .w_full()
        .px(g::READER_INSET)
        .child(
            el().key("approval-footer-rule")
                .w_full()
                .h(1.)
                .fill(paint(RULE)),
        )
        .child(contents.py(8.))
}
