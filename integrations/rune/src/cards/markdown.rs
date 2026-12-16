use super::{accent, str_at, State};
use crate::graphite as g;
use g::paint;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use rune::{El, TextStyle, Tx};
use rune_kit::markdown::Syntax;
use serde_json::{json, Value};
use std::borrow::Cow;

pub(crate) fn message_target(row: &Value) -> Option<&str> {
    (row["source"] == "message").then(|| str_at(row, "id"))
}

pub(crate) fn markdown(value: &str, message: Option<&str>) -> El {
    markdown_view(value, message, false, None)
}

pub(crate) fn markdown_title(value: &str, message: Option<&str>) -> El {
    markdown_view(value, message, true, None)
}

// Preserve literal option wording and compact typography unless there is link markup.
pub(super) fn decision_text(
    value: &str,
    message: Option<&str>,
    font: TextStyle,
    color: rune::Color,
) -> El {
    if value.contains("://")
        || value.contains("www.")
        || value.contains("mailto:")
        || (value.contains('[')
            && Parser::new(value).any(|event| matches!(event, Event::Start(Tag::Link { .. }))))
    {
        markdown_view(value, message, false, Some((font, color)))
    } else {
        rune::text(value).font(font).color(color).wrap()
    }
}

fn markdown_view(
    value: &str,
    message: Option<&str>,
    title: bool,
    option: Option<(TextStyle, rune::Color)>,
) -> El {
    let kit = rune_kit::Kit::neutral(g::is_dark());
    let body = paint(g::BODY);
    let secondary = paint(g::SECONDARY);
    let panel = paint(g::PANEL);
    let hair = paint(g::HAIR);
    let line = paint(g::LINE);
    let style = rune_kit::MarkdownStyle::from_kit(&kit)
        .text(body)
        .muted(secondary)
        .body_font(TextStyle::new(14., 400.).lh(22.))
        .heading_color(paint(g::TITLE))
        .strong_color(paint(g::TITLE))
        .link(accent())
        .link_underline(accent().alpha(0.65))
        .selection(accent().alpha(0.26))
        .rule(hair)
        .quote(line, 1., 12., secondary)
        .inline_code_bg(paint(g::SEGMENT))
        .inline_code_text(paint(g::TITLE))
        .code_block(panel, hair)
        .code_block_radius(4.)
        .code_block_text(body)
        .syntax(Syntax::Comment, secondary)
        .syntax(Syntax::Keyword, accent())
        .syntax(Syntax::Type, accent())
        .syntax(Syntax::String, paint(g::OK))
        .syntax(Syntax::Number, paint(g::SIGNAL))
        .syntax(Syntax::Function, paint(g::TITLE))
        .syntax(Syntax::Property, paint(g::TITLE))
        .syntax(Syntax::Punctuation, secondary)
        .syntax(Syntax::Inserted, paint(g::OK))
        .syntax(Syntax::Deleted, paint(g::DANGER))
        .syntax(Syntax::Parameter, body)
        .syntax(Syntax::Heading, paint(g::TITLE))
        .syntax(Syntax::Link, accent())
        .syntax(Syntax::Operator, secondary)
        .syntax(Syntax::Regex, paint(g::OK))
        .syntax(Syntax::Attribute, secondary)
        .syntax(Syntax::Variable, body)
        .diff(
            panel.mix(paint(g::OK), 0.08),
            panel.mix(paint(g::DANGER), 0.08),
        )
        .diff_hunk(secondary)
        .table_header_fill(panel)
        .table_header_text(paint(g::TITLE))
        .table_header_rule(hair)
        .table_outline(Some(hair))
        .table_rules(hair)
        .diagram(panel, line, secondary)
        .diagram_surface(panel, hair, paint(g::CARD))
        .diagram_note(paint(g::CARD), hair)
        .diagram_hover(accent(), true);
    let style = if let Some((font, color)) = option {
        style.body_font(font).text(color)
    } else if title {
        let font = TextStyle::new(24., 600.).lh(31.).tracking(-0.3);
        style
            .text(paint(g::TITLE))
            .body_font(font)
            .heading_font(1, font)
            .heading_font(2, font)
            .heading_font(3, font)
    } else {
        style
    };
    let source = if message.is_some() {
        link_document_literals(value)
    } else {
        Cow::Borrowed(value)
    };
    let message = message.map(str::to_owned);
    rune_kit::Markdown::new(source)
        .style(style)
        .selectable(option.is_none())
        .link_menu(false)
        .link_help(|url| Some(url.to_owned()))
        .on_link_tx(move |s, url, tx| open_markdown_link(s, message.as_deref(), url, tx))
        .build(&kit)
        .selection_group(false)
        .w_full()
}

