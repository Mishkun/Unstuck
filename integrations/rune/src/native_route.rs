use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use serde::Deserialize;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
use std::path::{Path, PathBuf};

const ROUTE_FILE: &str = "ASYNC_INBOX_NATIVE_ROUTE_FILE";
const REQUIRED_MARKER: &str = "native-route-required-v1";
const MAX_CONFIG_BYTES: u64 = 16 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Route {
    files: PathBuf,
    socket: PathBuf,
    service_file: PathBuf,
    sources_file: PathBuf,
}

impl Route {
    pub(super) fn environment(&self) -> [(&'static str, &Path); 5] {
        [
            ("INBOX_PROJECT_ROOT", &self.files),
            ("AH_PILOT_FILES", &self.files),
            ("AH_PILOT_SERVICE", &self.socket),
            ("ASYNC_INBOX_SERVICE_FILE", &self.service_file),
            ("ASYNC_INBOX_SOURCES_FILE", &self.sources_file),
        ]
    }
}

pub(super) fn at_startup() -> Result<Option<Route>, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    resolve(
        &executable,
        std::env::var_os(ROUTE_FILE).as_deref().map(Path::new),
    )
}

fn resolve(executable: &Path, config: Option<&Path>) -> Result<Option<Route>, String> {
    if let Some(config) = config {
        return read_route(config).map(Some);
    }
    if super::has_app_bundle(executable) {
        let marker = executable
            .parent()
            .expect("app executable has a MacOS directory")
            .join("../Resources")
            .join(REQUIRED_MARKER);
        match std::fs::symlink_metadata(marker) {
            Ok(_) => return Err(format!("missing {ROUTE_FILE}")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("cannot check the bundle route marker: {error}")),
        }
    }
    Ok(None)
}

fn read_route(config: &Path) -> Result<Route, String> {
    let (parent, name) =
        physical_parent(config).map_err(|error| format!("{ROUTE_FILE}: {error}"))?;
    let fd = fs::openat(
        &parent,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|error| format!("cannot open {ROUTE_FILE}: {error}"))?;
    let config = std::fs::File::from(fd);
    let meta = config.metadata().map_err(|error| error.to_string())?;
    if !meta.is_file()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o7777 != 0o600
        || meta.nlink() != 1
    {
        return Err(format!(
            "{ROUTE_FILE} must be an owned regular file with mode 0600 and one link"
        ));
    }
    let mut bytes = Vec::new();
    config
        .take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(format!("{ROUTE_FILE} exceeds {MAX_CONFIG_BYTES} bytes"));
    }
    let route: Route =
        serde_json::from_slice(&bytes).map_err(|error| format!("invalid route JSON: {error}"))?;
    for (field, path, kind) in [
        ("files", route.files.as_path(), FileType::Directory),
        ("socket", route.socket.as_path(), FileType::Socket),
        (
            "serviceFile",
            route.service_file.as_path(),
            FileType::RegularFile,
        ),
        (
            "sourcesFile",
            route.sources_file.as_path(),
            FileType::RegularFile,
        ),
    ] {
        let (parent, name) = physical_parent(path).map_err(|error| format!("{field}: {error}"))?;
        let meta = fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| format!("{field}: {error}"))?;
        if FileType::from_raw_mode(meta.st_mode) != kind {
            return Err(format!("{field} must be a physical {kind:?}"));
        }
    }
    Ok(route)
}

