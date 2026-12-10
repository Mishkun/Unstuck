use super::*;
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, write_png};

// Distinct true-color runs let the headless raster test find each run's ink.
const CYRILLIC_FIXTURE: &str = concat!(
    "\x1b[2J\x1b[H\x1b[?25l",
    "\x1b[38;2;255;80;80mHHHH\x1b[38;2;80;255;80mHHHH\x1b[38;2;100;140;255mHHHH\x1b[0m\r\n",
    "\x1b[38;2;255;80;80mНННН\x1b[38;2;80;255;80mHHHH\x1b[38;2;100;140;255mНННН\x1b[0m\r\n",
    "\x1b[38;2;255;80;80mПривет\x1b[38;2;80;255;80mAPI42\x1b[38;2;100;140;255mмир!\x1b[0m\r\n",
    "\x1b[1;38;2;255;80;80mЖШЩЫЖШЩЫ\x1b[22;38;2;80;255;80mHHHH\x1b[38;2;100;140;255mЖШЩЫ\x1b[0m\r\n",
    "\x1b[38;2;255;80;80m漢e\u{301}🚀\x1b[38;2;80;255;80mHHHH\x1b[0m\r\n",
    "\x1b[38;2;255;80;80m-> != == <=\r\n",
    "-  !  =  < \r\n",
    " >  =  =  =\x1b[0m\r\n",
);

