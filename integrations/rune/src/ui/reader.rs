use super::*;
use crate::graphite::{self as g, mono, paint};
use pulldown_cmark::{Event, Parser, Tag};
use rune::{col, el, row, text, El, Icon, Link, PillStyle, Shape, TextStyle, Tx};
use unicode_segmentation::UnicodeSegmentation;

/// Never cut a Markdown link, emphasis span or code run between the title
/// and body. Structured blocks (lists, tables, code) keep their own layout.
pub(super) fn split_message(body: &str) -> (&str, &str) {
    let body = body.trim();
    let first_line = body.lines().next().unwrap_or("");
    // References need their definitions; a multi-line link needs both halves.
    if first_line.contains('[') && body.len() > first_line.len() {
        use pulldown_cmark::LinkType;
        for (event, range) in Parser::new(body).into_offset_iter() {
            if range.start >= first_line.len() {
                break;
            }
            if let Event::Start(Tag::Link { link_type, .. }) = event
                && (range.end > first_line.len()
                    || matches!(
                        link_type,
                        LinkType::Reference | LinkType::Collapsed | LinkType::Shortcut
                    ))
            {
                return ("", body);
            }
        }
    }
    if matches!(Parser::new(body).next(), Some(Event::Start(tag)) if !matches!(tag, Tag::Paragraph | Tag::Heading { .. }))
    {
        return ("", body);
    }
    let protected: Vec<_> = Parser::new(first_line)
        .into_offset_iter()
        .filter_map(|(event, range)| {
            matches!(
                event,
                Event::Code(_)
                    | Event::Start(
                        Tag::Emphasis | Tag::Strong | Tag::Link { .. } | Tag::Image { .. }
                    )
            )
            .then_some(range)
        })
        .collect();
    // Unicode sees Markdown closing delimiters as punctuation rather than
    // syntax; also consider the boundary just after a completed styled span.
    let mut ends: Vec<_> = first_line
        .split_sentence_bound_indices()
        .map(|(offset, sentence)| offset + sentence.trim_end().len())
        .collect();
    ends.extend(protected.iter().filter_map(|r| {
        let next = first_line[r.end..].chars().next()?;
        (next.is_whitespace()
            && plain_markdown(&first_line[r.clone()]).ends_with(['.', '!', '?', '。', '！', '？']))
        .then_some(r.end)
    }));
    ends.sort_unstable();
    for end in ends {
        if end == 0 || protected.iter().any(|r| r.start < end && end < r.end) {
            continue;
        }
        let head = &first_line[..end];
        if end < first_line.len()
            && head
                .split_whitespace()
                .last()
                .is_some_and(|s| matches!(s, "Mr." | "Ms." | "Mrs." | "Dr." | "e.g." | "i.e."))
        {
            continue;
        }
        return (head, body[end..].trim_start());
    }
    (first_line, body[first_line.len()..].trim_start())
}

pub(super) fn plain_markdown(value: &str) -> String {
    let mut plain = String::new();
    for event in Parser::new(value) {
        match event {
            Event::Text(s) | Event::Code(s) => plain.push_str(&s),
            Event::SoftBreak | Event::HardBreak | Event::End(pulldown_cmark::TagEnd::Paragraph) => {
                plain.push(' ')
            }
            _ => {}
        }
    }
    plain.trim().into()
}

#[derive(Default)]
pub(super) struct Timeline {
    thread: String,
    show_older: bool,
    expanded: HashSet<String>,
}

const RECENT: usize = 4;
const OLDER: &str = "history-older";

fn events<'a>(s: &'a State, current: &Value) -> Vec<&'a Value> {
    s.history
        .iter()
        .rev()
        .filter(|entry| entry["activity"].is_object() || entry["messageID"] != current["messageID"])
        .collect()
}