fn physical_parent(path: &Path) -> Result<(OwnedFd, &std::ffi::OsStr), String> {
    let bytes = path.as_os_str().as_bytes();
    if !path.is_absolute()
        || bytes
            .iter()
            .any(|byte| matches!(byte, b'\0' | b'\r' | b'\n'))
        || bytes[1..]
            .split(|byte| *byte == b'/')
            .any(|part| matches!(part, b"" | b"." | b".."))
    {
        return Err("expected a canonical absolute path".into());
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut dir = fs::open("/", flags, Mode::empty()).map_err(|error| error.to_string())?;
    let mut parts = path.iter();
    parts.next(); // Root.
    let name = parts.next_back().ok_or("expected an absolute leaf path")?;
    for part in parts {
        // Resolve every directory relative to an open physical parent.
        dir = fs::openat(dir, part, flags, Mode::empty()).map_err(|error| error.to_string())?;
    }
    Ok((dir, name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{create_dir_all, set_permissions, write};
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::os::unix::net::UnixListener;

    fn profile(root: &Path) -> serde_json::Value {
        create_dir_all(root).unwrap();
        let socket = root.join("writer.sock");
        // Binding is enough for the startup check; no service or network runs.
        drop(UnixListener::bind(&socket).unwrap());
        for name in ["service.json", "sources.json"] {
            write(root.join(name), "{}").unwrap();
        }
        serde_json::json!({
            "files": root,
            "socket": socket,
            "serviceFile": root.join("service.json"),
            "sourcesFile": root.join("sources.json"),
        })
    }

    fn set_config(path: &Path, value: &serde_json::Value) {
        write(path, value.to_string()).unwrap();
        set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn one_bundle_loads_each_profile_from_the_same_pointer() {
        let temp = tempfile::tempdir_in("/private/tmp").unwrap();
        let config = temp.path().join("route.json");
        let executable = temp.path().join("Inbox.app/Contents/MacOS/opencode-inbox");
        let macos = executable.parent().unwrap();
        let resources = macos.parent().unwrap().join("Resources");
        create_dir_all(macos).unwrap();
        create_dir_all(&resources).unwrap();
        assert!(resolve(&executable, None).unwrap().is_none());
        write(resources.join(REQUIRED_MARKER), "").unwrap();
        assert!(resolve(&executable, None).unwrap_err().contains(ROUTE_FILE));
        assert!(resolve(&executable, Some(&config)).is_err());

        for name in ["projects/old-project", "fixture-workspace"] {
            let root = temp.path().join(name);
            let value = profile(&root);
            set_config(&config, &value);
            let route = resolve(&executable, Some(&config)).unwrap().unwrap();
            assert_eq!(
                route.environment(),
                [
                    ("INBOX_PROJECT_ROOT", root.as_path()),
                    ("AH_PILOT_FILES", root.as_path()),
                    ("AH_PILOT_SERVICE", root.join("writer.sock").as_path()),
                    (
                        "ASYNC_INBOX_SERVICE_FILE",
                        root.join("service.json").as_path()
                    ),
                    (
                        "ASYNC_INBOX_SOURCES_FILE",
                        root.join("sources.json").as_path()
                    ),
                ]
            );
        }
    }

    #[test]
    fn rejects_invalid_schema_and_unsafe_paths() {
        let temp = tempfile::tempdir_in("/private/tmp").unwrap();
        let root = temp.path().join("profile");
        let config = temp.path().join("route.json");
        let valid = profile(&root);
        let alias = temp.path().join("alias");
        symlink(&root, &alias).unwrap();
        symlink(root.join("sources.json"), root.join("link.json")).unwrap();
        for (field, invalid) in [
            ("extra", serde_json::json!("value")),
            ("files", serde_json::json!(alias)),
            ("files", serde_json::json!("relative")),
            ("files", serde_json::json!(format!("{}/.", root.display()))),
            ("socket", serde_json::json!(root.join("missing.sock"))),
            ("socket", serde_json::json!(root.join("service.json"))),
            ("serviceFile", serde_json::json!(alias.join("service.json"))),
            ("sourcesFile", serde_json::json!(root.join("link.json"))),
            ("sourcesFile", serde_json::json!(42)),
        ] {
            let mut value = valid.clone();
            value[field] = invalid;
            set_config(&config, &value);
            assert!(read_route(&config).is_err(), "{field}: {value}");
        }
        let mut missing = valid.clone();
        missing.as_object_mut().unwrap().remove("sourcesFile");
        set_config(&config, &missing);
        assert!(read_route(&config).is_err());
        write(
            &config,
            format!(
                r#"{{"files":"/other",{}"#,
                valid.to_string().strip_prefix('{').unwrap()
            ),
        )
        .unwrap();
        assert!(read_route(&config).is_err());
        write(&config, "export INBOX_PROJECT_ROOT=/other").unwrap();
        assert!(read_route(&config).is_err());
    }

    #[test]
    fn rejects_public_aliased_and_nonregular_config() {
        let temp = tempfile::tempdir_in("/private/tmp").unwrap();
        let root = temp.path().join("profile");
        let config = root.join("route.json");
        set_config(&config, &profile(&root));
        set_permissions(&config, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_route(&config).is_err());
        set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();

        let alias = temp.path().join("alias");
        symlink(&root, &alias).unwrap();
        assert!(read_route(&alias.join("route.json")).is_err());
        let link = temp.path().join("symlink.json");
        symlink(&config, &link).unwrap();
        assert!(read_route(&link).is_err());
        assert!(read_route(&root).is_err());

        let hard_link = temp.path().join("hard-link.json");
        std::fs::hard_link(&config, &hard_link).unwrap();
        assert!(read_route(&config).is_err());
    }
}
