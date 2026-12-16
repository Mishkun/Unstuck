//! Purely presentational: never use a display label to address a session.
use std::sync::LazyLock;

static LOCAL: LazyLock<String> = LazyLock::new(|| {
    // The local source is never inferred from an arbitrary peer or session title.
    match std::env::var("UNSTUCK_LOCAL_HOST_LABEL").as_deref() {
        Ok("Home") => "Home · local".into(),
        Ok("Work") => "Work · local".into(),
        _ => "Local".into(),
    }
});

pub(crate) fn reader_label(id: &str, display: &str) -> String {
    let source = label(id);
    match source.as_str() {
        "Local" | "Home · local" | "Work · local" | "Home" | "Work" | "Unknown" => source,
        _ if !display.is_empty() => display.to_owned(),
        _ => source,
    }
}

pub(crate) fn label(id: &str) -> String {
    let Ok([source, kind, raw]) = serde_json::from_str::<[String; 3]>(id) else {
        return "Unknown".into();
    };
    if kind != "session" || raw.is_empty() {
        return "Unknown".into();
    }
    match source.as_str() {
        "local" => LOCAL.clone(),
        "ssh:home" => "Home".into(),
        "ssh:work" => "Work".into(),
        other => other
            .strip_prefix("ssh:")
            .filter(|h| !h.is_empty())
            .unwrap_or("Unknown")
            .replace(char::is_control, " "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_host_labels_survive_offline_and_identical_titles() {
        let mac = r#"["local","session","ses_same"]"#;
        let home = r#"["ssh:home","session","ses_same"]"#;
        let work = r#"["ssh:work","session","ses_same"]"#;
        assert!(reader_label(mac, "Home").to_lowercase().contains("local"));
        assert_eq!(reader_label(home, "Work"), "Home");
        assert_eq!(reader_label(work, "Home"), "Work");
        assert_eq!(
            reader_label(r#"["unknown","session","ses_same"]"#, "Home"),
            "Unknown"
        );
        assert_eq!(reader_label("ses_same", "Work"), "Unknown");
        assert_eq!(label(r#"["ssh:build","session","ses_same"]"#), "build");
    }
}
