use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rune::{ClipboardContent, DropFeedback, DropInfo, Icon, Key, Link, PillStyle, Tx};
use std::{collections::VecDeque, ops::Range, path::PathBuf, rc::Rc};
use unicode_segmentation::UnicodeSegmentation;

const ANCHOR: char = '\u{fffc}';
pub(crate) const MAX_FILES: usize = 4;
pub(crate) const MAX_BYTES: usize = 2 * 1024 * 1024;
const CHECKLIST_LINE_HEIGHT: f32 = 22.;
const REMOVE_TARGET: f32 = 28.;
pub(crate) const LIMIT: &str = "PNG, JPEG or WebP only · up to 4 images, 2 MiB total";
const COPY_TYPE: &str = "application/x-async-inbox-attachment-selection";
const IMAGE_ICON: Icon = Icon {
    name: "attachment-image",
    view: 16.,
    body: r#"<path d="M2 3h12v10H2zM3 11l3-3 2 2 2-3 3 4" fill="none" stroke="currentColor" stroke-width="1.3"/>"#,
};

#[derive(Default)]
pub(super) struct Composer {
    /// Keep bytes for deleted tokens as long as this editor has undo/redo history.
    assets: HashMap<String, Rc<Asset>>,
    caret_set: bool,
    import_at: Option<(usize, usize, usize)>,
    drag: Option<Drag>,
    hovered_token: Option<TokenHover>,
    pointer: Option<[f32; 2]>,
}

struct TokenHover {
    id: String,
    rect: [f32; 4],
    field: [f32; 4],
    generation: u64,
}

impl Composer {
    fn hovered_at(&self, generation: u64, field: Option<[f32; 4]>) -> Option<(&str, [f32; 4])> {
        let hover = self
            .hovered_token
            .as_ref()
            .filter(|hover| hover.generation == generation)?;
        let field = field?;
        if (hover.field[2] - field[2]).abs() > 0.5 {
            return None;
        }
        let [px, py] = self.pointer?;
        let [x, y, w, h] = hover.rect;
        let x = x + field[0] - hover.field[0];
        let y = y + field[1] - hover.field[1];
        let top = y + (h - REMOVE_TARGET) / 2.;
        (px >= x && px < x + w && py >= top && py < top + REMOVE_TARGET)
            .then_some((&hover.id, [x, y, w, h]))
    }
}

struct Asset {
    image: Value,
    thumbnail: rune::Image,
    bytes: usize,
}

#[derive(Default)]
pub(super) struct SentSnapshots {
    replies: VecDeque<(String, Vec<Rc<Asset>>)>,
}

impl SentSnapshots {
    pub(super) fn remember(&mut self, e: &Editor) {
        let assets: Vec<_> = active(e).map(|(_, _, asset)| Rc::clone(asset)).collect();
        if assets.is_empty() {
            return;
        }
        self.replies.retain(|(request, _)| request != &e.request_id);
        self.replies.push_back((e.request_id.clone(), assets));
        if self.replies.len() > 8 {
            self.replies.pop_front();
        }
    }

    fn for_reply(&self, request_id: &str) -> Option<&[Rc<Asset>]> {
        self.replies
            .iter()
            .find_map(|(id, assets)| (id == request_id).then_some(assets.as_slice()))
    }
}

pub(crate) fn history_thumbnail(
    cards: &Cards,
    request_id: &str,
    attachment_id: &str,
) -> Option<rune::Pixels> {
    cards
        .sent_snapshots
        .for_reply(request_id)?
        .iter()
        .find_map(|asset| {
            (str_at(&asset.image, "id") == attachment_id).then(|| asset.thumbnail.pixels().clone())
        })
}

pub(crate) fn history_preview(s: &mut State, request_id: &str, attachment_id: &str) {
    #[cfg(target_os = "macos")]
    if let Some(assets) = s.cards.sent_snapshots.for_reply(request_id) {
        if let Some(index) = assets
            .iter()
            .position(|asset| str_at(&asset.image, "id") == attachment_id)
        {
            opencode_inbox::attachment_preview::show(
                assets.iter().map(|asset| &asset.image),
                index,
            );
        }
    }
}

enum Drag {
    Reader,
    Field(f32, f32),
    Rejected(String),
}

