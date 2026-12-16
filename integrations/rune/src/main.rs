#![deny(unsafe_code)]

mod backend;
mod cards;
mod graphite;
#[cfg(target_os = "macos")]
mod native_route;
mod presentation_probe;
mod project_glyph;
mod projects;
mod sidekick_browser;
mod sidekick_terminal;
mod ui;

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Launch {
    Normal,
    Hidden,
    Visible,
    Covered,
}

#[cfg(target_os = "macos")]
const BACKGROUND_LAUNCH: &str = "ASYNC_INBOX_BACKGROUND_LAUNCH";
#[cfg(target_os = "macos")]
const COVERED_TEST: &str = "ASYNC_INBOX_COVERED_TEST";

#[cfg(target_os = "macos")]
fn launch_policy(isolated: bool, mode: Option<&str>, covered: bool) -> Launch {
    match (isolated, mode, covered) {
        (_, _, true) => Launch::Covered,
        (_, Some("visible"), false) => Launch::Visible,
        (true, _, false) | (_, Some(_), false) => Launch::Hidden,
        _ => Launch::Normal,
    }
}

#[cfg(target_os = "macos")]
fn launch_mode(instance: &str) -> Launch {
    let covered = std::env::var_os(COVERED_TEST).is_some();
    if covered
        && !(instance.starts_with("dev.opencode.async-inbox.native.dev.covered-")
            && std::env::var(COVERED_TEST).as_deref() == Ok("1")
            && std::env::args()
                .any(|arg| arg == "--inspect-socket" || arg.starts_with("--inspect-socket="))
            && ["ASYNC_INBOX_SERVICE_FILE", "ASYNC_INBOX_SOURCES_FILE"]
                .into_iter()
                .all(|key| {
                    std::env::var_os(key).is_some_and(|path| {
                        let path = std::path::Path::new(&path);
                        path.is_absolute() && path.is_file()
                    })
                }))
    {
        eprintln!("{COVERED_TEST} requires an isolated covered fixture, private service/sources and --inspect-socket");
        std::process::exit(2);
    }
    let mode = std::env::var_os(BACKGROUND_LAUNCH);
    launch_policy(
        instance != opencode_inbox::instance::DEFAULT_ID,
        mode.as_ref()
            .map(|value| value.to_str().unwrap_or_default()),
        covered,
    )
}

#[cfg(target_os = "macos")]
fn has_app_bundle(executable: &std::path::Path) -> bool {
    let Some(macos) = executable.parent() else {
        return false;
    };
    let Some(contents) = macos.parent() else {
        return false;
    };
    macos.ends_with("MacOS")
        && contents.ends_with("Contents")
        && contents.parent().is_some_and(|bundle| {
            bundle
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        })
}

#[cfg(all(test, target_os = "macos"))]
mod launch_tests {
    use super::*;

    #[test]
    fn normal_launch_is_unchanged_and_automation_fails_closed() {
        assert_eq!(launch_policy(false, None, false), Launch::Normal);
        assert_eq!(launch_policy(false, Some("hidden"), false), Launch::Hidden);
        assert_eq!(
            launch_policy(false, Some("visible"), false),
            Launch::Visible
        );
        assert_eq!(
            launch_policy(false, Some("unexpected"), false),
            Launch::Hidden
        );
        assert_eq!(launch_policy(true, Some("visible"), false), Launch::Visible);
        assert_eq!(launch_policy(false, Some("1"), false), Launch::Hidden);
        assert_eq!(launch_policy(true, None, false), Launch::Hidden);
        assert_eq!(launch_policy(true, Some("hidden"), true), Launch::Covered);
    }