pub(super) fn event_key(entry: &Value) -> String {
    let activity = &entry["activity"];
    if activity["type"] == "reply" {
        return format!("history-reply-{}", field(&activity["reply"], "id"));
    }
    if activity["type"] == "checklist_steps_updated" {
        return format!(
            "history-checklist-steps-{}-{}",
            field(entry, "messageID"),
            activity["revision"]
        );
    }
    format!(
        "history-{}-{}",
        if activity["type"] == "receipt" {
            "receipt"
        } else {
            "post"
        },
        field(entry, "messageID")
    )
}

pub(super) fn toggle(s: &mut State, target: &str) {
    let Some(thread) = s.selected_row().map(|r| field(r, "threadID").to_string()) else {
        return;
    };
    if s.timeline.thread != thread {
        s.timeline = Timeline {
            thread,
            ..Default::default()
        };
    }
    if target == OLDER {
        s.timeline.show_older = !s.timeline.show_older;
    } else if !s.timeline.expanded.remove(target) {
        s.timeline.expanded.insert(target.to_owned());
    }
}

fn show_all(s: &State, current: &Value) -> bool {
    s.timeline.thread == field(current, "threadID") && s.timeline.show_older
}

pub(super) fn has_history(s: &State) -> bool {
    s.selected_row().is_some_and(|current| {
        s.history.iter().any(|entry| {
            entry["activity"].is_object() || entry["messageID"] != current["messageID"]
        })
    })
}

pub(super) fn history_key(s: &mut State, key: &str, tx: &mut Tx) -> bool {
    let focused = tx.focused().unwrap_or("");
    if key == "x" && !s.hidden && focused.starts_with("history-") {
        // History-only posts may precede the queue snapshot. Only archive
        // when we can match the focused post to its current message revision.
        if let Some(id) = focused.strip_prefix("history-post-")
            && let Some(post) = s
                .history
                .iter()
                .find(|entry| !entry["activity"].is_object() && field(entry, "messageID") == id)
            && let Some(item) = s
                .history_row(post)
                .filter(|row| s.hidden_state(row).is_none())
                .map(read_item)
        {
            s.archive_item(item);
        }
        return true;
    }
    if key != "T" && !(focused.starts_with("history-") && matches!(key, "j" | "k" | "g" | "G")) {
        return false;
    }
    let Some(current) = s.selected_row() else {
        return false;
    };
    let entries = events(s, current);
    if entries.is_empty() {
        return false;
    }
    let limit = if show_all(s, current) {
        entries.len()
    } else {
        RECENT
    };
    let mut targets: Vec<_> = entries.iter().take(limit).map(|e| event_key(e)).collect();
    if entries.len() > RECENT {
        targets.push(OLDER.to_owned());
    }
    let last = targets.len() - 1;
    let index = targets.iter().position(|k| k == focused).unwrap_or(last);
    let index = match key {
        "k" => index.saturating_sub(1),
        "j" => (index + 1).min(last),
        "T" | "g" => 0,
        _ => last,
    };
    tx.focus(targets[index].clone(), true);
    tx.scroll_into_view(targets[index].clone());
    true
}