fn label_for(image: &Value) -> String {
    let name = str_at(image, "name");
    let graphemes: Vec<_> = name.graphemes(true).collect();
    if graphemes.len() <= 24 {
        return name.to_owned();
    }
    format!(
        "{}…{}",
        graphemes[..14].concat(),
        graphemes[graphemes.len() - 9..].concat()
    )
}

/// Keep the pill's UI label separate from the on-wire anchor.
pub(super) fn wire(e: &Editor) -> (String, Vec<Value>) {
    let mut text = String::new();
    let mut images = Vec::new();
    let mut previous = 0;
    for (range, _, asset) in active(e) {
        text.extend(
            e.text.text[previous..range.start]
                .chars()
                .filter(|ch| *ch != ANCHOR),
        );
        text.push(ANCHOR);
        images.push(asset.image.clone());
        previous = range.end;
    }
    text.extend(e.text.text[previous..].chars().filter(|ch| *ch != ANCHOR));
    (text, images)
}

impl Composer {
    fn add(&mut self, id: String, mut image: Value) -> String {
        let label = label_for(&image);
        let bytes = STANDARD.decode(str_at(&image, "data")).unwrap_or_default();
        let size = bytes.len();
        let thumbnail =
            rune::ImageCache::new(std::sync::Arc::new(|| {})).load_scaled(bytes, 15., 2.);
        image["id"] = json!(id);
        self.assets.insert(
            id,
            Rc::new(Asset {
                image,
                thumbnail,
                bytes: size,
            }),
        );
        label
    }
}