fn feed_fixture(s: &State) {
    let ws = surface::active_terminal_workspace_key(s).unwrap();
    let tab = &s.terminal().workspaces[&ws].tabs[0];
    tab.backend
        .fixture_stream()
        .unwrap()
        .feed(CYRILLIC_FIXTURE.as_bytes());
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let snapshot = tab.session.snapshot();
        if snapshot
            .screen_rows
            .get(7)
            .is_some_and(|row| row.trimmed_text() == " >  =  =  =")
        {
            let row = &snapshot.screen_rows[4];
            assert_eq!(row.trimmed_text(), "漢e\u{301}🚀HHHH");
            assert_eq!(
                row.cells[..6]
                    .iter()
                    .map(|cell| cell.width)
                    .collect::<Vec<_>>(),
                [2, 0, 1, 2, 0, 1]
            );
            assert_eq!(snapshot.screen_rows[1].trimmed_text(), "ННННHHHHНННН");
            assert_eq!(snapshot.screen_rows[2].trimmed_text(), "ПриветAPI42мир!");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Cyrillic fixture did not reach Ghostty"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn colored_cyrillic_and_ascii_share_the_terminal_grid() {
    // Each case starts with a cold process-wide Rune font cache and a private
    // Inbox config so the first-paint assertions do not depend on user settings.
    const CASE: &str = "INBOX_TERMINAL_RASTER_CASE";
    let Ok(case) = std::env::var(CASE) else {
        for (case, config) in [
            ("1080-default", None),
            ("1440-default", None),
            (
                "1080-missing",
                Some(r#"{"family":"Inbox Missing Font Fixture 5792","size":16}"#),
            ),
            (
                "1080-configured",
                Some(r#"{"family":"Menlo","size":12,"features":["-calt"]}"#),
            ),
            (
                "1080-unsupported",
                Some(r#"{"family":"Menlo","size":12,"features":["+calt"]}"#),
            ),
            (
                "1080-malformed",
                Some(r#"{"family":"Menlo","size":"broken"}"#),
            ),
        ] {
            let config_root = tempfile::tempdir().unwrap();
            if let Some(config) = config {
                let opencode = config_root.path().join("opencode");
                fs::create_dir(&opencode).unwrap();
                fs::write(opencode.join("async-inbox-terminal.json"), config).unwrap();
            }
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["sidekick_terminal::cyrillic_tests::colored_cyrillic_and_ascii_share_the_terminal_grid", "--exact", "--nocapture"])
                .env(CASE, case)
                .env("XDG_CONFIG_HOME", config_root.path())
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "{case}: {}\\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let stderr = String::from_utf8_lossy(&output.stderr);
            let warning = "Inbox: terminal font config";
            let reason = match case {
                "1080-malformed" => Some("ignoring config: invalid JSON or setting"),
                "1080-unsupported" => Some("unsupported feature setting"),
                _ => None,
            };
            assert_eq!(
                stderr.matches(warning).count(),
                usize::from(reason.is_some()),
                "{stderr}"
            );
            if let Some(reason) = reason {
                assert!(stderr.contains(reason), "{stderr}");
            }
            for line in stderr.lines() {
                if line.starts_with("terminal-raster ") || line.starts_with(warning) {
                    eprintln!("{line}");
                }
            }
        }
        return;
    };
    let (width, height, pane_width, size, family) = match case.as_str() {
        "1080-default" | "1080-malformed" => (1080, 760, 330., 18., font::default_family()),
        "1440-default" => (1440, 900, 468., 18., font::default_family()),
        "1080-missing" => (1080, 760, 330., 16., font::default_family()),
        "1080-configured" | "1080-unsupported" => (1080, 760, 330., 12., "Menlo"),
        _ => panic!("unknown fixture case {case}"),
    };
    let mut spec = rune::AppSpec::new(
        "Inbox terminal test",
        (width as f32, height as f32),
        || {
            let mut s = State::default();
            crate::ui::fixture_sidekick(&mut s, "terminal-wide");
            feed_fixture(&s);
            s
        },
        |s, cx| {
            let (w, h) = cx.window_size();
            let pane_width = if w == 1080. { 330. } else { 468. };
            col()
                .w_full()
                .h_full()
                .child(pane(s, cx, (pane_width, h)).w(pane_width).h(h))
        },
    );
    spec.families = (".SF NS", ".SF NS Mono");
    spec.setup = Some(|state, _| {
        state.sidekick_terminal.configure_font();
        if matches!(
            std::env::var(CASE).as_deref(),
            Ok("1080-malformed" | "1080-unsupported")
        ) {
            // A second load in the same process should be silent.
            let _ = font::Settings::load();
        }
    });
    let mut runtime = rune::App::new(spec)
        .headless_runtime((width as f32, height as f32), rune::Env::new(true, 2.));
    let (wake, ready) = mpsc::channel();
    runtime
        .text
        .set_async_fallback_waker(Some(Arc::new(move || {
            let _ = wake.send(());
        })));
    let gpu = Gpu::headless();
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let target = Offscreen::new(&gpu.device, width * 2, height * 2);

    let mut paint = |runtime: &mut rune::Runtime<State>, label| {
        runtime.frame(0.);
        renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, runtime);
        let rgba = target.read(&gpu.device);
        if let Some(dir) = std::env::var_os("INBOX_TERMINAL_RASTER_EVIDENCE") {
            let path = std::path::PathBuf::from(dir)
                .join(format!("after-{case}-{label}-{width}x{height}.png"));
            write_png(&path, width * 2, height * 2, &rgba).unwrap();
        }
        let ([x, y, w, _], _) = runtime.presented(SCREEN_KEY).unwrap();
        assert!(w < pane_width);
        let style = surface::grid::terminal_font_style(runtime.state.knobs());
        assert_eq!(style.1.size, size);
        let rune::Family::Named(names) = style.1.family else {
            panic!("terminal did not select a named family");
        };
        assert_eq!(names.split(',').next().unwrap().trim_matches('"'), family);
        let (cell, advance) = rune::text::lend(&mut runtime.text, || {
            (
                surface::grid::cell_metrics_at(style.0, style.1, 2.),
                rune::text::advance("MMMMMMMMMM", style.1) / 10.,
            )
        });
        let (x, y) = ((x * 2.).round() as usize, (y * 2.).round() as usize);
        let (cw, ch) = ((cell.0 * 2.) as usize, (cell.1 * 2.) as usize);
        let stride = width as usize * 2 * 4;
        // Compare adjacent operator glyphs with the same glyphs isolated by
        // spaces at the exact same columns. Ligatures change the raster.
        let row_ink = |row: usize| {
            (y + row * ch..y + (row + 1) * ch)
                .flat_map(|py| {
                    let start = py * stride + x * 4;
                    rgba[start..start + 11 * cw * 4].chunks_exact(4)
                })
                .map(|px| px[0].saturating_sub(px[1]))
                .collect::<Vec<_>>()
        };
        let operators = row_ink(5);
        assert!(
            operators.iter().any(|&value| value > 100),
            "missing operator ink"
        );
        let separated = row_ink(6)
            .into_iter()
            .zip(row_ink(7))
            .map(|(left, right)| left.max(right))
            .collect::<Vec<_>>();
        assert!(
            operators == separated,
            "{case} {label}: -> != == <= changed in context"
        );
        let wide_row = y + 4 * ch;
        let wide_glyph = |col| {
            (wide_row..wide_row + ch)
                .flat_map(|py| {
                    let start = py * stride + (x + col * cw) * 4;
                    rgba[start..start + 2 * cw * 4].chunks_exact(4)
                })
                .map(|px| [px[0], px[1], px[2]])
                .collect::<Vec<_>>()
        };
        let (cjk, emoji) = (wide_glyph(0), wide_glyph(3));
        let cjk_crosses_cell = cjk
            .chunks_exact(2 * cw)
            .any(|scanline| scanline[cw..].contains(&[255, 80, 80]));
        // A red missing-glyph box over a neutral background has equal green
        // and blue channels. Apple Color Emoji contributes its own colors.
        let emoji_has_color = emoji.iter().any(|&[_, g, b]| g.abs_diff(b) > 16);
        let mut rows = Vec::new();
        for row in 0..5 {
            let mut groups = Vec::new();
            for color in [[255, 80, 80], [80, 255, 80], [100, 140, 255]] {
                let mut ranges: Vec<(usize, usize)> = Vec::new();
                for dx in 0..320 {
                    if (y + row * ch..y + (row + 1) * ch)
                        .any(|py| rgba[py * stride + (x + dx) * 4..][..3] == color)
                    {
                        if let Some((_, last)) =
                            ranges.last_mut().filter(|(_, last)| *last + 1 == dx)
                        {
                            *last = dx;
                        } else {
                            ranges.push((dx, dx));
                        }
                    }
                }
                groups.push(ranges);
            }
            rows.push(groups);
        }
        eprintln!(
            "terminal-raster {case} {label}: {family}, {size}pt; grid={w}pt cell=({cw},{ch})px measured_advance={advance:.4}pt; -> != == <= match isolated glyphs"
        );
        assert!(
            (cell.0 - advance).abs() <= 0.25,
            "cached pitch differs from resolved typeface advance"
        );
        assert!(
            cjk_crosses_cell,
            "{case} {label}: 漢 rendered as a narrow placeholder"
        );
        assert!(
            emoji_has_color,
            "{case} {label}: 🚀 did not use color emoji"
        );
        (cw, ch, rows, [cjk, emoji])
    };

    let first = paint(&mut runtime, "first");
    // Let the same async repair path run if any other font was requested.
    let _ = ready.recv_timeout(Duration::from_millis(100));
    let second = paint(&mut runtime, "settled");
    assert_eq!(
        first.3, second.3,
        "wide glyphs changed after their first paint"
    );
    for (cw, _, rows, _) in [&first, &second] {
        assert_eq!(
            rows[0], rows[1],
            "the ASCII H and Cyrillic Н controls must land on the same cells"
        );
        for (run, ink) in rows[0].iter().enumerate() {
            assert_eq!(ink.len(), 4);
            for (index, &(left, right)) in ink.iter().enumerate() {
                let col = run * 4 + index;
                assert!((col * cw..(col + 1) * cw).contains(&left) && right < (col + 1) * cw);
            }
        }
        // The varied Russian sample starts its green run at column 6 and blue at column 11.
        for (color, col) in [(1, 6), (2, 11)] {
            let start = rows[2][color].first().unwrap().0;
            assert!((col * cw..(col + 1) * cw).contains(&start));
        }
        // One CJK cell pair, one combining cluster, and one emoji pair occupy five columns.
        assert_eq!(rows[4][1].first().unwrap().0, rows[0][1][1].0);
    }

    // Exercise the existing Rune/Ghostty selection path across the three color runs.
    let ([x, y, _, _], _) = runtime.presented(SCREEN_KEY).unwrap();
    let (cw, ch, _, _) = second;
    let (cw, ch) = (cw as f32 / 2., ch as f32 / 2.);
    let (left, right, row) = (x + 0.5 * cw, x + 11.5 * cw, y + 1.5 * ch);
    runtime.pointer_down(left, row);
    runtime.frame(0.);
    runtime.pointer_move(right, row);
    runtime.frame(0.);
    runtime.pointer_up(right, row);
    runtime.frame(0.);
    let ws = surface::active_terminal_workspace_key(&runtime.state).unwrap();
    let tab = &runtime.state.terminal().workspaces[&ws].tabs[0];
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if tab.session.selected_text().as_deref() == Some("ННННHHHHНННН")
            && tab.session.snapshot().screen_rows[1]
                .bg_spans
                .iter()
                .any(|span| span.selected)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "unexpected terminal selection: {:?}",
            tab.session.selected_text()
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}
