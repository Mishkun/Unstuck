//! Swift owns the NSStatusItem; Rune alone owns NSApplication and its delegate.
use rune::raw_window_handle::RawWindowHandle;
use std::{
    cell::RefCell,
    fs::{File, OpenOptions},
    io::Write,
    time::{SystemTime, UNIX_EPOCH},
};

thread_local! {
    static OPEN_WINDOW: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    static ACTION_TIMINGS: RefCell<Option<File>> = const { RefCell::new(None) };
}

unsafe extern "C" {
    fn async_inbox_set_process_name(name: *const std::ffi::c_char);
    fn async_inbox_status_start(open: extern "C" fn());
    fn async_inbox_status_stop();
    fn async_inbox_status_show_menu();
    fn async_inbox_app_is_active() -> bool;
    fn async_inbox_prepare_background_restore(view: *mut std::ffi::c_void) -> bool;
    fn async_inbox_prepare_covered_window(view: *mut std::ffi::c_void) -> bool;
    fn async_inbox_sidebar_width() -> f32;
    fn async_inbox_set_sidebar_width(width: f32);
}

pub fn set_process_name(name: &str) {
    // The instance name rejects control characters, including interior NULs.
    let name = std::ffi::CString::new(name).expect("valid instance name");
    // SAFETY: Swift copies the string synchronously before AppKit starts.
    unsafe { async_inbox_set_process_name(name.as_ptr()) };
}

pub fn sidebar_width() -> Option<f32> {
    let width = unsafe { async_inbox_sidebar_width() };
    (width.is_finite() && width > 0.).then_some(width)
}

pub fn set_sidebar_width(width: Option<f32>) {
    unsafe { async_inbox_set_sidebar_width(width.unwrap_or(0.)) }
}

/// Open the existing secondary status menu after the current key dispatch.
///
/// No-op when no live status item is attached (including scenes/headless runs)
/// or when it is terminating. AppKit handles navigation and Rune guards Quit.
pub fn show_menu() {
    // SAFETY: Swift only enqueues work on the main queue; no AppKit state is
    // accessed on the caller's thread and no borrowed pointers cross the ABI.
    unsafe { async_inbox_status_show_menu() };
}

extern "C" fn open() {
    // Never unwind across the Swift ABI.
    let _ = std::panic::catch_unwind(|| {
        ACTION_TIMINGS.with(|output| {
            if let Some(output) = output.borrow_mut().as_mut()
                && let Ok(timestamp) = SystemTime::now().duration_since(UNIX_EPOCH)
            {
                let _ = writeln!(output, "{}", timestamp.as_nanos());
            }
        });
        OPEN_WINDOW.with(|window| {
            if let Some(window) = window.borrow().as_ref() {
                window();
            }
        });
    });
}

fn start(open_window: impl Fn() + 'static) {
    OPEN_WINDOW.with(|slot| *slot.borrow_mut() = Some(Box::new(open_window)));
    // SAFETY: Both startup hooks run on Rune's UI thread after NSApp is
    // available. The C callback is static and never unwinds across the ABI.
    unsafe { async_inbox_status_start(open) };
}

pub fn background_reopen() -> bool {
    // SAFETY: Rune invokes its reopen hook on the main thread.
    // An explicit Dock/Finder activation can use Rune's standard reopen; an
    // open -g delivered to an inactive process cannot use it to seize focus.
    crate::instance::id() != crate::instance::DEFAULT_ID || !unsafe { async_inbox_app_is_active() }
}

pub fn restore_behind_owner<S: 'static>(app: rune::App<S>) -> rune::App<S> {
    let mut first_window = true;
    app.open_inactive()
        .window_options(rune::WindowOptions::default().visible(false))
        .on_window(move |window| {
            if !std::mem::take(&mut first_window) {
                return;
            }
            let prepared = window.with_raw_handle(|raw| {
                let RawWindowHandle::AppKit(raw) = raw.as_raw() else {
                    return false;
                };
                // SAFETY: Rune borrows the NSView on the main thread.
                unsafe { async_inbox_prepare_background_restore(raw.ns_view.as_ptr()) }
            });
            if matches!(prepared, Ok(true)) {
                // Rune updates its own visibility without requesting focus;
                // Swift substitutes orderBack for the first order-in.
                window.show();
            } else {
                eprintln!("Could not restore the inbox behind the foreground window");
            }
        })
}

pub fn covered_fixture<S: 'static>(app: rune::App<S>) -> rune::App<S> {
    let handle = app.handle();
    app.accessory()
        .open_inactive()
        .cpu_first(rune::CpuFirst::Only)
        .window_options(
            rune::WindowOptions::default()
                .visible(false)
                .click_through(true),
        )
        .on_reopen(|_, _, _| true)
        .on_window(move |window| {
            let prepared = window.with_raw_handle(|raw| {
                let RawWindowHandle::AppKit(raw) = raw.as_raw() else {
                    return false;
                };
                // SAFETY: Rune calls the hook on the main thread with a live,
                // borrowed NSView. Swift doesn't retain that pointer.
                unsafe { async_inbox_prepare_covered_window(raw.ns_view.as_ptr()) }
            });
            if matches!(prepared, Ok(true)) {
                // Rune's inspector snap requires a logically shown window.
                // Show never requests focus. The native window is transparent
                // and ignores the mouse before it is first ordered in.
                handle.show();
            } else {
                eprintln!("Could not prepare an invisible, click-through fixture window");
                handle.quit();
            }
        })
}

fn stop() {
    // SAFETY: private, only installed as Rune UI-thread lifecycle callbacks.
    // Swift synchronously drains the counts queue and reaps its process group.
    unsafe { async_inbox_status_stop() };
    OPEN_WINDOW.with(|window| *window.borrow_mut() = None);
    ACTION_TIMINGS.with(|output| *output.borrow_mut() = None);
}

/// Attach only to a live native application, never scenes or headless tests.
pub fn attach<S: 'static>(app: rune::App<S>, background: bool) -> rune::App<S> {
    if rune::is_headless()
        || cfg!(test)
        || std::env::args().any(|arg| arg == "--scene" || arg.starts_with("--scene="))
    {
        return app;
    }
    // Resolve and open once, before callbacks are installed. With no opt-in,
    // clicks only check the empty slot: no clock, environment, allocation or I/O.
    // append without create requires the caller to pre-create the .action file.
    let output = std::env::var_os("ASYNC_INBOX_PRESENT_TIMINGS").and_then(|path| {
        OpenOptions::new()
            .append(true)
            .open(std::path::Path::new(&path).with_extension("action"))
            .ok()
    });
    ACTION_TIMINGS.with(|slot| *slot.borrow_mut() = output);
    let app = if background {
        // Rune drains startup updates on resume even without a window. The
        // status item and its user-driven Open must not wait for a frame.
        let handle = app.handle();
        let window = handle.clone();
        handle.update_if(move |_, _| {
            start(move || {
                window.open();
                // open_inactive suppresses focus on the first creation;
                // this request is only made from the human's status click.
                window.focus();
            });
            false
        });
        app
    } else {
        app.on_ready(|window| {
            let window = window.clone();
            start(move || window.open());
        })
    };
    app.on_quit(|_, _| stop()).on_display_close(stop)
}