pub(super) fn restore(e: &mut Editor, value: &Value) {
    e.composer = Composer::default();
    let text = str_at(value, "text");
    let images = value["images"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let anchored = images.len() == text.matches(ANCHOR).count()
        && images.iter().all(|image| image["id"].is_string());
    e.text = TextEdit::default();
    if anchored {
        let mut pieces = text.split(ANCHOR);
        e.text.insert(pieces.next().unwrap_or_default());
        for (image, piece) in images.iter().zip(pieces) {
            let id = str_at(image, "id").to_owned();
            let label = e.composer.add(id.clone(), image.clone());
            e.text.insert_pill(id, &label);
            e.text.insert(piece);
        }
    } else {
        e.text.insert(text);
        if !images.is_empty() && !text.is_empty() && !text.ends_with(char::is_whitespace) {
            e.text.insert(" ");
        }
        for (index, image) in images.iter().enumerate() {
            if index != 0 {
                e.text.insert(" ");
            }
            let id = request_id();
            let label = e.composer.add(id.clone(), image.clone());
            e.text.insert_pill(id, &label);
        }
    }
    e.text.clear_history();
}

fn active(e: &Editor) -> impl Iterator<Item = (Range<usize>, &str, &Rc<Asset>)> {
    e.text
        .pills()
        .filter_map(|(range, id)| Some((range, id, e.composer.assets.get(id)?)))
}

pub(super) fn count(e: &Editor) -> usize {
    active(e).count()
}

pub(super) fn clear_undo(e: &mut Editor) {
    e.text.clear_history();
    e.composer
        .assets
        .retain(|id, _| e.text.pills().any(|(_, key)| key == id));
    e.composer.drag = None;
    e.composer.hovered_token = None;
    e.composer.pointer = None;
}

fn size(e: &Editor) -> usize {
    active(e).map(|(_, _, asset)| asset.bytes).sum()
}

pub(super) fn available(row: &Value, e: &Editor) -> bool {
    !question_controls(row)
        && !(str_at(row, "priority") == "ack" && str_at(row, "disposition") == "open")
        && !(str_at(&row["card"], "kind") == "checklist" && !e.followup)
        && e.loaded
        && !e.busy
        && !e.settled
        && !e.uncertain
}

fn refusal(s: &State, paths: &[PathBuf]) -> Option<String> {
    let Some((r, e)) = s
        .selected_row()
        .and_then(|r| s.cards.entries.get(str_at(r, "id")).map(|e| (r, e)))
    else {
        return Some("Select a thread to attach files.".into());
    };
    if !available(r, e) {
        return Some("This reply cannot include files right now.".into());
    }
    if count(e) + paths.len() > MAX_FILES {
        return Some("Attach up to 4 images.".into());
    }
    let mut bytes = size(e) as u64;
    for path in paths {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default();
        if !["png", "jpg", "jpeg", "webp"]
            .iter()
            .any(|allowed| extension.eq_ignore_ascii_case(allowed))
        {
            return Some(if extension.eq_ignore_ascii_case("pdf") {
                "PDFs cannot be sent here. Use PNG, JPEG or WebP.".into()
            } else {
                LIMIT.into()
            });
        }
        let Ok(metadata) = path.symlink_metadata() else {
            return Some("Could not read one of these files.".into());
        };
        if !metadata.is_file() {
            return Some("Attach regular image files.".into());
        }
        bytes = bytes.saturating_add(metadata.len());
        if bytes > MAX_BYTES as u64 {
            return Some("Attached images must total at most 2 MiB.".into());
        }
    }
    None
}

pub(super) fn feedback(e: &Editor) -> Option<&str> {
    match &e.composer.drag {
        Some(Drag::Rejected(reason)) => Some(reason),
        Some(_) => Some("Drop to attach at the cursor"),
        None => None,
    }
}

pub(super) fn budget(e: &Editor) -> Option<String> {
    let count = count(e);
    if count == 0 {
        return None;
    }
    let bytes = size(e);
    let noun = if count == 1 { "file" } else { "files" };
    Some(if bytes < 1024 * 1024 {
        format!("{count} {noun} · {} KiB of 2 MiB", bytes.div_ceil(1024))
    } else {
        format!(
            "{count} {noun} · {:.1} of 2 MiB",
            bytes as f32 / (1024. * 1024.)
        )
    })
}

fn report(s: &mut State, message: impl Into<String>) {
    let Some(id) = s.selected.clone() else { return };
    if let Some(e) = s.cards.entries.get_mut(&id) {
        e.status = message.into();
    }
}

pub(super) fn metadata(image: &Value) -> Value {
    let mut result = json!({"name": image["name"], "mime": image["mime"]});
    if let Some(id) = image["id"].as_str() {
        result["id"] = json!(id);
        result["size"] = json!(byte_count(image));
    }
    result
}

fn drag(s: &mut State, paths: &[PathBuf], point: Option<(f32, f32)>) {
    let state = match refusal(s, paths) {
        Some(message) => Drag::Rejected(message),
        None => match point {
            Some((x, y)) => Drag::Field(x, y),
            None => Drag::Reader,
        },
    };
    let Some(id) = s.selected.clone() else { return };
    entry(s, &id).composer.drag = Some(state);
}

fn clear_drag(s: &mut State) {
    if let Some(e) = s
        .selected
        .as_ref()
        .and_then(|id| s.cards.entries.get_mut(id))
    {
        e.composer.drag = None;
    }
}

pub(super) fn drop_zone(el: El, field: bool) -> El {
    el.drop_feedback(|s: &State, info: &DropInfo| {
        if refusal(s, info.paths()).is_none() {
            DropFeedback::copy()
        } else {
            DropFeedback::none()
        }
    })
    .on_drop_hover(|s: &mut State, over, tx| {
        if over {
            drag(s, tx.drag_paths().unwrap_or_default(), None);
        } else {
            clear_drag(s);
        }
    })
    .on_drop_move(move |s: &mut State, p, tx| {
        drag(
            s,
            tx.drag_paths().unwrap_or_default(),
            field.then_some((p.window_x, p.window_y)),
        );
    })
    .on_drop_files(move |s: &mut State, paths, tx| {
        clear_drag(s);
        if let Some(reason) = refusal(s, paths) {
            report(s, reason);
            return;
        }
        let Some(id) = s.selected.clone() else { return };
        let paths = paths.to_vec();
        if let Some(point) = tx.drop_point().filter(|_| field) {
            tx.text_offset_at(
                format!("reply-{id}"),
                point.window_x,
                point.window_y,
                move |s: &mut State, at, tx| {
                    if s.selected.as_deref() == Some(&id) {
                        import(s, &id, paths, at, Some(tx));
                    }
                },
            );
        } else {
            import(s, &id, paths, None, Some(tx));
        }
    })
}

pub(crate) fn reader_zone(s: &State, el: El) -> El {
    let mut el = drop_zone(el, false);
    if s.selected
        .as_ref()
        .and_then(|id| s.cards.entries.get(id))
        .is_some_and(|e| matches!(e.composer.drag, Some(Drag::Reader)))
    {
        el = el.outline(2., -2., accent()).fill(accent().alpha(0.06));
    }
    el
}

pub(crate) fn reader_paste(s: &mut State, content: &ClipboardContent, tx: &mut Tx) {
    if !s.show_projects
        && !tx.text_focused()
        && (tx.focus_within("reader-pane") || tx.focus_within("card-footer"))
    {
        paste(s, content, tx, false);
    }
}

pub(super) fn import(
    s: &mut State,
    id: &str,
    paths: Vec<PathBuf>,
    offset: Option<usize>,
    tx: Option<&mut Tx>,
) {
    if paths.is_empty() {
        return;
    }
    if let Some(reason) = refusal(s, &paths) {
        report(s, reason);
        return;
    }
    let e = entry(s, id);
    let range = insertion(e, offset);
    let (_, images) = wire(e);
    let count = images.len();
    if try_dispatch_to(
        s,
        id,
        "images.import",
        json!({"messageID":id,"paths":paths,"images":images}),
        true,
    ) {
        entry(s, id).composer.import_at = Some((range.0, range.1, count));
        if let Some(tx) = tx {
            tx.focus_when_shown(format!("reply-{id}"), false);
        }
    }
}

fn insertion(e: &Editor, offset: Option<usize>) -> (usize, usize) {
    if let Some(offset) = offset {
        return (offset, offset);
    }
    if e.composer.caret_set {
        return e.text.range();
    }
    (e.text.text.len(), e.text.text.len())
}

pub(super) fn imported(e: &mut Editor, value: &Value) -> bool {
    let Some((start, end, count)) = e.composer.import_at.take() else {
        return false;
    };
    let Some(images) = value["images"]
        .as_array()
        .and_then(|images| images.get(count..))
    else {
        return false;
    };
    if images.is_empty() {
        return false;
    }
    insert(e, (start, end), "", images.iter().cloned());
    true
}

fn insert(
    e: &mut Editor,
    range: (usize, usize),
    anchored: &str,
    images: impl IntoIterator<Item = Value>,
) {
    let tokens: Vec<_> = images
        .into_iter()
        .map(|image| {
            let id = request_id();
            let label = e.composer.add(id.clone(), image);
            (id, label)
        })
        .collect();
    e.text.set_selection(range.0, range.1);
    e.text.undo_group(|edit| {
        if anchored.is_empty() {
            for (index, (id, label)) in tokens.into_iter().enumerate() {
                if index > 0 {
                    edit.insert(" ");
                }
                edit.insert_pill(id, &label);
            }
            if edit.text[edit.focus..]
                .chars()
                .next()
                .is_none_or(|ch| ch.is_alphanumeric())
            {
                edit.insert(" ");
            }
        } else {
            let mut pieces = anchored.split(ANCHOR);
            edit.insert(pieces.next().unwrap_or_default());
            for ((id, label), piece) in tokens.into_iter().zip(pieces) {
                edit.insert_pill(id, &label);
                edit.insert(piece);
            }
        }
    });
    e.composer.caret_set = true;
}

fn paste(s: &mut State, content: &ClipboardContent, tx: &mut Tx, force_image: bool) -> bool {
    let Some(id) = s.selected.clone() else {
        return false;
    };
    let Some(e) = s.cards.entries.get(&id) else {
        return false;
    };
    let valid_target = s.selected_row().is_some_and(|r| available(r, e));
    let copied = (!force_image)
        .then(|| content.custom_type(COPY_TYPE))
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok());
    if let Some(copied) = copied {
        let anchored = str_at(&copied, "text");
        if let Some(images) = copied["images"].as_array().filter(|images| {
            !images.is_empty()
                && anchored.matches(ANCHOR).count() == images.len()
                && images.iter().all(wire_image)
        }) {
            if !valid_target {
                report(s, "This reply cannot include files right now.");
            } else if count(e) + images.len() > MAX_FILES
                || size(e) + images.iter().map(byte_count).sum::<usize>() > MAX_BYTES
            {
                report(s, LIMIT);
            } else {
                let at = insertion(e, None);
                insert(entry(s, &id), at, anchored, images.iter().cloned());
                changed(s, &id);
                tx.focus_when_shown(format!("reply-{id}"), false);
            }
            return true;
        }
    }
    if !content.files().is_empty() {
        import(s, &id, content.files().to_vec(), None, Some(tx));
        return true;
    }
    if let Some(image) = content
        .image()
        .filter(|_| force_image || content.text().is_empty())
    {
        if !valid_target {
            report(s, "This reply cannot include files right now.");
        } else if count(e) == MAX_FILES || size(e) + image.png().len() > MAX_BYTES {
            report(s, LIMIT);
        } else {
            let name = format!("Pasted image {}.png", chrono::Local::now().format("%H.%M"));
            let image = json!({"name":name,"mime":"image/png","data":STANDARD.encode(image.png())});
            let at = insertion(e, None);
            insert(entry(s, &id), at, "", [image]);
            changed(s, &id);
            tx.focus_when_shown(format!("reply-{id}"), false);
        }
        return true;
    }
    if force_image {
        report(s, "The clipboard does not contain an image or file.");
        return true;
    }
    false
}

