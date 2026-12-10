use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::Once,
};

use rune::text::{advance, family_coverage};
use rune_knobs::Knobs;
use serde::Deserialize;

use super::surface;

const DEFAULT_FAMILY: &str = "Menlo";
const DEFAULT_SIZE: f32 = 18.;
const CONFIG_FILE: &str = "opencode/async-inbox-terminal.json";
static CONFIG_WARNING: Once = Once::new();

#[derive(Default, Deserialize)]
pub(super) struct Settings {
    family: Option<String>,
    size: Option<f32>,
    #[serde(default)]
    features: Vec<String>,
}

impl Settings {
    pub(super) fn load() -> Self {
        let config = env::var_os("XDG_CONFIG_HOME")
            .filter(|root| !root.is_empty())
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
        let Some(root) = config else {
            return Self::default();
        };
        let settings = match Self::read(&root.join(CONFIG_FILE)) {
            Ok(settings) => settings,
            Err(error) => {
                warn(format_args!("ignoring config: {error}; using defaults"));
                return Self::default();
            }
        };
        // The pinned surface sets these features internally and exposes no override.
        if settings
            .features
            .iter()
            .any(|feature| !matches!(feature.as_str(), "-calt" | "-liga"))
        {
            warn(format_args!(
                "unsupported feature setting; the renderer keeps -calt and -liga"
            ));
        }
        settings
    }

    fn read(path: &Path) -> Result<Self, String> {
        let json = match fs::read(path) {
            Ok(json) => json,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error.to_string()),
        };
        // Serde's struct deserializer also accepts JSON arrays.
        if json.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
            return Err("expected a JSON object".into());
        }
        serde_json::from_slice(&json).map_err(|error| {
            format!(
                "invalid JSON or setting at line {}, column {}",
                error.line(),
                error.column()
            )
        })
    }

    fn size(&self) -> f32 {
        self.size
            .filter(|size| size.is_finite() && *size > 0.)
            .unwrap_or(DEFAULT_SIZE)
    }
}

fn warn(message: std::fmt::Arguments<'_>) {
    CONFIG_WARNING
        .call_once(|| eprintln!("Inbox: terminal font config ({CONFIG_FILE}): {message}"));
}

fn select_family(configured: Option<&str>, available: impl Fn(&str) -> bool) -> &str {
    configured
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .filter(|name| available(name))
        .unwrap_or(DEFAULT_FAMILY)
}

#[cfg(test)]
pub(super) fn default_family() -> &'static str {
    select_family(None, available)
}

fn available(name: &str) -> bool {
    family_coverage(name, &['M']) == Some(1)
}

pub(super) struct Metrics {
    pub(super) family: String,
    pub(super) size: f32,
    pub(super) ascii: f32,
    pub(super) cell_2x: f32,
    pub(super) cyrillic: f32,
    pub(super) cjk: f32,
    pub(super) emoji: f32,
}

pub(super) fn prepare(knobs: &mut Knobs, settings: Settings) -> Metrics {
    let family = select_family(settings.family.as_deref(), available);
    surface::set_custom_font(family);
    knobs.set(&surface::TERM_SIZE, settings.size());

    // Setup lends Rune's window text system before live font loading becomes
    // asynchronous. Warm the regular and bold faces and the wide fallbacks
    // before the terminal grid caches its pitch from the selected face's M.
    let (choice, style) = surface::grid::terminal_font_style(knobs);
    let bold = rune::TextStyle {
        weight: 700.,
        ..style
    };
    advance("M", bold);
    advance("Ж", bold);
    let (ascii, cyrillic, cjk, emoji) = (
        advance("MMMMMMMMMM", style) / 10.,
        advance("Ж", style),
        advance("漢", style),
        advance("🚀", style),
    );
    Metrics {
        family: family.to_owned(),
        size: style.size,
        ascii,
        cell_2x: surface::grid::cell_metrics_at(choice, style, 2.).0,
        cyrillic,
        cjk,
        emoji,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_menlo_unless_a_configured_font_is_available() {
        let available = |name: &str| ["Monaco", "Iosevka Term", "Menlo"].contains(&name);
        assert_eq!(select_family(Some(" Monaco "), available), "Monaco");
        assert_eq!(select_family(Some("Iosevka Term"), available), "Iosevka Term");
        assert_eq!(select_family(Some("Missing Font"), available), DEFAULT_FAMILY);
        assert_eq!(select_family(None, available), DEFAULT_FAMILY);
    }

    #[test]
    fn terminal_surface_bounds_configured_size() {
        for (requested, expected) in [(0., 18.), (4., 11.), (14.5, 14.5), (500., 18.)] {
            let settings = Settings {
                size: Some(requested),
                ..Settings::default()
            };
            let mut knobs = Knobs::default();
            knobs.set(&surface::TERM_SIZE, settings.size());
            assert_eq!(surface::grid::terminal_font_style(&knobs).1.size, expected);
        }
    }
}
