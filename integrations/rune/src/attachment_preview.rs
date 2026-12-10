//! AppKit Quick Look reads private snapshot copies, never the original paths.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{
    cell::RefCell,
    ffi::{CString, c_char},
    fs::OpenOptions,
    io::Write,
    os::unix::fs::OpenOptionsExt,
};

thread_local! {
    static SNAPSHOTS: RefCell<Option<tempfile::TempDir>> = const { RefCell::new(None) };
}

unsafe extern "C" {
    fn async_inbox_preview_attachments(
        paths: *const c_char,
        index: isize,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> bool;
    fn async_inbox_closed_attachment_preview() -> isize;
}

pub fn show<'a>(images: impl Iterator<Item = &'a Value>, index: usize) -> bool {
    show_from(images, index, None)
}

pub fn show_from<'a>(
    images: impl Iterator<Item = &'a Value>,
    index: usize,
    source: Option<[f32; 4]>,
) -> bool {
    if rune::is_headless() || cfg!(test) {
        return false;
    }
    let Ok((directory, paths)) = snapshot(images) else {
        return false;
    };
    // SAFETY: Rune invokes this handler on the AppKit thread and Swift copies
    // the NUL-terminated JSON synchronously.
    let [x, y, width, height] = source.unwrap_or_default().map(f64::from);
    if unsafe {
        async_inbox_preview_attachments(paths.as_ptr(), index as isize, x, y, width, height)
    } {
        SNAPSHOTS.with(|state| state.replace(Some(directory)));
        true
    } else {
        false
    }
}

fn snapshot<'a>(
    images: impl Iterator<Item = &'a Value>,
) -> std::io::Result<(tempfile::TempDir, CString)> {
    use std::{io::Error, path::Path};
    let directory = tempfile::Builder::new()
        .prefix("async-inbox-preview-")
        .tempdir()?;
    let mut paths = Vec::new();
    for (index, image) in images.enumerate() {
        let name = image["name"]
            .as_str()
            .ok_or_else(|| Error::other("missing image name"))?;
        if Path::new(name).file_name().and_then(|p| p.to_str()) != Some(name) {
            return Err(Error::other("invalid image name"));
        }
        let subdirectory = directory.path().join(index.to_string());
        std::fs::create_dir(&subdirectory)?;
        let path = subdirectory.join(name);
        let bytes = STANDARD
            .decode(image["data"].as_str().unwrap_or_default())
            .map_err(Error::other)?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?
            .write_all(&bytes)?;
        paths.push(path);
    }
    let paths = CString::new(serde_json::to_vec(&paths)?).map_err(Error::other)?;
    Ok((directory, paths))
}

pub fn closed_index() -> Option<usize> {
    if rune::is_headless() || cfg!(test) {
        return None;
    }
    // SAFETY: Swift reads main-thread-only preview state synchronously.
    usize::try_from(unsafe { async_inbox_closed_attachment_preview() }).ok()
}
