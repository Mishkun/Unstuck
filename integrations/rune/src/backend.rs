//! Child-process JSON-lines transport. No pipe IO runs on the UI thread, no request retries.
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};

#[derive(Debug)]
pub struct Response {
    pub id: u64,
    pub partial: bool,
    pub result: Option<Value>,
    pub error: Option<String>,
    pub error_detail: Option<Value>,
}

type Pending = Arc<Mutex<BTreeSet<u64>>>;
type Wake = Arc<Mutex<Option<rune::Waker>>>;

pub struct Backend {
    next: AtomicU64,
    requests: Option<mpsc::Sender<(u64, Value)>>,
    responses: mpsc::Receiver<Response>,
    waker: Wake,
    invalidated: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

fn wake(waker: &Wake) {
    if let Some(w) = waker.lock().unwrap().as_ref() {
        w();
    }
}

fn failed(id: u64, message: impl Into<String>) -> Response {
    let message = message.into();
    Response {
        id,
        partial: false,
        result: None,
        error: Some(message.clone()),
        error_detail: Some(json!({
            "code": "transport_error", "message": message,
            "outcome": "unknown", "retryable": false
        })),
    }
}

fn not_started(id: u64, message: impl Into<String>) -> Response {
    let mut response = failed(id, message);
    response.error_detail.as_mut().unwrap()["outcome"] = json!("not_started");
    response
}

fn decode_response(value: Value) -> Result<Response, String> {
    let id = value["id"]
        .as_str()
        .and_then(|v| v.parse().ok())
        .ok_or("Bridge response requires a decimal-string id")?;
    match value["ok"].as_bool() {
        Some(true) => Ok(Response {
            id,
            partial: value["partial"].as_bool().unwrap_or(false),
            result: Some(
                value
                    .get("result")
                    .ok_or("Bridge success requires result")?
                    .clone(),
            ),
            error: None,
            error_detail: None,
        }),
        Some(false) => Ok(Response {
            id,
            partial: false,
            result: None,
            error: Some(
                value["error"]["message"]
                    .as_str()
                    .unwrap_or("Bridge request failed")
                    .to_owned(),
            ),
            error_detail: Some(value["error"].clone()),
        }),
        None => Err("Bridge response requires boolean ok".into()),
    }
}

// Notifications have no request ID or payload and never touch pending RPCs.
fn decode_line(line: &str) -> Result<Option<Response>, String> {
    let value: Value = serde_json::from_str(line).map_err(|_| "Invalid bridge JSON")?;
    if let Some(event) = value.get("event") {
        if event == "changed" && value.as_object().is_some_and(|object| object.len() == 1) {
            return Ok(None);
        }
        return Err("Invalid bridge notification".into());
    }
    decode_response(value).map(Some)
}

fn invalidate(invalidated: &AtomicBool, waker: &Wake) {
    if !invalidated.swap(true, Ordering::AcqRel) {
        wake(waker);
    }
}

fn fail_pending(
    pending: &Pending,
    responses: &mpsc::Sender<Response>,
    waker: &Wake,
    message: &str,
) {
    let ids = std::mem::take(&mut *pending.lock().unwrap());
    for id in ids {
        let _ = responses.send(failed(id, message));
    }
    wake(waker);
}

impl Backend {
    #[cfg(test)]
    pub(crate) fn test_notification(&self, line: &str) {
        assert!(decode_line(line).unwrap().is_none());
        invalidate(&self.invalidated, &self.waker);
    }

    #[cfg(test)]
    pub(crate) fn test_channels() -> (Self, mpsc::Receiver<(u64, Value)>, mpsc::Sender<Response>) {
        let (send_request, requests) = mpsc::channel();
        let (responses, receive_response) = mpsc::channel();
        (
            Self {
                next: AtomicU64::new(1),
                requests: Some(send_request),
                responses: receive_response,
                waker: Arc::default(),
                invalidated: Arc::default(),
                child: Arc::default(),
                worker: None,
            },
            requests,
            responses,
        )
    }