pub(crate) fn byte_count(image: &Value) -> usize {
    let encoded = str_at(image, "data");
    (encoded.len() / 4 * 3).saturating_sub(encoded.len() - encoded.trim_end_matches('=').len())
}

fn wire_image(image: &Value) -> bool {
    let name = str_at(image, "name");
    if name.is_empty()
        || name.len() > 240
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
    {
        return false;
    }
    if byte_count(image) > MAX_BYTES {
        return false;
    }
    let Ok(bytes) = STANDARD.decode(str_at(image, "data")) else {
        return false;
    };
    match str_at(image, "mime") {
        "image/png" => bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.len() >= 4 && bytes.starts_with(b"\xff\xd8\xff"),
        "image/webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        _ => false,
    }
}

fn copy(e: &Editor) -> Option<ClipboardContent> {
    let (a, b) = e.text.range();
    let mut previous = a;
    let mut text = String::new();
    let mut images = Vec::new();
    for (range, _, asset) in active(e).filter(|(range, _, _)| a <= range.start && range.end <= b) {
        text.push_str(&e.text.text[previous..range.start]);
        text.push(ANCHOR);
        images.push(&asset.image);
        previous = range.end;
    }
    if images.is_empty() {
        return None;
    }
    text.push_str(&e.text.text[previous..b]);
    let plain = e.text.selected_with_pills(|id| {
        e.composer
            .assets
            .get(id)
            .map(|asset| str_at(&asset.image, "name").to_owned())
    });
    Some(
        ClipboardContent::new(plain)
            .with_type(COPY_TYPE, json!({"text":text,"images":images}).to_string()),
    )
}

