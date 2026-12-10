//! Display-only identity: routing IDs remain untouched.
use super::*;

pub(super) struct Identity {
    source: String,
    session: String,
    pub host: String,
    pub name: String,
}

impl Identity {
    pub fn from_row(r: &Value) -> Self {
        let raw = field(r, "sessionID");
        // Federation uses JSON.stringify([host, "session", rawID]) for both
        // messages and native forms. Labels can change without changing IDs.
        let qualified = serde_json::from_str::<[String; 3]>(raw)
            .ok()
            .filter(|v| v[1] == "session");
        let (source, session, host, name) = match qualified {
            Some([source, _, session]) => {
                let (host, name) = title_parts(r);
                (source, session, host, name)
            }
            None => {
                let host = field(r, "host");
                let source = match field(r, "sourceID") {
                    "" if host.is_empty() || host == "local" => "local",
                    "" => "",
                    source => source,
                };
                (source.into(), raw.into(), host, field(r, "title"))
            }
        };
        let name = name.replace(char::is_control, " ");
        let name = name.trim();
        Self {
            host: if host.is_empty() {
                if source.is_empty() {
                    "Unknown host".into()
                } else {
                    source.clone()
                }
            } else {
                host.replace(char::is_control, " ")
            },
            source,
            session,
            name: if name.is_empty() {
                "Untitled session".into()
            } else {
                name.into()
            },
        }
    }

    pub fn session_description(&self) -> String {
        if self.session.is_empty() {
            format!("Session: {}", self.name)
        } else {
            format!("Session: {} · {}", self.name, self.session)
        }
    }

    pub fn host_description(&self) -> String {
        let (kind, _) = self.source_mark();
        if self.source.is_empty() || self.source == self.host {
            format!("{kind} host: {}", self.host)
        } else {
            format!("{kind} host: {} · {}", self.host, self.source)
        }
    }

    fn source_mark(&self) -> (&'static str, &'static str) {
        match self.source.as_str() {
            "local" => ("Local", "M2 2.5h10v7H2ZM5 12h4M7 9.5V12"),
            id if id.strip_prefix("ssh:").is_some_and(|host| !host.is_empty()) => (
                "Remote",
                "M2 2.5h10v3.5H2ZM2 8h10v3.5H2ZM4 4.25h.2M4 9.75h.2",
            ),
            _ => ("Other", "M7 1.5 12.5 7 7 12.5 1.5 7ZM7 7h.2"),
        }
    }
}

// Explicit, version-independent hash; never DefaultHasher, names, or row IDs.
fn identity_seed(value: &str) -> u32 {
    // Shared with Rex: FNV-1a 32 over raw SID / canonical host ID UTF-8 bytes.
    value.as_bytes().iter().fold(0x811c9dc5u32, |hash, byte| {
        (hash ^ u32::from(*byte)).wrapping_mul(0x01000193)
    })
}

fn icon(description: String) -> El {
    el().size(14., 14.)
        .min_w(14.)
        .role("img")
        .label(&description)
        .help(description)
}

pub(super) fn source_icon(identity: &Identity) -> El {
    let (_, path) = identity.source_mark();
    let mut glyph = icon(identity.host_description()).shape(Shape::new().stroke_svg(
        path,
        1.25,
        rune::LineCap::Round,
        paint(MUTED),
    ));
    // Keep the category silhouette. Indicator positions distinguish individual
    // hosts even when two remote machines have the same display label.
    let seed = identity_seed(&identity.source);
    for (index, y) in [4.25, 9.75].into_iter().enumerate() {
        let x = 5. + ((seed >> (index * 4)) & 3) as f32 * 1.15;
        if identity.source != "local" || index == 0 {
            glyph = glyph.child(el().absolute(x, y - 0.6).size(1.3, 1.3).fill(paint(MUTED)));
        }
    }
    glyph
}

