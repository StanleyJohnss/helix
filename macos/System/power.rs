//! The user service keeps time. macOS supplies clock notifications and an optional
//! privileged wake request, which cannot start a task or carry a task payload.
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Mutex, watch};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Clone)]
pub struct Power {
    backend: Arc<Mutex<Backend>>,
    shutdown: CancellationToken,
    changes: watch::Sender<u64>,
    hold_until: watch::Sender<Option<Instant>>,
}

enum Backend {
    System(PathBuf),
    Missing,
    #[cfg(any(test, feature = "fixture"))]
    Fixture(Option<(Uuid, i64)>),
}

enum Request {
    Inspect,
    Reconcile(Uuid, i64),
    Cancel,
}

fn unavailable(reason: &str) -> Value {
    json!({"ok":false, "status":"unavailable", "error":reason})
}

fn failure(reason: &str) -> Value {
    json!({"ok":false, "status":"error", "error":reason})
}

impl Power {
    pub fn new(shutdown: CancellationToken) -> Self {
        let program = std::env::current_exe()
            .ok()
            .map(|path| path.with_file_name("helix-wake"))
            .filter(|path| path.is_file() && !path.is_symlink());
        let backend = program.map_or(Backend::Missing, Backend::System);
        Self::with_backend(shutdown, backend)
    }

    #[cfg(any(test, feature = "fixture"))]
    pub fn fixture(shutdown: CancellationToken) -> Self {
        Self::with_backend(shutdown, Backend::Fixture(None))
    }

    fn with_backend(shutdown: CancellationToken, backend: Backend) -> Self {
        let (changes, _) = watch::channel(0);
        let (hold_until, leases) = watch::channel(None);
        if let Backend::System(program) = &backend {
            tokio::spawn(observe(
                program.clone(),
                changes.clone(),
                leases,
                shutdown.clone(),
            ));
        }
        Self {
            backend: Arc::new(Mutex::new(backend)),
            shutdown,
            changes,
            hold_until,
        }
    }

    /// Observers re-read wall time after *any* change. Adjacent signals can coalesce.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    #[cfg(test)]
    pub fn signal(&self) {
        self.changes.send_modify(|count| *count += 1);
    }

    /// Prevent idle sleep only during bounded preparation. Zero releases early.
    pub fn hold(&self, seconds: u32) {
        let until = (seconds > 0)
            .then(|| Instant::now() + Duration::from_secs(u64::from(seconds.min(120))));
        self.hold_until.send_if_modified(|current| {
            if *current == until {
                return false;
            }
            *current = until;
            true
        });
    }

    pub async fn status(&self) -> Value {
        self.request(Request::Inspect).await
    }

    pub async fn reconcile(&self, id: &str, at: i64) -> Value {
        let Ok(id) = Uuid::parse_str(id) else {
            return failure("Invalid wake request identifier.");
        };
        if !(1..=253_402_300_799).contains(&at) {
            return failure("Invalid wake request date.");
        }
        self.request(Request::Reconcile(id, at)).await
    }

    pub async fn cancel(&self) -> Value {
        self.hold(0);
        self.request(Request::Cancel).await
    }

    async fn request(&self, request: Request) -> Value {
        let mut backend = self.backend.lock().await;
        if self.shutdown.is_cancelled() {
            return unavailable("Helix is stopping.");
        }
        match &mut *backend {
            Backend::Missing => {
                unavailable("The wake client is missing. Use the complete app bundle.")
            }
            #[cfg(any(test, feature = "fixture"))]
            Backend::Fixture(pending) => {
                match request {
                    Request::Reconcile(id, at) => *pending = Some((id, at)),
                    Request::Cancel => *pending = None,
                    Request::Inspect => {}
                }
                match pending {
                    Some((_, at)) => json!({"ok":true, "status":"scheduled", "at":at}),
                    None => json!({"ok":true, "status":"clear"}),
                }
            }
            Backend::System(program) => {
                let mut command = helper(program);
                match request {
                    Request::Inspect => {
                        command.arg("status");
                    }
                    Request::Cancel => {
                        command.arg("cancel");
                    }
                    Request::Reconcile(id, at) => {
                        command.args(["reconcile", &id.to_string(), &at.to_string()]);
                    }
                }
                tokio::select! {
                    biased;
                    _ = self.shutdown.cancelled() => failure("Helix stopped before confirming the wake request."),
                    result = tokio::time::timeout(Duration::from_secs(8), command.output()) => {
                        let Ok(Ok(output)) = result else {
                            return failure("Could not confirm the wake request. Refresh its status.");
                        };
                        parse_reply(&output.stdout, output.status.success())
                    }
                }
            }
        }
    }
}