fn selected(e: &Editor) -> Option<(Range<usize>, &str)> {
    let (a, b) = e.text.range();
    e.text.pills().find(|(r, _)| r.start == a && r.end == b)
}

fn preview(s: &mut State, id: &str, token: &str, source: Option<[f32; 4]>, tx: &mut Tx) {
    let e = entry(s, id);
    let Some((range, _, _)) = active(e).find(|(_, key, _)| *key == token) else {
        return;
    };
    e.text.set_selection(range.start, range.end);
    e.composer.caret_set = true;
    tx.focus_when_shown(format!("reply-{id}"), false);
    #[cfg(target_os = "macos")]
    {
        let tokens: Vec<_> = active(e)
            .map(|(_, key, asset)| (key.to_owned(), &asset.image))
            .collect();
        let index = tokens.iter().position(|(key, _)| key == token).unwrap();
        if opencode_inbox::attachment_preview::show_from(
            tokens.iter().map(|(_, image)| *image),
            index,
            source,
        ) {
            s.cards.preview = Some((
                id.to_owned(),
                tokens.into_iter().map(|(key, _)| key).collect(),
            ));
        }
    }
}

pub(crate) fn preview_focus(s: &mut State, tx: &mut Tx) {
    #[cfg(target_os = "macos")]
    if let Some(index) = opencode_inbox::attachment_preview::closed_index() {
        if let Some((id, tokens)) = s.cards.preview.take() {
            if s.selected.as_deref() == Some(&id) {
                let edit = &mut entry(s, &id).text;
                let range = edit.pills().find_map(|(range, key)| {
                    (tokens.get(index).is_some_and(|id| id == key)).then_some(range)
                });
                if let Some(range) = range {
                    edit.set_selection(range.start, range.end);
                    tx.focus_when_shown(format!("reply-{id}"), false);
                }
            }
        }
    }
}