    pub fn start() -> Result<Self, String> {
        let checkout = std::env::var_os("ASYNC_INBOX_CHECKOUT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
        let bun = std::env::var_os("ASYNC_INBOX_BUN").map(PathBuf::from)
            .ok_or("ASYNC_INBOX_BUN must name an absolute Bun executable; use the packaged launcher or dev.sh")?;
        if !bun.is_absolute() {
            return Err("ASYNC_INBOX_BUN must be absolute".into());
        }
        let checkout = checkout
            .canonicalize()
            .map_err(|e| format!("Checkout: {e}"))?;
        let bridge = checkout.join("integrations/rune/bridge.ts");
        if !bridge.is_file() {
            return Err(format!("Missing bridge: {}", bridge.display()));
        }
        let project_root = std::env::var_os("INBOX_PROJECT_ROOT")
            .map(PathBuf::from)
            .ok_or(
                "INBOX_PROJECT_ROOT must point to Agent Home; use dev.sh or the packaged launcher",
            )?
            .canonicalize()
            .map_err(|e| format!("Agent Home: {e}"))?;
        let (send_request, requests) = mpsc::channel::<(u64, Value)>();
        let (responses, receive_response) = mpsc::channel();
        let waker: Wake = Arc::default();
        let invalidated = Arc::new(AtomicBool::new(false));
        let child: Arc<Mutex<Option<Child>>> = Arc::default();
        let mut backend = Self {
            next: AtomicU64::new(1),
            requests: Some(send_request),
            responses: receive_response,
            waker: waker.clone(),
            invalidated: invalidated.clone(),
            child: child.clone(),
            worker: None,
        };
        // Spawn and version validation also run off the UI thread.
        backend.worker = Some(std::thread::spawn(move || {
            let version = Command::new(&bun).arg("--version").output();
            if !matches!(version, Ok(ref out) if out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "1.3.6")
            {
                for (id, _) in requests {
                    let _ = responses.send(not_started(id, "Pinned Bun 1.3.6 is unavailable"));
                    wake(&waker);
                }
                return;
            }
            let spawned = Command::new(bun)
                .arg("run")
                .arg(bridge)
                .current_dir(project_root)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn();
            let mut process = match spawned {
                Ok(process) => process,
                Err(error) => {
                    for (id, _) in requests {
                        let _ = responses
                            .send(not_started(id, format!("Bridge could not start: {error}")));
                        wake(&waker);
                    }
                    return;
                }
            };
            let mut stdin = process.stdin.take().unwrap();
            let stdout = process.stdout.take().unwrap();
            *child.lock().unwrap() = Some(process);
            let pending: Pending = Arc::default();
            let alive = Arc::new(AtomicBool::new(true));
            let read_alive = alive.clone();
            let (read_pending, read_responses, read_waker) =
                (pending.clone(), responses.clone(), waker.clone());
            std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    match line
                        .map_err(|e| e.to_string())
                        .and_then(|line| decode_line(&line))
                    {
                        Ok(None) => invalidate(&invalidated, &read_waker),
                        Ok(Some(response)) => {
                            let expected = {
                                let mut pending = read_pending.lock().unwrap();
                                if response.partial {
                                    pending.contains(&response.id)
                                } else {
                                    pending.remove(&response.id)
                                }
                            };
                            if expected {
                                let _ = read_responses.send(response);
                                wake(&read_waker);
                            }
                        }
                        Err(_) => {
                            read_alive.store(false, Ordering::SeqCst);
                            fail_pending(
                                &read_pending,
                                &read_responses,
                                &read_waker,
                                "Invalid bridge response; outcome unknown",
                            );
                            return;
                        }
                    }
                }
                read_alive.store(false, Ordering::SeqCst);
                fail_pending(
                    &read_pending,
                    &read_responses,
                    &read_waker,
                    "Bridge disconnected; outcome unknown",
                );
            });
            let mut last_snapshot = None;
            loop {
                let (id, request) = match requests.recv_timeout(Duration::from_secs(10)) {
                    Ok(request) => request,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        wake(&waker);
                        continue;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                {
                    let mut waiting = pending.lock().unwrap();
                    if !alive.load(Ordering::SeqCst) {
                        let _ = responses
                            .send(not_started(id, "Bridge disconnected; request not started"));
                        wake(&waker);
                        continue;
                    }
                    // The UI can replace an expired read. Track only the latest
                    // progressive snapshot, even if an old one never replies.
                    if request["method"] == "snapshot.progressive"
                        && let Some(previous) = last_snapshot.replace(id)
                    {
                        waiting.remove(&previous);
                    }
                    waiting.insert(id);
                }
                if writeln!(stdin, "{request}")
                    .and_then(|_| stdin.flush())
                    .is_err()
                {
                    alive.store(false, Ordering::SeqCst);
                    fail_pending(
                        &pending,
                        &responses,
                        &waker,
                        "Bridge write failed; outcome unknown",
                    );
                }
            }
            // EOF lets the bridge close its owned annotations and other child resources.
            drop(stdin);
        }));
        Ok(backend)
    }