pub(super) fn session_icon(identity: &Identity, leading: bool) -> El {
    let bits = identity_seed(&identity.session);
    // Keep the five pixels crisp at 1× and 2×. The surrounding slot matches
    // the host glyph; the smaller filled mark has comparable optical weight.
    let cell = 2.;
    let mut mark = el()
        .size(10., 10.)
        .fill(paint(g::NEUTRAL_BADGE))
        .clip_rounded(cell);
    // Mirrored 5×5 identicon. Geometry conveys identity independently of color.
    for y in 0..5 {
        for x in 0..5 {
            let bit = y * 3 + x.min(4 - x);
            if bits & (1 << bit) != 0 || (x == 2 && y == 2) {
                mark = mark.child(
                    el().absolute(x as f32 * cell, y as f32 * cell)
                        .size(cell, cell)
                        .fill(paint(MUTED)),
                );
            }
        }
    }
    let slot = icon(identity.session_description());
    if leading {
        slot.center_y().child(mark.key("leading-session-mark"))
    } else {
        slot.center().child(mark)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn ax_node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
        if tree["key"] == key {
            return Some(tree);
        }
        tree["children"]
            .as_array()?
            .iter()
            .find_map(|child| ax_node(child, key))
    }

    #[test]
    fn identity_uses_underlying_session_and_durable_source() {
        let a = Identity::from_row(
            &json!({"sessionID":r#"["local","session","ses_1"]"#,"title":"[Laptop] Before"}),
        );
        let b = Identity::from_row(&json!({
            "sessionID":r#"["ssh:server","session","ses_1"]"#,
            "sourceID":"local",
            "title":"[Server] [Draft] After\nrenaming",
        }));
        assert_eq!(a.session, "ses_1");
        assert_eq!(a.session, b.session);
        assert_eq!(
            (&*a.source, &*a.host, &*a.name),
            ("local", "Laptop", "Before")
        );
        assert_eq!(
            (&*b.source, &*b.host, &*b.name),
            ("ssh:server", "Server", "[Draft] After renaming")
        );
        let plain = Identity::from_row(&json!({"sessionID":"ses_1","title":"[Draft] Renamed"}));
        assert_eq!((&*plain.source, &*plain.name), ("local", "[Draft] Renamed"));
        assert_eq!(a.session, plain.session);
        let other = Identity::from_row(
            &json!({"sessionID":r#"["test","thread","ses_1"]"#,"sourceID":"test"}),
        );
        assert_eq!(other.session, r#"["test","thread","ses_1"]"#);
        assert_eq!(other.host_description(), "Other host: test");
    }

    #[test]
    fn identity_seeds_match_rex_utf8_fnv1a() {
        assert_eq!(identity_seed("hello"), 0x4f9f2cab);
        assert_eq!(identity_seed("ses_ž🌲"), 0xae10108b);
        assert_eq!(identity_seed("ssh:računar"), 0x1503c9af);
        assert_ne!(identity_seed("ses_1"), identity_seed("ses_2"));
    }

    #[test]
    fn source_mark_varies_only_by_category() {
        let mark = |source| Identity::from_row(&json!({"sourceID": source})).source_mark();
        assert_eq!(mark("local").0, "Local");
        assert_eq!(mark("ssh:alpha"), mark("ssh:beta"));
        assert_eq!(mark("ssh:alpha").0, "Remote");
        assert_eq!(mark("test"), mark("ssh:"));
        assert_eq!(mark("test").0, "Other");
        assert_ne!(mark("local").1, mark("ssh:alpha").1);
        assert_ne!(mark("ssh:alpha").1, mark("test").1);
        assert_ne!(mark("local").1, mark("test").1);
    }

    #[test]
    fn native_form_snapshot_keeps_routing_id_but_displays_the_unwrapped_identity() {
        let session_id = r#"["ssh:example-host","session","ses_1"]"#;
        let mut state = State::default();
        state.snapshot(json!({
            "forms": [{
                "id": r#"["ssh:example-host","native","form-1"]"#,
                "sessionID": session_id,
                "sourceID": "ssh:example-host",
                "sessionTitle": "[Work Mac] Session name"
            }]
        }));
        let row = &state.rows[0];
        let identity = Identity::from_row(row);
        assert_eq!(row["sessionID"], session_id);
        assert_eq!(
            identity.session_description(),
            "Session: Session name · ses_1"
        );
        assert_eq!(
            identity.host_description(),
            "Remote host: Work Mac · ssh:example-host"
        );
    }

    #[test]
    fn native_inbox_identity_is_discoverable_and_fits_narrow_reader() {
        let name = "Long session ž 🌲 ".repeat(20).trim_end().to_owned();
        let host = "Long host ".repeat(20).trim_end().to_owned();
        let session_help = format!("Session: {name} · ses_ž🌲");
        let host_help = format!("Remote host: {host} · ssh:računar");

        for (width, compact) in [(360., true), (740., false), (1080., false)] {
            for dark in [false, true] {
                let mut state = State::default();
                fixture(&mut state);
                state.compact_reader = false;
                state.rows[0]["title"] = json!(format!("[{host}] {name}"));
                state.rows[0]["sessionID"] = json!(r#"["ssh:računar","session","ses_ž🌲"]"#);
                let mut ui = Runtime::new(
                    state,
                    view,
                    (width, 760.),
                    Env {
                        system_dark: dark,
                        scale: 1.,
                    },
                );
                ui.frame(0.);

                let tree = ui.accessibility_json();
                let row = ax_node(&tree, "row-release").unwrap();
                let row_name = row["name"].as_str().unwrap();
                assert!(row_name.contains(&session_help));
                assert!(row_name.contains(&host_help));
                for (key, help) in [
                    ("row-session-release", &session_help),
                    ("row-host-release", &host_help),
                ] {
                    let (x, y) = ui.find(key).unwrap();
                    ui.pointer_move(x, y);
                    ui.frame(0.);
                    ui.frame(2.);
                    assert_eq!(ui.help_tooltip().map(|(text, _)| text), Some(help.as_str()));
                }

                let elements = ui.elements();
                let count_text = |text| {
                    elements
                        .iter()
                        .filter(|e| e.text.as_deref() == Some(text))
                        .count()
                };
                assert_eq!(count_text(&name), usize::from(!compact));
                assert_eq!(count_text(&host), usize::from(!compact));
                if compact {
                    // The icon's help target must still let the containing row open.
                    let (x, y) = ui.find("row-session-release").unwrap();
                    ui.pointer_down(x, y);
                    ui.pointer_up(x, y);
                    ui.frame(0.3);
                }

                let elements = ui.elements();
                let element = |key| {
                    elements
                        .iter()
                        .find(|e| e.key.as_deref() == Some(key))
                        .unwrap()
                };
                let line = element("reader-identity").rect;
                let session_rect = element("reader-session-icon").rect;
                let host_rect = element("reader-source-icon").rect;
                assert_eq!(&session_rect[2..], &[14., 14.]);
                assert_eq!(&session_rect[1..], &host_rect[1..]);
                let middle = |r: [f32; 4]| r[1] + r[3] / 2.;
                let mut edge = line[0];
                for key in [
                    "reader-session-icon",
                    "reader-session-name",
                    "reader-source-icon",
                    "reader-host-name",
                ] {
                    let rect = element(key).rect;
                    assert!(
                        (middle(rect) - middle(line)).abs() <= 1.,
                        "{width}: {key} {rect:?}, line {line:?}"
                    );
                    assert!(
                        rect[0] >= edge - 1. && rect[2] > 0.,
                        "{width}: {key} {rect:?}, previous right edge {edge}"
                    );
                    edge = rect[0] + rect[2];
                    assert!(
                        edge <= line[0] + line[2] + 1.,
                        "{width}: {key} {rect:?}, line {line:?}"
                    );
                }
                for (key, full) in [("reader-session-name", &name), ("reader-host-name", &host)] {
                    assert!(element(key).text_cut, "{width}: {key} should elide");
                    assert_eq!(element(key).text.as_deref(), Some(full.as_str()));
                }

                let tree = ui.accessibility_json();
                for (key, help) in [
                    ("reader-session-icon", &session_help),
                    ("reader-source-icon", &host_help),
                ] {
                    assert_eq!(ax_node(&tree, key).unwrap()["name"], help.as_str());
                    let (x, y) = ui.find(key).unwrap();
                    ui.pointer_move(x, y);
                    ui.frame(0.);
                    ui.frame(2.);
                    assert_eq!(ui.help_tooltip().map(|(text, _)| text), Some(help.as_str()));
                }
            }
        }
    }
}