fn chip_fill(selected: bool, hovered: bool) -> Color {
    if selected {
        paint(SEGMENT)
    } else if hovered {
        paint(SELECTED)
    } else {
        paint(PANEL)
    }
}

pub(super) fn field(e: &Editor, id: &str, placeholder: &str, blocked: bool, cx: &Cx<State>) -> El {
    let key = format!("reply-{id}");
    let target = id.to_owned();
    let edited = target.clone();
    let caret = target.clone();
    let clicked = target.clone();
    let pressed = target.clone();
    let enter = target.clone();
    let copied = target.clone();
    let hover = target.clone();
    let hover_key = key.clone();
    let assets = e.composer.assets.clone();
    let highlighted = selected(e).map(|(_, key)| key.to_owned());
    let hovered = e
        .composer
        .hovered_at(e.generation, cx.layout(&key))
        .map(|(id, _)| id.to_owned());
    let source = highlighted
        .as_ref()
        .and_then(|_| cx.field_selection_rects(&key).into_iter().next());
    let focus_color = accent();
    let chip = chip_fill(false, false);
    let hover_chip = chip_fill(false, true);
    let selected_chip = chip_fill(true, false);
    let title = paint(TITLE);
    let frame = line();
    // Reserve room for the hit area in the line itself. The control is an
    // overlay and never adds space when the pointer or selection moves.
    let line_height = if e.checklist {
        CHECKLIST_LINE_HEIGHT
    } else {
        REMOVE_TARGET
    };
    let field = text_input(&e.text, TextStyle::new(14., 400.).lh(line_height))
        .key(key)
        .no_focus_ring()
        .on_key_preview(keyboard::field_key)
        .on_focus_change(|s: &mut State, focused, _| s.editing = focused)
        .label("Private reply draft")
        .help(if e.checklist { "" } else { LIMIT })
        .placeholder(placeholder, paint(META))
        .w_full()
        .min_w(0.)
        .wrap()
        .color(ink())
        .caret_color(focus_color)
        .selection_color(focus_color.alpha(0.26))
        .read_only(blocked)
        .on_edit(move |s: &mut State| &mut entry(s, &target).text)
        .on_input_selection(move |s: &mut State, _| entry(s, &caret).composer.caret_set = true)
        .on_input_change(move |s: &mut State, _| {
            entry(s, &edited).composer.caret_set = true;
            changed(s, &edited);
        })
        .on_submit(move |s: &mut State, _| {
            entry(s, &enter).text.insert("\n");
            changed(s, &enter);
        })
        .pill_style(move |key| {
            let selected = highlighted.as_deref() == Some(key);
            PillStyle::new()
                .bg(if selected {
                    selected_chip
                } else if hovered.as_deref() == Some(key) {
                    hover_chip
                } else {
                    chip
                })
                .fg(title)
                .ring(if selected { focus_color } else { frame }, 1.)
                .radius(4.)
                .pad_x(5.)
                .margin_x(1.)
                .icon(&IMAGE_ICON)
        })
        .pill_image(move |key| {
            assets
                .get(key)
                .map(|asset| asset.thumbnail.pixels().clone())
        })
        .on_input_copy(move |s: &mut State, _, _| copy(entry(s, &copied)))
        .on_input_paste(|s, content, tx| paste(s, content, tx, false))
        .on_input_key(move |s: &mut State, event, tx| {
            if event.mods.logo
                && event.mods.alt
                && !event.mods.shift
                && !event.mods.ctrl
                && event.is_command('v')
            {
                tx.read_clipboard(|s: &mut State, content, tx| {
                    paste(s, content, tx, true);
                });
                return true;
            }
            if matches!(&event.key, Key::Text(t) if t == " ") && event.mods == rune::Mods::default()
            {
                let token = selected(entry(s, &pressed)).map(|(_, key)| key.to_owned());
                if let Some(token) = token {
                    preview(s, &pressed, &token, source, tx);
                    return true;
                }
            }
            false
        })
        .on_pill_press(move |s: &mut State, key, point, tx| {
            preview(
                s,
                &clicked,
                key,
                Some([point.x - 12., point.y - 10., 24., 20.]),
                tx,
            );
            true
        })
        .on_link_hover(move |s: &mut State, key, rect, tx| {
            if tx.pressing() || s.selected.as_deref() != Some(&hover) {
                return;
            }
            if let Some((id, rect)) = key.zip(rect) {
                let id = id.to_owned();
                let owner = hover.clone();
                let generation = entry(s, &hover).generation;
                tx.read_layout(hover_key.clone(), move |s: &mut State, layout, _| {
                    if let Some(field) = layout {
                        if let Some(e) = s
                            .cards
                            .entries
                            .get_mut(&owner)
                            .filter(|e| e.generation == generation)
                        {
                            e.composer.hovered_token = Some(TokenHover {
                                id,
                                rect,
                                field,
                                generation,
                            });
                        }
                    }
                });
            }
        });
    // Rune's link hover supplies the shaped pill bounds, including wrapped
    // lines, without probing glyphs or changing the editor selection.
    active(e).fold(field, |field, (range, id, asset)| {
        field.link(
            Link::new(range, id)
                .role("text")
                .label(str_at(&asset.image, "name")),
        )
    })
}

