//! AppKit selection only. The bridge validates and snapshots the bytes.
use std::ffi::{c_char, CStr};

unsafe extern "C" {
    fn async_inbox_pick_images() -> *mut c_char;
    fn async_inbox_free_image_paths(pointer: *mut c_char);
}

pub fn pick() -> Option<Vec<String>> {
    if rune::is_headless() || cfg!(test) {
        return None;
    }
    // SAFETY: invoked synchronously on the UI thread; Swift returns an owned
    // NUL-terminated allocation, freed exactly once after copying its bytes.
    unsafe {
        let pointer = async_inbox_pick_images();
        if pointer.is_null() {
            return None;
        }
        let paths = serde_json::from_slice(CStr::from_ptr(pointer).to_bytes()).ok();
        async_inbox_free_image_paths(pointer);
        paths
    }
}
