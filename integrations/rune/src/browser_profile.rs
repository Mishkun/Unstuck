//! Discover the pinned engine's active profile without opening another IPC connection.
use std::{
    fs::{self, File, TryLockError},
    io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::{
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const COOKIE_KEY_MARKER: &str = "opencode-cookie-key";

pub struct Profile {
    root: PathBuf,
    socket: Option<PathBuf>,
    peer: Option<(RawFd, u32)>,
    next_check: Option<Instant>,
    temporary: bool,
}

impl Profile {
    pub fn new(root: PathBuf) -> Self {
        // Tighten an existing marker before the engine starts. A first run
        // creates its marker before reporting Ready, so check again then.
        let _ = protect_cookie_key_marker(&root);
        Self {
            root,
            socket: None,
            peer: None,
            next_check: None,
            temporary: false,
        }
    }

    pub fn is_temporary(&self) -> bool {
        self.temporary
    }

    pub fn poll(
        &mut self,
        connected: bool,
        ready: bool,
        socket_path: impl FnOnce() -> Option<PathBuf>,
    ) -> bool {
        let previous = self.temporary;
        if !connected {
            self.socket = None;
            self.peer = None;
            self.next_check = None;
            self.temporary = false;
        } else if ready {
            let now = Instant::now();
            if self.next_check.is_some_and(|next| now < next) {
                return false;
            }
            // Normally a disconnect clears the cached peer. Refresh at a
            // low rate in case a rapid reconnect was folded into one UI poll.
            self.next_check = Some(now + Duration::from_secs(1));
            if self.socket.is_none() {
                let _ = protect_cookie_key_marker(&self.root);
                self.socket = socket_path();
            }
            let peer = self
                .socket
                .as_deref()
                .and_then(|socket| engine_peer(socket, self.peer));
            if self.peer != peer {
                self.peer = peer;
                let _ = protect_cookie_key_marker(&self.root);
                self.temporary = peer.is_some_and(|(_, pid)| temporary_profile(&self.root, pid));
            }
        }
        self.temporary != previous
    }
}

fn open_profile_file(path: &Path) -> io::Result<File> {
    // Darwin exposes /var and /tmp as aliases; avoid following even those
    // symlinks by spelling their system locations directly.
    let path = if path.starts_with("/var") || path.starts_with("/tmp") {
        Path::new("/private").join(path.strip_prefix("/").unwrap())
    } else {
        path.to_path_buf()
    };
    File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(path)
}

fn protect_cookie_key_marker(root: &Path) -> io::Result<()> {
    let file = open_profile_file(&root.join(COOKIE_KEY_MARKER))?;
    let metadata = file.metadata()?;
    // SAFETY: geteuid has no arguments or preconditions.
    let uid = unsafe { libc::geteuid() };
    if metadata.is_file()
        && metadata.nlink() == 1
        && metadata.uid() == uid
        && metadata.mode() & 0o7777 != 0o600
    {
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn temporary_profile(root: &Path, pid: u32) -> bool {
    let Some(name) = root.file_name() else {
        return false;
    };
    let mut sibling = name.to_os_string();
    sibling.push("-throwaway");
    let lock = root
        .with_file_name(sibling)
        .join(format!("pid-{pid}"))
        .join("engine.lock");
    // Require the engine's lock too: a crash can leave a directory behind
    // and the kernel can eventually reuse that PID.
    open_profile_file(&lock).is_ok_and(|file| {
        file.metadata().is_ok_and(|m| m.is_file())
            && matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock))
    })
}

fn engine_peer(socket: &Path, cached: Option<(RawFd, u32)>) -> Option<(RawFd, u32)> {
    if let Some((fd, _)) = cached
        && let Some(pid) = peer_pid(fd, socket)
    {
        return Some((fd, pid));
    }
    fs::read_dir("/dev/fd").ok()?.flatten().find_map(|entry| {
        let fd = entry.file_name().to_str()?.parse().ok()?;
        Some((fd, peer_pid(fd, socket)?))
    })
}

fn peer_pid(fd: RawFd, socket: &Path) -> Option<u32> {
    // SAFETY: fcntl duplicates an open descriptor or returns an error. Hold
    // the duplicate only during inspection; never connect to the engine here.
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if copy < 0 {
        return None;
    }
    // SAFETY: we uniquely own the newly allocated descriptor.
    let stream = UnixStream::from(unsafe { OwnedFd::from_raw_fd(copy) });
    if stream.peer_addr().ok()?.as_pathname()? != socket {
        return None;
    }
    let mut pid: libc::pid_t = 0;
    let mut len = size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: the live descriptor and initialized, correctly sized outputs
    // remain valid for the duration of this syscall.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&mut pid as *mut libc::pid_t).cast(),
            &mut len,
        )
    };
    (result == 0 && len as usize == size_of::<libc::pid_t>() && pid > 0).then_some(pid as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{fs::symlink, net::UnixListener};

    fn marker(path: &Path) {
        fs::write(path, b"fixture").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().mode() & 0o777
    }

    #[test]
    fn marker_hardening_uses_only_the_owned_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("profile");
        fs::create_dir(&root).unwrap();
        let path = root.join(COOKIE_KEY_MARKER);
        marker(&path);
        protect_cookie_key_marker(&root).unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(fs::read(&path).unwrap(), b"fixture");
    }

    #[test]
    fn marker_hardening_refuses_links_including_parent_directory() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("other");
        fs::create_dir(&other).unwrap();
        let target = other.join(COOKIE_KEY_MARKER);
        marker(&target);

        let root = dir.path().join("profile");
        symlink(&other, &root).unwrap();
        assert!(protect_cookie_key_marker(&root).is_err());
        fs::remove_file(&root).unwrap();
        fs::create_dir(&root).unwrap();

        let path = root.join(COOKIE_KEY_MARKER);
        symlink(&target, &path).unwrap();
        assert!(protect_cookie_key_marker(&root).is_err());
        fs::remove_file(&path).unwrap();
        fs::hard_link(&target, &path).unwrap();
        protect_cookie_key_marker(&root).unwrap();
        assert_eq!(mode(&target), 0o644);
    }

    #[test]
    fn notice_requires_the_connected_peer_and_its_active_throwaway_lock() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("profile");
        let scratch = root.with_file_name("profile-throwaway");
        let unrelated = scratch.join("pid-4294967295");
        let matching = scratch.join(format!("pid-{}", std::process::id()));
        fs::create_dir_all(&unrelated).unwrap();
        fs::create_dir(&matching).unwrap();
        let stale_lock = File::create(unrelated.join("engine.lock")).unwrap();
        stale_lock.lock().unwrap();
        let current_lock = File::create(matching.join("engine.lock")).unwrap();

        let socket = dir.path().join("engine.sock");
        let _listener = UnixListener::bind(&socket).unwrap();
        let client = UnixStream::connect(&socket).unwrap();
        assert_eq!(
            engine_peer(&socket, None),
            Some((client.as_raw_fd(), std::process::id())),
        );
        let mut profile = Profile::new(root.clone());
        fs::create_dir(&root).unwrap();
        let path = root.join(COOKIE_KEY_MARKER);
        marker(&path);

        assert!(!profile.poll(true, true, || Some(socket.clone())));
        assert!(!profile.is_temporary());
        assert_eq!(mode(&path), 0o600);
        assert!(!profile.poll(false, false, || None));

        current_lock.lock().unwrap();
        assert!(!profile.poll(true, false, || None));
        assert!(profile.poll(true, true, || Some(socket)));
        assert!(profile.is_temporary());
        assert!(profile.poll(false, false, || None));
        assert!(!profile.is_temporary());
    }
}