    pub fn set_waker(&self, waker: rune::Waker) {
        *self.waker.lock().unwrap() = Some(waker);
        wake(&self.waker);
    }

    pub fn request(&self, method: &str, params: Value) -> Result<u64, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.requests
            .as_ref()
            .ok_or("Bridge is shutting down")?
            .send((
                id,
                json!({"id": id.to_string(), "method": method, "params": params}),
            ))
            .map_err(|_| "Bridge worker stopped; request not started".to_owned())?;
        Ok(id)
    }

    pub fn drain(&self) -> Vec<Response> {
        self.responses.try_iter().collect()
    }

    /// Consume one coalesced read-only invalidation, independently of RPC results.
    pub fn take_invalidated(&self) -> bool {
        self.invalidated.swap(false, Ordering::AcqRel)
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.requests.take();
        // Give the writer a chance to close stdin. Never wait indefinitely for a stuck pipe.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            let finished = self
                .worker
                .as_ref()
                .is_none_or(|worker| worker.is_finished());
            let exited = self
                .child
                .lock()
                .unwrap()
                .as_mut()
                .is_some_and(|process| matches!(process.try_wait(), Ok(Some(_))));
            if finished && (exited || self.child.lock().unwrap().is_none()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if let Some(process) = self.child.lock().unwrap().as_mut() {
            if !matches!(process.try_wait(), Ok(Some(_))) {
                let _ = Command::new("/bin/kill")
                    .arg("-TERM")
                    .arg(process.id().to_string())
                    .status();
                let deadline = std::time::Instant::now() + Duration::from_secs(1);
                while std::time::Instant::now() < deadline {
                    if matches!(process.try_wait(), Ok(Some(_))) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                if !matches!(process.try_wait(), Ok(Some(_))) {
                    let _ = process.kill();
                }
            }
            let _ = process.wait();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // A slow spawn may complete after the first deadline; reap that child too.
        if let Some(process) = self.child.lock().unwrap().as_mut() {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while std::time::Instant::now() < deadline {
                if matches!(process.try_wait(), Ok(Some(_))) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            if !matches!(process.try_wait(), Ok(Some(_))) {
                let _ = Command::new("/bin/kill")
                    .arg("-TERM")
                    .arg(process.id().to_string())
                    .status();
                std::thread::sleep(Duration::from_millis(100));
                if !matches!(process.try_wait(), Ok(Some(_))) {
                    let _ = process.kill();
                }
            }
            let _ = process.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(line: &str) -> Result<Response, String> {
        decode_line(line)?.ok_or("Expected RPC response".into())
    }

    #[test]
    fn notification_is_distinct_from_rpc_and_rejects_mixed_envelopes() {
        assert!(decode_line(r#"{"event":"changed"}"#).unwrap().is_none());
        for line in [
            r#"{"event":"changed","id":"7","ok":true,"result":{}}"#,
            r#"{"event":"changed","payload":"private"}"#,
            r#"{"event":"other"}"#,
            r#"{"event":null}"#,
            r#"{}"#,
        ] {
            assert!(decode_line(line).is_err());
        }
        let response = decode_line(r#"{"id":"7","ok":true,"partial":true,"result":{}}"#)
            .unwrap()
            .unwrap();
        assert_eq!(response.id, 7);
        assert!(response.partial);
    }

    #[test]
    fn invalidation_coalesces_wakes_and_consumes_independently_of_rpc() {
        let (_, responses) = mpsc::channel();
        let backend = Backend {
            next: AtomicU64::new(1),
            requests: None,
            responses,
            waker: Arc::default(),
            invalidated: Arc::default(),
            child: Arc::default(),
            worker: None,
        };
        let wakes = Arc::new(AtomicU64::new(0));
        let count = wakes.clone();
        backend.set_waker(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));
        let initial = wakes.load(Ordering::SeqCst);
        assert!(!backend.take_invalidated());
        for _ in 0..100 {
            invalidate(&backend.invalidated, &backend.waker);
        }
        assert_eq!(wakes.load(Ordering::SeqCst), initial + 1);
        assert!(backend.drain().is_empty());
        assert!(backend.take_invalidated());
        assert!(!backend.take_invalidated());
        invalidate(&backend.invalidated, &backend.waker);
        assert_eq!(wakes.load(Ordering::SeqCst), initial + 2);
        assert!(backend.take_invalidated());
    }

    #[test]
    fn dropping_backend_delivers_eof_and_reaps_clean_child() {
        let mut process = Command::new("/bin/sh")
            .args(["-c", "cat >/dev/null; exit 37"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = process.stdin.take().unwrap();
        let child = Arc::new(Mutex::new(Some(process)));
        let (send, receive) = mpsc::channel();
        let (_, responses) = mpsc::channel();
        let backend = Backend {
            next: AtomicU64::new(1),
            requests: Some(send),
            responses,
            waker: Arc::default(),
            invalidated: Arc::default(),
            child: child.clone(),
            worker: Some(std::thread::spawn(move || {
                for _ in receive {}
                drop(stdin);
            })),
        };
        drop(backend);
        assert_eq!(
            child
                .lock()
                .unwrap()
                .as_mut()
                .unwrap()
                .try_wait()
                .unwrap()
                .unwrap()
                .code(),
            Some(37)
        );
    }

    #[test]
    fn preserves_mutation_outcome_and_never_invents_success() {
        let response = decode(r#"{"id":"7","ok":false,"error":{"code":"timeout","message":"Timed out","outcome":"unknown","retryable":false}}"#).unwrap();
        assert_eq!(response.id, 7);
        assert!(response.result.is_none());
        assert_eq!(response.error_detail.unwrap()["outcome"], "unknown");
        assert!(decode(r#"{"id":"7","result":{}}"#).is_err());
    }

    #[test]
    fn accepts_success_and_rejects_non_string_ids() {
        assert_eq!(
            decode(r#"{"id":"4","ok":true,"result":{"count":2}}"#)
                .unwrap()
                .result
                .unwrap()["count"],
            2
        );
        assert!(decode(r#"{"id":4,"ok":true,"result":{}}"#).is_err());
        assert!(decode(r#"{"id":"4","ok":true}"#).is_err());
    }

    #[test]
    fn pending_disconnect_is_unknown_but_unstarted_request_is_not() {
        let pending: Pending = Arc::default();
        pending.lock().unwrap().extend([1, 2]);
        let (send, receive) = mpsc::channel();
        let waker: Wake = Arc::default();
        fail_pending(&pending, &send, &waker, "Disconnected");
        let responses: Vec<_> = receive.try_iter().collect();
        assert_eq!(responses.len(), 2);
        assert!(pending.lock().unwrap().is_empty());
        for response in responses {
            assert_eq!(response.error_detail.unwrap()["outcome"], "unknown");
        }
        assert_eq!(
            not_started(3, "Missing Bun").error_detail.unwrap()["outcome"],
            "not_started"
        );
    }
}
