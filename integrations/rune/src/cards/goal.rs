use super::*;

fn state(status: &str) -> &str {
    match status {
        "paused" => "Goal paused",
        _ => "Goal complete",
    }
}

fn detail(label: &str, value: &str) -> El {
    col().w_full().gap(4.).child(mono(label, 10.5, META)).child(
        text(value)
            .font(TextStyle::new(12.5, 400.).lh(18.))
            .color(paint(BODY))
            .selectable(true)
            .wrap(),
    )
}

fn facts(body: El, title: &str, values: &Value) -> El {
    let values = values.as_array().into_iter().flatten();
    let mut body = body.child(mono(title, 10.5, META).mt(6.));
    for value in values {
        body = body.child(
            text(format!("• {}", value.as_str().unwrap_or("")))
                .font(TextStyle::new(13.5, 400.).lh(20.))
                .color(paint(BODY))
                .selectable(true)
                .wrap(),
        );
    }
    body
}

/// Outcome first for structured events. Legacy and author-unstructured events
/// show only state + source until the person explicitly discloses raw input.
pub(super) fn view(row_value: &Value, e: &Editor) -> El {
    let card = &row_value["card"];
    let status = str_at(card, "status");
    let outcome = &card["outcome"];
    let headline = outcome["headline"]
        .as_str()
        .unwrap_or_else(|| state(status));
    let mut body = col()
        .w_full()
        .min_w(0.)
        .gap(10.)
        .child(mono(
            format!(
                "NATIVE GOAL  /  {}{}",
                status.to_uppercase(),
                if status == "paused" {
                    "  /  WAITING FOR YOU"
                } else {
                    ""
                }
            ),
            10.5,
            if status == "paused" { ACCENT } else { META },
        ))
        .child(
            text(headline)
                .font(TextStyle::new(24., 650.).lh(30.))
                .color(paint(TITLE))
                .selectable(true)
                .wrap(),
        )
        .child(mono(
            format!("Source · {}", str_at(row_value, "title")),
            11.,
            META,
        ));

    if outcome["blocking"].is_object() {
        body = body
            .child(mono("BLOCKING", 10.5, ACCENT).mt(6.))
            .child(detail(
                "Criterion",
                str_at(&outcome["blocking"], "criterion"),
            ))
            .child(detail("Needed", str_at(&outcome["blocking"], "needed")))
            .child(detail("From", str_at(&outcome["blocking"], "from")));
    }
    if outcome["verified"]
        .as_array()
        .is_some_and(|values| !values.is_empty())
    {
        body = facts(body, "VERIFIED", &outcome["verified"]);
    }
    if outcome["unconfirmed"]
        .as_array()
        .is_some_and(|values| !values.is_empty())
    {
        body = facts(body, "UNCONFIRMED", &outcome["unconfirmed"]);
    }

    let brief = str_at(card, "brief");
    if !brief.is_empty()
        && brief != str_at(card, "objective")
        && brief != str_at(card, "reason")
        && brief != headline
        && brief != str_at(row_value, "body")
    {
        body = body.child(markdown(brief, message_target(row_value)));
    }
    for (i, evidence) in card["evidence"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        body = body.child(
            col()
                .key(format!("evidence-{i}"))
                .w_full()
                .gap(6.)
                .padding(12.)
                .border(1., line())
                .radius(6.)
                .child(heading(str_at(evidence, "caption")))
                .child(prose(&format!("{} · source", str_at(evidence, "kind"))))
                .child(prose(str_at(evidence, "source")))
                .child(open_evidence_button(i, e.busy).key(format!("card-evidence-{i}"))),
        );
    }

    let open = e.goal_details;
    body = body.child(
        row()
            .key("goal-details")
            .role("button")
            .label(if open { "Hide goal details" } else { "Show goal details" })
            .help("Objective, raw reason and native/source IDs. Disclosure does not send or resume anything.")
            .focusable(true)
            .press_on_return()
            .focus_ring(2., 2., blue())
            .gap(8.)
            .mt(6.)
            .child(mono(if open { "▾ Goal details" } else { "▸ Goal details" }, 11., ACCENT))
            .child(mono("objective · raw reason · IDs", 10.5, META))
            .on_press(|s: &mut State| {
                let Some(id) = s.selected.clone() else { return };
                let editor = entry(s, &id);
                editor.goal_details = !editor.goal_details;
            }),
    );
    if open {
        body = body
            .child(detail("Objective · as assigned", str_at(card, "objective")))
            .child(detail(
                "Reason · as written",
                card["reason"]
                    .as_str()
                    .unwrap_or("No reason was supplied by OpenCode."),
            ))
            .child(detail("Native goal ID", str_at(card, "goalID")))
            .child(detail("Source session ID", str_at(row_value, "sessionID")));
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goal_details_start_folded_and_disclose_verbatim_without_backend() {
        let mut s = State::default();
        crate::ui::fixture_goal_legacy(&mut s);
        assert!(s.demo);
        let mut ui = rune::Runtime::new(s, crate::ui::view, (1080., 760.), rune::Env::default());
        ui.frame(0.);
        assert!(ui.find("goal-details").is_some());
        assert!(ui.state.cards.entries["goal-legacy"].text.text.is_empty());
        let tree = serde_json::to_string(&ui.accessibility_json()).unwrap();
        assert!(!tree.contains("LEGACY_RAW_REASON"));
        assert!(!tree.contains("goal-legacy-uuid"));
        let (x, y) = ui.find("goal-details").unwrap();
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(1. / 60.);
        let tree = serde_json::to_string(&ui.accessibility_json()).unwrap();
        assert!(tree.contains("LEGACY_RAW_REASON"));
        assert!(tree.contains("goal-legacy-uuid"));
        assert!(ui.state.cards.entries["goal-legacy"].text.text.is_empty());
    }
}