const HISTORY_IMAGE: Icon = Icon {
    name: "history-image",
    view: 16.,
    body: r#"<path d="M2 3h12v10H2zM2 11l4-4 3 3 2-2 3 3M10 6h.2" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

fn display_token_name(name: &str) -> String {
    let segments: Vec<_> = name.graphemes(true).collect();
    if segments.len() <= 27 {
        return name.to_owned();
    }
    format!(
        "{}…{}",
        segments[..18].concat(),
        segments[segments.len() - 8..].concat()
    )
}

fn anchored_reply(s: &State, reply: &Value, images: &[Value], folded: bool) -> El {
    let request_id = field(reply, "requestID");
    let mut visible = String::new();
    let mut ranges = Vec::new();
    for (index, piece) in field(reply, "text").split('\u{fffc}').enumerate() {
        if index > 0 {
            let start = visible.len();
            if let Some(image) = images
                .get(index - 1)
                .filter(|image| image["id"].is_string())
            {
                visible.push_str(&display_token_name(field(image, "name")));
                ranges.push((start..visible.len(), image));
            } else {
                visible.push('\u{fffd}');
            }
        }
        if folded {
            visible.push_str(&piece.replace(['\r', '\n'], " "));
        } else {
            visible.push_str(piece);
        }
    }
    let style = PillStyle::new()
        .icon(&HISTORY_IMAGE)
        .bg(paint(g::PANEL))
        .fg(paint(g::TITLE))
        .ring(paint(g::LINE), 1.)
        .radius(4.)
        .pad_x(6.)
        .margin_x(2.);
    let mut view = text(visible)
        .font(TextStyle::new(14., 400.).lh(22.))
        .color(paint(g::BODY))
        .selectable(true)
        .selection_color(paint(g::ACCENT).alpha(0.26))
        .wrap();
    let mut unavailable = Vec::new();
    let mut previewable = false;
    for (range, image) in ranges {
        let id = field(image, "id");
        let name = field(image, "name");
        if let Some(pixels) = cards::history_thumbnail(&s.cards, request_id, id) {
            previewable = true;
            view = view
                .pill_with_image(range.clone(), style.clone(), pixels)
                .link(
                    Link::new(range, id)
                        .role("button")
                        .label(format!("Preview {name}"))
                        .help(name),
                );
        } else {
            unavailable.push(name);
            view = view.pill(range, style.clone());
        }
    }
    if previewable {
        let request_id = request_id.to_owned();
        view = view.on_link(move |s, id, _| cards::history_preview(s, &request_id, id));
    }
    if !unavailable.is_empty() {
        view = view.help(format!(
            "{}\nPreview is not kept on this Mac.",
            unavailable.join("\n")
        ));
    }
    if folded {
        view = view.truncate().pb(4.);
    }
    view
}

fn step_change_line(change: &Value) -> Option<String> {
    let index = change["index"].as_u64()?;
    let label = || field(change, "label");
    match field(change, "kind") {
        "renamed" => Some(format!(
            "Renamed step {index}: \"{}\" → \"{}\"",
            field(change, "from"),
            field(change, "to")
        )),
        "added" => Some(format!("Added step {index}: \"{}\"", label())),
        "removed" => Some(format!("Removed step {index}: \"{}\"", label())),
        _ => None,
    }
}

fn event_view(s: &State, current: &Value, entry: &Value, session_mark: &impl Fn() -> El) -> El {
    let activity = &entry["activity"];
    let reply = &activity["reply"];
    let receipt = activity["type"] == "receipt";
    let own = activity["type"] == "reply";
    let step_edit = activity["type"] == "checklist_steps_updated";
    let step_changes: Vec<_> = activity["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(step_change_line)
        .collect();
    let step_heading = step_edit.then(|| match step_changes.as_slice() {
        [] => "Session changed the steps".to_owned(),
        [line] => format!("Session {}{}", line[..1].to_ascii_lowercase(), &line[1..]),
        changes => format!("Session changed {} steps", changes.len()),
    });
    let message = (!activity.is_object()).then(|| field(entry, "messageID"));
    let key = event_key(entry);
    let open =
        s.timeline.thread == field(current, "threadID") && s.timeline.expanded.contains(&key);
    let state = s.history_state(entry);
    let checklist_intent = (own
        && (entry["card"]["kind"] == "checklist"
            || s.rows.iter().any(|row| {
                row["messageID"] == entry["messageID"] && row["card"]["kind"] == "checklist"
            })))
    .then(|| cards::checklist_reply_intent(reply))
    .flatten();
    let (author, tone) = if receipt {
        ("Acknowledged", g::META)
    } else if let Some(heading) = step_heading.as_deref() {
        (heading, g::BODY)
    } else if own {
        (
            match checklist_intent {
                Some("progress") => "YOU SENT PROGRESS",
                Some("final") => "YOU SENT THE RESULT",
                _ if reply["questionBundle"] == true => "Your answer",
                _ if reply["kind"] == "followup" => "Your follow-up",
                _ => "Your answer",
            },
            g::ACCENT,
        )
    } else {
        match state {
            Some(HistoryState::Archived) => ("Session update", g::META),
            _ => ("Session update", g::BODY),
        }
    };
    let archive_help = s.history_archive_help(entry);
    let ax_label = match state {
        Some(HistoryState::Archived) => format!("{author} · Archived"),
        Some(HistoryState::Snoozed) => format!("{author} · Snoozed"),
        Some(HistoryState::Inbox) => format!("{author} · In inbox"),
        None => author.to_owned(),
    };
    // Screen readers hear the archive scope; the visual label stays compact.
    let ax_label = archive_help.map_or(ax_label.clone(), |help| format!("{ax_label} · {help}"));
    let body = if own {
        field(reply, "text")
    } else if receipt || step_edit {
        ""
    } else {
        field(entry, "body")
    };
    let brief = entry["brief"]
        .as_str()
        .unwrap_or_else(|| field(&entry["card"], "brief"));
    let detail = message.is_some() && !brief.is_empty() && brief != body;
    let summary;
    let body = if let Some(intent) = checklist_intent {
        let (_, steps_and_message) = body.split_once('\n').unwrap_or(("", body));
        if open {
            steps_and_message
        } else {
            let (steps, message) = steps_and_message
                .split_once("\n\n")
                .unwrap_or((steps_and_message, ""));
            let done = steps
                .lines()
                .filter(|line| line.starts_with("- Done:"))
                .count();
            let unable = steps
                .lines()
                .filter(|line| line.starts_with("- Unable:"))
                .count();
            let open = steps
                .lines()
                .filter(|line| line.starts_with("- Open:"))
                .count();
            summary = if intent == "final" && unable > 0 {
                format!("{done} done, {unable} unable")
            } else if intent == "final" {
                format!("{done} done")
            } else {
                format!("{} of {} resolved", done + unable, done + unable + open)
            } + if message.is_empty() { "" } else { " · " }
                + message;
            &summary
        }
    } else {
        body
    };
    let foldable = step_changes.len() > 1
        || checklist_intent.is_some()
        || body.chars().take(185).count() >= 185
        || body.contains('\n')
        || detail;
    const HEADING_HEIGHT: f32 = 23.;
    const MARK_SIZE: f32 = 14.;
    const TITLE_STYLE: TextStyle = TextStyle::new(13., 600.);
    const META_STYLE: TextStyle = TextStyle::new(11., 500.).mono().lh(14.);
    // Keep the first line and its neighbors centered in the original single-line slot.
    let first_line_offset = |height| (HEADING_HEIGHT - height) / 2.;
    let meta = |label: &str, tone| {
        text(label)
            .font(META_STYLE)
            .color(paint(tone))
            .mt(first_line_offset(META_STYLE.line_px()))
    };
    let action_key = key.clone();
    let mark = if own || receipt {
        el().size(MARK_SIZE, MARK_SIZE)
            .shape(Shape::new().stroke_svg(
                if own {
                    "M5.5 3 2 6.5 5.5 10M2 6.5h7c1.7 0 2.5 1.2 2.5 3v1.5"
                } else {
                    "M2.5 7.5 5.5 10.5 11.5 4.5"
                },
                1.25,
                rune::LineCap::Round,
                paint(tone),
            ))
    } else {
        session_mark()
    };
    let mut title = text(author)
        .font(TITLE_STYLE)
        .color(paint(if own { g::TITLE } else { tone }))
        .mt(first_line_offset(TITLE_STYLE.line_px()));
    if step_changes.len() == 1 {
        title = title.shrink().min_w(0.).wrap();
    }
    let mut heading = row()
        .key(&key)
        .w_full()
        .min_h(HEADING_HEIGHT)
        .gap(8.)
        .items_start()
        .focusable(true)
        .radius(4.)
        .label(ax_label)
        .focus_ring(g::FOCUS_WIDTH, 2., g::paint(g::FOCUS))
        .child(mark.mt(first_line_offset(MARK_SIZE)))
        .child(title);
    if let Some(state) = state {
        let (badge, badge_tone) = match state {
            HistoryState::Archived => ("Archived", g::META),
            HistoryState::Snoozed => ("Snoozed", g::SIGNAL),
            HistoryState::Inbox => ("In inbox", g::ACCENT),
        };
        heading = heading.child(meta(badge, badge_tone));
    }
    if step_changes.len() == 1 {
        heading = heading.help(author);
    } else if let Some(help) = archive_help {
        heading = heading.help(help);
    } else if state == Some(HistoryState::Archived) {
        heading = heading.help("Archived. Restore it from Archived & snoozed.");
    }
    if foldable {
        heading = heading
            .role("button")
            .press_on_return()
            .hover_fill(paint(g::PANEL))
            .on_press(move |s: &mut State| toggle(s, &action_key))
            .child(meta(if open { "▾ Less" } else { "▸ More" }, g::META));
    }
    let delivered = own && reply["status"] == "admitted";
    let stamp = if receipt {
        activity["receipt"]["at"]
            .as_i64()
            .or(entry["createdAt"].as_i64())
    } else if own {
        reply["at"].as_i64()
    } else {
        entry["createdAt"].as_i64()
    };
    let when = stamp.and_then(DateTime::from_timestamp_millis).map(|at| {
        let local = at.with_timezone(&Local);
        let short = if local.date_naive() == s.now().date_naive() {
            local.format("%H:%M").to_string()
        } else {
            local.format("%b %d · %H:%M").to_string()
        };
        (short, local.format("%F %T").to_string())
    });
    if let Some((short, full)) = &when {
        heading = heading
            .child(el().grow(1.).self_center())
            .child(meta(short, g::META).help(full));
    }
    if receipt || (step_edit && !foldable) {
        return heading;
    }
    let mut content = col().w_full().gap(4.).pl(22.);
    if step_edit {
        let entry = col().w_full().gap(3.).child(heading);
        if !open {
            return entry;
        }
        for line in step_changes {
            content = content.child(
                text(&line)
                    .font(TextStyle::new(14., 400.).lh(22.))
                    .color(paint(g::BODY))
                    .help(&line)
                    .selectable(true)
                    .wrap(),
            );
        }
        return entry.child(content);
    }
    if own && let Some(choice) = reply["choice"].as_str() {
        content = content.child(
            text(format!("Choice: {choice}"))
                .font(TextStyle::new(13., 550.))
                .color(paint(g::BODY))
                .selectable(true)
                .wrap(),
        );
    }
    let images = reply["images"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if own {
        for image in images.iter().filter(|image| image["id"].is_null()) {
            content = content.child(
                text(format!("Image: {}", field(image, "name")))
                    .font(TextStyle::new(12., 400.))
                    .color(paint(g::SECONDARY))
                    .wrap(),
            );
        }
    }
    if !body.is_empty() {
        content = if own && body.contains('\u{fffc}') {
            content.child(anchored_reply(s, reply, images, foldable && !open))
        } else if foldable && !open {
            content.child(
                text(plain_markdown(body))
                    .key(format!("{key}-preview"))
                    .font(TextStyle::new(13., 400.).lh(19.))
                    .color(paint(g::SECONDARY))
                    .selectable(true)
                    .pb(4.)
                    .truncate(),
            )
        } else {
            content.child(cards::markdown(body, message))
        };
    }
    if detail && open {
        content = content.child(cards::markdown(brief, message));
    }
    if own {
        let receipt_id = reply["requestID"]
            .as_str()
            .unwrap_or_else(|| field(reply, "id"));
        let mut receipt = row()
            .key(format!(
                "reply-receipt-{}-{receipt_id}",
                field(entry, "messageID")
            ))
            .w_full()
            .h(18.)
            .center_y();
        if delivered {
            let label = g::delivered_receipt(reply["deliveredAt"].as_i64().or(stamp));
            receipt = receipt.child(label.key(format!("reply-delivered-{}", field(reply, "id"))));
        } else if let Some((label, color)) = match field(reply, "status") {
            "unknown" => Some(("Delivery unconfirmed", g::SIGNAL)),
            "pending" => Some(("Queued for delivery", g::SIGNAL)),
            "not_sent" | "undeliverable" => Some(("Reply not delivered", g::DANGER)),
            // The Send button already says Sending…. Keep this row for admission.
            _ => None,
        } {
            receipt = receipt.child(mono(label, 11.5, color));
        }
        content = content.child(receipt);
    }
    if own && reply["truncated"] == true {
        content = content.child(mono(
            "Preview — full answer loads with history",
            10.5,
            g::META,
        ));
    }
    col().w_full().gap(3.).child(heading).child(content)
}

pub(super) fn history(s: &State, current: &Value, session_mark: impl Fn() -> El) -> Option<El> {
    let entries = events(s, current);
    if entries.is_empty() {
        return None;
    }
    let mut thread = col()
        .key("thread-timeline")
        .gap(10.)
        .w_full()
        .pt(12.)
        .border_sides([1., 0., 0., 0.], paint(g::HAIR))
        .child(
            row()
                .pb(5.)
                .gap(8.)
                .center_y()
                .child(g::caption("Thread history", g::SECONDARY).h(18.75))
                .child(g::caption(entries.len().to_string(), g::META)),
        );
    let earlier = entries.len().saturating_sub(RECENT);
    let all = show_all(s, current);
    for (index, entry) in entries
        .iter()
        .take(if all { entries.len() } else { RECENT })
        .enumerate()
    {
        let event = event_view(s, current, entry, &session_mark);
        // The separator is painted inside the row gap so keyboard targets and
        // the thread's scroll extent keep their existing dimensions.
        thread = thread.child(if index == 0 {
            event
        } else {
            event.child(
                el().pin(Some(22.), Some(-5.), Some(0.), None)
                    .h(1.)
                    .fill(paint(g::HAIR)),
            )
        });
    }
    if earlier > 0 {
        let label = if all {
            "Hide earlier activity".to_owned()
        } else {
            format!(
                "Show {earlier} earlier {}",
                if earlier == 1 { "entry" } else { "entries" }
            )
        };
        thread = thread.child(
            row()
                .key(OLDER)
                .role("button")
                .label(&label)
                .focusable(true)
                .press_on_return()
                .focus_ring(g::FOCUS_WIDTH, 2., g::paint(g::FOCUS))
                .py(4.)
                .child(g::caption(label, g::ACCENT))
                .on_press(|s: &mut State| toggle(s, OLDER)),
        );
    }
    Some(thread)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn headline_preserves_markup_and_boundaries() {
        for (src, title, rest) in [
            (
                "Ready. See [the guide](https://example.org/v1.2).",
                "Ready.",
                "See [the guide](https://example.org/v1.2).",
            ),
            (
                "Read [Part 1. Introduction](https://example.org). Then continue.",
                "Read [Part 1. Introduction](https://example.org).",
                "Then continue.",
            ),
            (
                "Build v1.2 is ready! Try it.",
                "Build v1.2 is ready!",
                "Try it.",
            ),
            ("Готово. Проверили сборку.", "Готово.", "Проверили сборку."),
            ("Notes\n\n- A\n- B", "Notes", "- A\n- B"),
            ("- one\n- two", "", "- one\n- two"),
        ] {
            assert_eq!(split_message(src), (title, rest));
        }
    }
}