    #[test]
    fn bare_binary_cannot_run_live() {
        use std::path::Path;
        assert!(has_app_bundle(Path::new(
            "/x/Inbox.app/Contents/MacOS/opencode-inbox"
        )));
        assert!(!has_app_bundle(Path::new("/x/target/debug/opencode-inbox")));
        assert!(!has_app_bundle(Path::new(
            "/x/build/Contents/MacOS/opencode-inbox"
        )));
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    if std::env::args_os().nth(1).as_deref() == Some("--background-launch-capability".as_ref()) {
        // package.py looks for this exact compiled literal without running the binary.
        println!("ASYNC_INBOX_MACOS_BACKGROUND_STARTUP_CAPABILITY_V1");
        return;
    }
    #[cfg(target_os = "macos")]
    if std::env::args_os().nth(1).as_deref() == Some("--native-route-capability".as_ref()) {
        println!("ASYNC_INBOX_NATIVE_ROUTE_STARTUP_CAPABILITY_V1");
        return;
    }
    let headless = rune::is_headless();
    if !headless && std::env::var_os("ASYNC_INBOX_HEADLESS_ONLY").is_some() {
        eprintln!(
            "dev.sh arguments must select Rune headless tooling (for example --tree or --snap)"
        );
        std::process::exit(2);
    }
    #[cfg(target_os = "macos")]
    if !headless && !std::env::current_exe().is_ok_and(|exe| has_app_bundle(&exe)) {
        eprintln!("Live Inbox requires a packaged app; use scripts/dev-instance for development");
        std::process::exit(2);
    }
    #[cfg(target_os = "macos")]
    match native_route::at_startup() {
        Ok(Some(route)) => {
            for (key, path) in route.environment() {
                // SAFETY: this is startup on the initial thread, before AppKit,
                // the backend, UI setup, or any worker threads are started.
                #[allow(unsafe_code)]
                unsafe {
                    std::env::set_var(key, path);
                }
            }
        }
        Ok(None) => {}
        Err(error) => {
            eprintln!("Native Inbox route: {error}");
            std::process::exit(2);
        }
    }
    if headless {
        // Scene setup may start a fixture terminal before the first frame paints.
        graphite::use_system_appearance(
            rune::tooling::Args::parse().theme.as_deref() != Some("light"),
        );
    }
    let instance = opencode_inbox::instance::id();
    #[cfg(target_os = "macos")]
    let launch = if headless {
        Launch::Normal
    } else {
        launch_mode(&instance)
    };
    if !headless && !rune::single_instance(&instance) {
        return;
    }
    let name = opencode_inbox::instance::name();
    #[cfg(target_os = "macos")]
    if !headless {
        opencode_inbox::macos_status::set_process_name(&name);
    }
    let spec = rune::AppSpec {
        families: if cfg!(target_os = "macos") {
            (".SF NS", ".SF NS Mono")
        } else {
            ("Inter", "ui-monospace")
        },
        fonts: &[include_bytes!("../assets/BitcountGridSingle.ttf")],
        setup: Some(|state: &mut ui::State, waker| {
            #[cfg(target_os = "macos")]
            state.sidekick_terminal.configure_font();
            if !rune::is_headless()
                && !std::env::args().any(|a| a == "--scene" || a.starts_with("--scene="))
            {
                state.sidekick_terminal.configure(waker.clone());
                ui::start(state, waker);
            }
        }),
        poll: Some(|state, _, tx| {
            let visible = tx.window_visible();
            let changed = ui::poll(state, visible, tx) | sidekick_terminal::poll(state, tx);
            if changed && !visible {
                tx.prepare_text(ui::view, None);
            }
            changed
        }),
        scenes: &[
            ("fixture", ui::fixture),
            ("fixture-sidekick-terminal-wide", |s| {
                ui::fixture_sidekick(s, "terminal-wide")
            }),
            ("fixture-sidekick-terminal-rail", |s| {
                ui::fixture_sidekick(s, "terminal-rail")
            }),
            ("fixture-sidekick-terminal-dark-in-light", |s| {
                ui::fixture_sidekick(s, "terminal-dark-in-light")
            }),
            ("fixture-sidekick-terminal-light-in-dark", |s| {
                ui::fixture_sidekick(s, "terminal-light-in-dark")
            }),
            ("fixture-sidekick-browser", |s| {
                ui::fixture_sidekick(s, "browser")
            }),
            ("fixture-sidekick-other-session-empty", |s| {
                ui::fixture_sidekick(s, "other-session-empty")
            }),
            ("fixture-sidekick-expanded", |s| {
                ui::fixture_sidekick(s, "expanded")
            }),
            ("fixture-sidekick-engine-installing", |s| {
                ui::fixture_sidekick(s, "engine-installing")
            }),
            ("fixture-sidekick-engine-failed", |s| {
                ui::fixture_sidekick(s, "engine-failed")
            }),
            ("fixture-timeline", ui::fixture_timeline),
            (
                "fixture-reply-not-delivered",
                ui::fixture_reply_not_delivered,
            ),
            ("fixture-archive-scope", ui::fixture_archive_scope),
            ("fixture-snooze", ui::fixture_snooze),
            ("fixture-empty", ui::fixture_empty),
            ("fixture-unselected", ui::fixture_unselected),
            ("fixture-projects", ui::fixture_projects),
            ("fixture-projects-sidekick", ui::fixture_projects_sidekick),
            ("fixture-projects-a-tasks", projects::design_fixture::tasks),
            (
                "fixture-projects-workplace",
                projects::design_fixture::workplace,
            ),
            (
                "fixture-projects-a-sessions",
                projects::design_fixture::sessions,
            ),
            (
                "fixture-projects-a-composer",
                projects::design_fixture::composer,
            ),
            (
                "fixture-projects-a-narrow",
                projects::design_fixture::narrow,
            ),
            (
                "fixture-projects-a-closed",
                projects::design_fixture::closed,
            ),
            (
                "fixture-projects-empty-tasks",
                ui::fixture_projects_empty_tasks,
            ),
            ("fixture-checklist", ui::fixture_checklist),
            ("fixture-checklist-note", ui::fixture_checklist_note),
            ("fixture-checklist-progress", ui::fixture_checklist_progress),
            ("fixture-checklist-step-edit-one", |s| {
                ui::fixture_checklist_send(s, "step-edit-one")
            }),
            ("fixture-checklist-step-edit-several", |s| {
                ui::fixture_checklist_send(s, "step-edit-several")
            }),
            ("fixture-checklist-step-edit-several-folded", |s| {
                ui::fixture_checklist_send(s, "step-edit-several-folded")
            }),
            ("fixture-checklist-ready", ui::fixture_checklist_ready),
            ("fixture-checklist-progress-before", |s| {
                ui::fixture_checklist_send(s, "progress-before")
            }),
            ("fixture-checklist-progress-sent", |s| {
                ui::fixture_checklist_send(s, "progress-sent")
            }),
            ("fixture-checklist-final-before", |s| {
                ui::fixture_checklist_send(s, "final-before")
            }),
            ("fixture-checklist-final-sent", |s| {
                ui::fixture_checklist_send(s, "final-sent")
            }),
            ("fixture-checklist-unable-before", |s| {
                ui::fixture_checklist_send(s, "unable-before")
            }),
            ("fixture-checklist-unable-sent", |s| {
                ui::fixture_checklist_send(s, "unable-sent")
            }),
            ("fixture-checklist-steps-updated", |s| {
                ui::fixture_checklist_send(s, "steps-updated")
            }),
            ("fixture-selected", ui::fixture_selected),
            ("fixture-tray", ui::fixture_tray),
            ("fixture-tray-always", ui::fixture_tray_always),
            ("fixture-tray-reject", ui::fixture_tray_reject),
            ("fixture-tray-settled", ui::fixture_tray_settled),
            ("fixture-composer-tokens", ui::fixture_composer_tokens),
            ("fixture-sending", ui::fixture_sending),
            ("fixture-sent", ui::fixture_sent),
            ("fixture-failed", ui::fixture_failed),
            ("fixture-send-failed", ui::fixture_send_failed),
            ("fixture-offline", ui::fixture_offline),
            ("fixture-hidden", ui::fixture_hidden),
            ("fixture-sessions", ui::fixture_sessions),
            ("fixture-all-sessions", ui::fixture_all_sessions),
            ("fixture-goal-pause", ui::fixture_goal_pause),
            ("fixture-goal-complete", ui::fixture_goal_complete),
            ("fixture-goal-legacy", ui::fixture_goal_legacy),
            ("fixture-goal-service-rows", ui::fixture_goal_service_rows),
            ("fixture-capture", ui::fixture_capture),
            ("snapshot", ui::snapshot_queue),
            ("snapshot-reader", ui::snapshot_reader),
            ("snapshot-composer", ui::snapshot_composer),
        ],
        ..rune::AppSpec::new(
            Box::leak(name.into_boxed_str()),
            (1080.0, 760.0),
            ui::State::default,
            ui::view,
        )
    };
    let app = rune::App::new(spec)
        .on_ime(|s, ime, tx| {
            sidekick_browser::ime(s, ime, tx) || sidekick_terminal::ime(s, ime, tx)
        })
        .on_quit(|s, tx| {
            cards::annotation::cancel_all(s);
            sidekick_terminal::shutdown(s, tx);
        })
        .chrome(rune::Chrome {
            full_size_content: true,
            traffic_lights: Some((15.0, 15.0)),
            drag_regions: true,
        })
        .on_close_request(|state, _| {
            if ui::may_close(state) {
                rune::CloseResponse::Close
            } else {
                rune::CloseResponse::Defer
            }
        })
        .on_quit_request(|state, _| {
            if ui::may_quit(state) {
                rune::QuitResponse::Quit
            } else {
                rune::QuitResponse::Defer
            }
        });
    let live = !rune::is_headless()
        && !std::env::args().any(|a| a == "--scene" || a.starts_with("--scene="));
    let app = presentation_probe::attach(app);
    #[cfg(target_os = "macos")]
    let app = {
        use opencode_inbox::macos_status as native;
        // Launch Services' open -g doesn't disable Rune's own activation.
        match launch {
            Launch::Normal => native::attach(app, false),
            Launch::Hidden => native::attach(app.windowless().open_inactive(), true)
                .on_reopen(|_, _, _| native::background_reopen()),
            Launch::Visible => native::attach(native::restore_behind_owner(app), true)
                .on_reopen(|_, _, _| native::background_reopen()),
            Launch::Covered => native::covered_fixture(app),
        }
    };
    if cfg!(target_os = "macos") && live {
        // Keep Rune's window available to the in-process status item's handle.
        app.keep_running().run();
    } else {
        app.run();
    }
}
