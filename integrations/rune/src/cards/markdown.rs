use super::{blue, ink, str_at, State};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use rune::{El, TextStyle, Tx};
use serde_json::{json, Value};
use std::borrow::Cow;

pub(crate) fn message_target(row: &Value) -> Option<&str> {
    (row["source"] == "message").then(|| str_at(row, "id"))
}

pub(crate) fn markdown(value: &str, message: Option<&str>) -> El {
    markdown_with_font(value, message, TextStyle::new(14.0, 400.0).lh(22.0))
}

pub(crate) fn markdown_title(value: &str, message: Option<&str>) -> El {
    markdown_with_font(value, message, TextStyle::new(24.0, 600.0).lh(31.0))
}

fn markdown_with_font(value: &str, message: Option<&str>, font: TextStyle) -> El {
    let kit = rune_kit::Kit::neutral(crate::graphite::is_dark());
    let style = rune_kit::MarkdownStyle::from_kit(&kit)
        .text(ink())
        .body_font(font)
        .link(blue())
        .link_underline(blue());
    let source = if message.is_some() {
        link_document_literals(value)
    } else {
        Cow::Borrowed(value)
    };
    let message = message.map(str::to_owned);
    rune_kit::Markdown::new(source)
        .style(style)
        .selectable(true)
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
        } else if let Err(error) = tx.open_url(url) {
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