// Keep text, layout and edge contrast fixed. Only Rune's first shadow
// changes, with no view rebuilds or application timers between keyframes.
const BREATH: &[rune::ShadowBeat] = &[
    rune::ShadowBeat::new(0.).blur(8.).alpha(0.55),
    rune::ShadowBeat::new(1.8).blur(13.),
    rune::ShadowBeat::new(3.6).blur(8.).alpha(0.55),
];

pub(crate) fn shell(
    key: &str,
    focus: bool,
    active: bool,
    top: f32,
    bottom: f32,
    cx: &Cx<State>,
) -> El {
    let shell = col()
        .key(key)
        .w_full()
        .min_w(0.)
        .motion(rune::Spring::NONE)
        .px(crate::graphite::READER_INSET)
        .pt(top)
        .pb(bottom)
        .fill(paint(WELL))
        .radius(4.);
    if !focus {
        return shell.border(1., line());
    }
    if cx.system_increased_contrast() {
        return shell.border(2., accent());
    }
    // The shell sits flush against the clipped reader. Keep the light inside it.
    let animate = active && !cx.is_reduced_motion();
    let shell = shell
        .border(g::FOCUS_WIDTH, paint(g::FOCUS))
        .box_shadow(rune::Shadow {
            inset: true,
            blur: 8.,
            color: accent().alpha(if animate { 0.29 } else { 0.16 }),
            ..Default::default()
        });
    if animate {
        shell.shadow_sequence(rune::ShadowSequence::new(BREATH).repeating().fps(12.))
    } else {
        shell
    }
}