fn scheme(url: &str) -> Option<&str> {
    let (scheme, _) = url.split_once(':')?;
    let mut chars = scheme.bytes();
    (chars.next()?.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.')))
    .then_some(scheme)
}

fn document_name(href: &str) -> Option<&str> {
    if href.starts_with("//") || href.chars().any(char::is_control) {
        return None;
    }
    let path = match scheme(href) {
        Some(scheme) if scheme.eq_ignore_ascii_case("file") => href[scheme.len()..]
            .strip_prefix("://")?
            .split('?')
            .next()?,
        Some(_) => return None,
        None => href,
    };
    let name = path.split('#').next()?.rsplit('/').next()?;
    let (_, extension) = name.rsplit_once('.')?;
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "pdf"
            | "md"
            | "markdown"
            | "txt"
            | "csv"
            | "doc"
            | "docx"
            | "ppt"
            | "pptx"
            | "xls"
            | "xlsx"
            | "odp"
            | "ods"
            | "odt"
            | "key"
            | "numbers"
            | "pages"
            | "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "html"
            | "htm"
    )
    .then_some(name)
}

fn link_document_literals(value: &str) -> Cow<'_, str> {
    if !value.contains('`') {
        return Cow::Borrowed(value);
    }
    let opts = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut result = String::new();
    let mut end = 0;
    let mut nested = 0;
    for (event, range) in Parser::new_ext(value, opts).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. }) => nested += 1,
            Event::End(TagEnd::Link | TagEnd::Image) => nested -= 1,
            Event::Code(ref href)
                if nested == 0
                    && (["/", "~/", "./", "../"]
                        .iter()
                        .any(|prefix| href.starts_with(prefix))
                        || scheme(href).is_some_and(|s| s.eq_ignore_ascii_case("file")))
                    && let Some(name) = document_name(href) =>
            {
                result.push_str(&value[end..range.start]);
                result.push('[');
                escape_link_markup(name, &mut result);
                result.push_str("](<");
                escape_link_markup(href, &mut result);
                result.push_str(">)");
                end = range.end;
            }
            _ => {}
        }
    }
    if end == 0 {
        return Cow::Borrowed(value);
    }
    result.push_str(&value[end..]);
    Cow::Owned(result)
}

fn escape_link_markup(value: &str, result: &mut String) {
    // Entities remain literal after Markdown parsing, including in GFM table cells.
    use std::fmt::Write as _;
    for c in value.chars() {
        if c.is_ascii_punctuation() {
            write!(result, "&#{};", c as u32).unwrap();
        } else {
            result.push(c);
        }
    }
}

pub(super) fn open_markdown_link(s: &mut State, message: Option<&str>, url: &str, tx: &mut Tx) {
    if scheme(url).is_some_and(|s| {
        ["http", "https", "mailto"]
            .iter()
            .any(|v| s.eq_ignore_ascii_case(v))
    }) {
        if s.demo {
            s.notice = format!("Preview link: {url}");
        } else if let Err(error) = tx.open_url_then(url, |s: &mut State, result, _| {
            if let Err(error) = result {
                s.notice = format!("Could not open link: {error}");
            }
        }) {
            s.notice = format!("Could not open link: {error}");
        }
    } else if let Some(message) = message.filter(|id| !id.is_empty())
        && document_name(url).is_some()
    {
        if s.demo {
            s.notice = format!("Preview document: {url}");
        } else {
            s.request("file.open", json!({"messageID": message, "href": url}));
        }
    } else {
        s.notice = format!("Link not opened: {url}.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_literals_keep_the_exact_href_and_ignore_fences_and_existing_links() {
        let value = concat!(
            "`/a/_notes_ [draft] & a|b.pdf#page=2` [original `./b.md`](<./x y.md#intro> \"title\") ",
            "`cat /tmp/x.pdf` `~/script.sh`\n\n```\n`/tmp/ignored.pdf`\n```"
        );
        let source = link_document_literals(value);
        assert!(source.contains(
            "[original `./b.md`](<./x y.md#intro> \"title\") `cat /tmp/x.pdf` `~/script.sh`\n\n```\n`/tmp/ignored.pdf`\n```"
        ));
        let links: Vec<_> = Parser::new(&source)
            .filter_map(|event| match event {
                Event::Start(Tag::Link {
                    dest_url, title, ..
                }) => Some((dest_url.into_string(), title.into_string())),
                _ => None,
            })
            .collect();
        assert_eq!(
            links,
            [
                ("/a/_notes_ [draft] & a|b.pdf#page=2".into(), "".into()),
                ("./x y.md#intro".into(), "title".into()),
            ]
        );
    }
}
