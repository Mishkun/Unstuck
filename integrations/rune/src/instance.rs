//! Which app instance this process is. The installed app uses the defaults; a
//! per-task dev instance (`scripts/dev-instance`) sets its own bundle ID and
//! name, which keeps its single-instance lock and caches apart from every other
//! instance on the Mac.

pub const DEFAULT_ID: &str = "dev.opencode.async-inbox.native";
pub const DEFAULT_NAME: &str = "Async Inbox Native";

/// Bundle-style identifier: lock name and cache directory name.
pub fn id() -> String {
    pick_id(std::env::var("ASYNC_INBOX_INSTANCE_ID").ok())
}

/// Window and app title.
pub fn name() -> String {
    std::env::var("ASYNC_INBOX_APP_NAME")
        .ok()
        .filter(|n| !n.trim().is_empty() && n.len() <= 64 && !n.chars().any(char::is_control))
        .unwrap_or_else(|| DEFAULT_NAME.into())
}

fn pick_id(value: Option<String>) -> String {
    value
        .filter(|v| {
            v.starts_with(DEFAULT_ID)
                && v.len() <= 128
                && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
                && !v.contains("..")
        })
        .unwrap_or_else(|| DEFAULT_ID.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_namespaced_ids_are_accepted() {
        assert_eq!(pick_id(None), DEFAULT_ID);
        assert_eq!(pick_id(Some("dev.opencode.async-inbox.native.dev.fixture0".into())), "dev.opencode.async-inbox.native.dev.fixture0");
        for bad in ["com.other.app", "dev.opencode.async-inbox.native/../x", "dev.opencode.async-inbox.native..x", ""] {
            assert_eq!(pick_id(Some(bad.into())), DEFAULT_ID, "{bad}");
        }
    }
}
