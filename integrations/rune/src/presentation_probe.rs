//! Opt-in acceptance probe: report only presented queue frames, never row content.
use crate::ui::State;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    fs::OpenOptions,
    io::Write,
    rc::Rc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub fn attach(app: rune::App<State>) -> rune::App<State> {
    let Some(path) = std::env::var_os("ASYNC_INBOX_PRESENT_TIMINGS") else {
        return app;
    };
    let Ok(mut report) = OpenOptions::new().append(true).open(&path) else {
        return app;
    };
    let phases_path = std::path::Path::new(&path).with_extension("encoded");
    let mut phases = OpenOptions::new().append(true).open(phases_path).ok();
    let mut drawables = OpenOptions::new()
        .append(true)
        .open(std::path::Path::new(&path).with_extension("drawables"))
        .ok();
    let encoded = Rc::new(Cell::new(0));
    let content = Rc::new(RefCell::new(BTreeSet::new()));
    let drawn_seq = Rc::clone(&encoded);
    let drawn_content = Rc::clone(&content);
    app.on_frame_encoded(move |frame| {
        encoded.set(frame.seq());
        if let Some(output) = phases.as_mut()
            && let Some(update) = frame.update_ms()
            && let Some(time) = wall_nanos(frame.at())
        {
            let _ = writeln!(
                output,
                "{} {} {:.3} {:.3}",
                frame.seq(),
                time,
                update,
                frame.encode_ms().unwrap_or_default()
            );
        }
    })
    .on_frame_drawn(move |rt| {
        if rt.state.rows.iter().any(|row| {
            row["id"]
                .as_str()
                .is_some_and(|id| rt.find(&format!("row-{id}")).is_some())
        }) {
            let mut pending = drawn_content.borrow_mut();
            pending.insert(drawn_seq.get());
            if pending.len() > 64 {
                pending.pop_first();
            }
        }
    })
    .on_frame_presented(move |frame| {
        let queue_frame = content.borrow_mut().remove(&frame.seq());
        let timestamp = frame.presented_at().and_then(wall_nanos);
        if let Some(output) = drawables.as_mut()
            && let Some(now) = wall_nanos(Instant::now())
        {
            let _ = writeln!(
                output,
                "{} {} {} {}",
                frame.seq(),
                now,
                u8::from(queue_frame),
                timestamp.unwrap_or(0)
            );
        }
        if queue_frame && let Some(timestamp) = timestamp {
            let _ = writeln!(report, "{timestamp}");
        }
    })
}

fn wall_nanos(at: Instant) -> Option<u128> {
    let wall = SystemTime::now().checked_sub(Instant::now().saturating_duration_since(at))?;
    Some(wall.duration_since(UNIX_EPOCH).ok()?.as_nanos())
}