pub(super) fn reply_shell(
    e: &Editor,
    id: &str,
    s: &State,
    checklist_card: bool,
    field: El,
    actions: El,
    cx: &Cx<State>,
) -> El {
    let key = format!("reply-{id}");
    let drag = matches!(e.composer.drag, Some(Drag::Reader | Drag::Field(..)));
    let focused = s.editing && e.text.focused;
    let moved = id.to_owned();
    let left = id.to_owned();
    // Follow-ups need a taller line for image controls. Keep the first text
    // line centered at its checklist position without moving the actions.
    let lift = if checklist_card && !e.checklist {
        (REMOVE_TARGET - CHECKLIST_LINE_HEIGHT) / 2.
    } else {
        0.
    };
    let mut root = shell(
        "reply-shell",
        focused || drag,
        focused && s.focus_motion_active(),
        10. - lift,
        4.,
        cx,
    )
        .on_pointer_move_local(move |s: &mut State, point, tx| {
            let e = entry(s, &moved);
            e.composer.pointer = Some([point.window_x, point.window_y]);
            if e.composer.hovered_token.is_none() {
                tx.live_only();
            }
        })
        .on_hover_change(move |s: &mut State, over, _| {
            if !over {
                let e = entry(s, &left);
                e.composer.hovered_token = None;
                e.composer.pointer = None;
            }
        })
        .child(drop_zone(
            col()
                .key("reply-viewport")
                .w_full()
                .min_w(0.)
                .shrink()
                .min_h(44. + lift)
                .max_h(REMOVE_TARGET * 8. + lift)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .child(field),
            true,
        ))
        .child(actions);
    if let Some([x, y, w, h]) = cx.layout("reply-shell") {
        if let Some(Drag::Field(px, py)) = e.composer.drag {
            root = root.child(
                rune::el()
                    .absolute(
                        (px - x).clamp(10., (w - 10.).max(10.)),
                        (py - y - 10.).clamp(7., (h - 30.).max(7.)),
                    )
                    .size(2., 22.)
                    .radius(1.)
                    .fill(accent()),
            );
        }
        if !e.busy && !e.uncertain && e.composer.drag.is_none() {
            let hovered = e
                .composer
                .hovered_at(e.generation, cx.layout(&key))
                .and_then(|(token, rect)| {
                    e.text
                        .pills()
                        .find(|(_, id)| *id == token)
                        .map(|pill| (pill, rect))
                });
            let selected = focused
                .then(|| selected(e).zip(cx.field_selection_rects(&key).into_iter().next()))
                .flatten();
            let is_hovered = hovered.is_some();
            if let Some(((range, token), [chip_x, chip_y, chip_w, chip_h])) = hovered.or(selected) {
                let left = chip_x + chip_w - x - REMOVE_TARGET;
                let top = chip_y - y + (chip_h - REMOVE_TARGET) / 2.;
                if chip_w >= REMOVE_TARGET
                    && left >= 8.
                    && left + REMOVE_TARGET <= w
                    && cx.layout("reply-viewport").is_some_and(|[_, vy, _, vh]| {
                        top + y >= vy - 0.5 && top + y + REMOVE_TARGET <= vy + vh + 0.5
                    })
                {
                    let id = id.to_owned();
                    let key = format!("reply-image-remove-{token}");
                    let name = e
                        .composer
                        .assets
                        .get(token)
                        .map_or("image", |asset| str_at(&asset.image, "name"));
                    let is_selected = self::selected(e).is_some_and(|(_, key)| key == token);
                    let fill = chip_fill(is_selected, is_hovered);
                    root = root.child(
                        rune::el()
                            .absolute(left, top)
                            .size(REMOVE_TARGET, REMOVE_TARGET)
                            .key(key)
                            .role("button")
                            .label(format!("Remove attachment, {name}"))
                            .help("Remove attachment")
                            .preserve_focus_on_press(true)
                            .child(
                                rune::el()
                                    .absolute(0., 4.)
                                    .size(REMOVE_TARGET, 20.)
                                    .radius(4.)
                                    .linear_gradient(
                                        std::f32::consts::FRAC_PI_2,
                                        [(0., fill.alpha(0.)), (0.32, fill), (1., fill)],
                                    ),
                            )
                            .child(
                                rune::el()
                                    .absolute(11., 6.)
                                    .size(16., 16.)
                                    .radius(4.)
                                    .fill(paint(SEGMENT))
                                    .border(1., line())
                                    .shape(rune::Shape::new().stroke_svg(
                                        "M5 5l6 6M11 5l-6 6",
                                        1.5,
                                        rune::LineCap::Round,
                                        paint(TITLE),
                                    )),
                            )
                            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                                let e = entry(s, &id);
                                let after = |at: usize| {
                                    if at >= range.end {
                                        at - range.len()
                                    } else {
                                        at.min(range.start)
                                    }
                                };
                                e.text.undo_group(|edit| {
                                    let (anchor, focus) = (after(edit.anchor), after(edit.focus));
                                    edit.set_selection(range.start, range.end);
                                    edit.insert("");
                                    edit.set_selection(anchor, focus);
                                });
                                e.composer.hovered_token = None;
                                changed(s, &id);
                                tx.focus_when_shown(format!("reply-{id}"), false);
                            }),
                    );
                }
            }
        }
    }
    root
}