fn helper(program: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

fn parse_reply(bytes: &[u8], success: bool) -> Value {
    if let Ok(reply) = serde_json::from_slice::<Value>(bytes)
        && reply["ok"].as_bool() == Some(success)
        && match (success, reply["status"].as_str()) {
            (true, Some("scheduled")) => reply["at"].as_i64().is_some_and(|at| at > 0),
            (true, Some("clear")) => true,
            (false, Some("unavailable" | "error")) => reply["error"].is_string(),
            _ => false,
        }
    {
        return reply;
    }
    failure("The wake client returned no valid confirmation.")
}

async fn observe(
    program: PathBuf,
    changes: watch::Sender<u64>,
    mut leases: watch::Receiver<Option<Instant>>,
    shutdown: CancellationToken,
) {
    while !shutdown.is_cancelled() && leases.has_changed().is_ok() {
        if let Ok(mut child) = helper(&program).arg("watch").stdin(Stdio::piped()).spawn() {
            let mut output = BufReader::new(child.stdout.take().expect("piped stdout")).lines();
            let mut input = child.stdin.take().expect("piped stdin");
            let initial = *leases.borrow_and_update();
            if send_lease(&mut input, initial).await.is_ok() {
                loop {
                    tokio::select! {
                        biased;
                        _ = shutdown.cancelled() => break,
                        update = leases.changed() => {
                            if update.is_err() { break; }
                            let until = *leases.borrow_and_update();
                            if send_lease(&mut input, until).await.is_err() { break; }
                        }
                        line = output.next_line() => {
                            let Ok(Some(line)) = line else { break; };
                            if let Ok(message) = serde_json::from_str::<Value>(&line)
                                && matches!(message["event"].as_str(), Some("ready" | "wake" | "clock" | "zone"))
                            {
                                changes.send_modify(|count| *count = count.wrapping_add(1));
                            }
                        }
                    }
                }
            }
            drop(input);
            if tokio::time::timeout(Duration::from_secs(1), child.wait())
                .await
                .is_err()
            {
                let _ = child.kill().await;
            }
        }
        // A local timer still drives the scheduler if the notification process exits.
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = tokio::time::sleep(Duration::from_secs(30)) => {}
        }
    }
}

async fn send_lease(
    input: &mut tokio::process::ChildStdin,
    until: Option<Instant>,
) -> std::io::Result<()> {
    let seconds = until
        .map(|end| {
            end.saturating_duration_since(Instant::now())
                .as_secs_f64()
                .ceil() as u32
        })
        .unwrap_or(0);
    let message = if seconds == 0 {
        "release\n".to_owned()
    } else {
        format!("hold {seconds}\n")
    };
    input.write_all(message.as_bytes()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_failed_wake_change_cannot_clear_an_existing_request() {
        let power = Power::fixture(CancellationToken::new());
        let id = Uuid::new_v4().to_string();
        assert_eq!(power.reconcile(&id, 50).await["at"], 50);
        assert_eq!(power.reconcile("bad", 51).await["ok"], false);
        assert_eq!(power.status().await["at"], 50);
        assert_eq!(power.cancel().await["status"], "clear");
        assert_eq!(power.status().await["status"], "clear");
    }

    #[test]
    fn an_unconfirmed_power_change_is_never_shown_as_success() {
        let reply = br#"{"ok":true,"status":"scheduled"}"#;
        assert_eq!(parse_reply(reply, true)["status"], "error");
        let reply = br#"{"ok":true,"status":"scheduled","at":42}"#;
        assert_eq!(parse_reply(reply, false)["status"], "error");
    }
}
