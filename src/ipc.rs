use crate::*;
use std::fs::{self, File, OpenOptions};
use std::os::unix::{
    ffi::OsStrExt,
    fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

fn private_dir(dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let meta = dir.symlink_metadata()?;
    ensure!(
        meta.is_dir() && meta.uid() == helix_process::effective_uid() && meta.mode() & 0o077 == 0,
        "Helix storage must be a private directory owned by this user (mode 0700)"
    );
    Ok(dir.canonicalize()?)
}

pub fn storage() -> Result<(PathBuf, bool)> {
    ensure!(
        helix_process::effective_uid() != 0,
        "Run Helix as your own login user"
    );
    #[cfg(feature = "fixture")]
    {
        ensure!(
            std::env::var("HELIX_FIXTURE").as_deref() == Ok("1"),
            "Set HELIX_FIXTURE=1 for this test-only build"
        );
        let root = PathBuf::from(
            std::env::var_os("HELIX_HOME")
                .context("Set HELIX_HOME to a private temporary directory")?,
        )
        .canonicalize()?;
        ensure!(
            [std::env::temp_dir(), PathBuf::from("/tmp")]
                .iter()
                .any(|dir| dir
                    .canonicalize()
                    .is_ok_and(|d| root != d && root.starts_with(d))),
            "Test data must be isolated"
        );
        Ok((private_dir(&root)?, true))
    }
    #[cfg(all(feature = "eval", not(feature = "fixture")))]
    {
        let root = PathBuf::from(
            std::env::var_os("HELIX_HOME").context("Set HELIX_HOME to a private directory")?,
        )
        .canonicalize()?;
        let home = std::env::home_dir()
            .context("No login directory available")?
            .canonicalize()?;
        ensure!(
            root != home
                && !root.starts_with(home.join("Library"))
                && !root.starts_with(home.join(".helix")),
            "Keep evaluation data apart from Helix"
        );
        Ok((private_dir(&root)?, false))
    }
    #[cfg(not(any(feature = "fixture", feature = "eval")))]
    {
        let home = std::env::home_dir().context("No login directory available")?;
        Ok((
            private_dir(&home.join("Library/Application Support/org.helix.desktop"))?,
            false,
        ))
    }
}

pub struct Lease {
    _lock: File,
    path: PathBuf,
}
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn listen(root: &Path) -> Result<Option<(UnixListener, Lease)>> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(root.join("service.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let mut path = root.join("control.sock");
    if path.as_os_str().len() > 103 {
        let dir = format!(
            "/private/tmp/helix-{}-{}",
            helix_process::uid(),
            &digest(root.as_os_str().as_bytes())[..16]
        );
        path = private_dir(Path::new(&dir))?.join("control.sock");
    }
    if let Ok(m) = path.symlink_metadata() {
        ensure!(
            m.file_type().is_socket() && m.uid() == helix_process::effective_uid(),
            "Unexpected control file"
        );
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    Ok(Some((listener, Lease { _lock: lock, path })))
}

pub fn authorized(socket: &UnixStream, fixture: bool) -> bool {
    if helix_process::peer_uid(socket) != Some(helix_process::effective_uid()) {
        return false;
    }
    if cfg!(feature = "eval") || cfg!(feature = "fixture") && fixture {
        return true;
    }
    // Only the expected path is stable. Verify each peer's audit token.
    static SERVICE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let service = match SERVICE.get() {
        Some(exe) => exe,
        None => {
            let Ok(path) = std::env::current_exe().and_then(|p| p.canonicalize()) else {
                return false;
            };
            SERVICE.get_or_init(|| path)
        }
    };
    let Some(peer) = helix_process::peer_executable(socket) else {
        return false;
    };
    ["Helix", "helix-cli"]
        .iter()
        .any(|name| peer == service.with_file_name(name).as_os_str())
}

pub(super) async fn closed(socket: &UnixStream) {
    let mut byte = [0u8; 1];
    while socket.readable().await.is_ok() {
        match socket.try_read(&mut byte) {
            Ok(0) => return,
            Err(error) if error.kind() != std::io::ErrorKind::WouldBlock => return,
            _ => {}
        }
    }
}

pub async fn serve(app: App, mut socket: UnixStream) -> Result<()> {
    let mut bytes = Vec::with_capacity(1024);
    let mut reader = BufReader::new((&mut socket).take(16 * 1024 * 1024));
    tokio::time::timeout(
        Duration::from_secs(10),
        reader.read_until(b'\n', &mut bytes),
    )
    .await??;
    ensure!(bytes.last() == Some(&b'\n'), "Invalid request");
    let mut request: Value = serde_json::from_slice(&bytes)?;
    drop(bytes);
    let args = request.get_mut("args").map(Value::take).unwrap_or_default();
    let id = required(&request, "id")?;
    uuid::Uuid::parse_str(id)?;
    let cmd = required(&request, "cmd")?;
    ensure!(args.is_object(), "Expected an argument object");
    let result = if cmd == "update.healthy" {
        // Read LOCAL_PEERPID from the verified connection, never from the message.
        let pid = helix_process::peer_pid(&socket).context("Lost interface process")?;
        app.updates.healthy(&app, pid as u32).map(|_| json!({}))
    } else if cmd != "snapshot" && !app.updates.wait_for_window(&app.shutdown).await {
        bail!("Helix stopped during startup");
    } else if cmd == "snapshot.subscribe" {
        return push::subscribe(&app, &mut socket, &args).await;
    } else if matches!(
        cmd,
        "broker.next" | "snapshot.wait" | "thread.wait" | "remote.wait" | "document.data"
    ) {
        // Stop waiting or scanning data when the viewer disconnects.
        tokio::select! {
            biased;
            _ = app.shutdown.cancelled(), if cmd == "thread.wait" => return Ok(()),
            result = commands::dispatch(&app, cmd, args, id) => result,
            _ = closed(&socket) => {
                if cmd == "broker.next" {
                    app.broker.disconnected(id);
                }
                return Ok(());
            },
        }
    } else {
        commands::dispatch(&app, cmd, args, id).await
    };
    let stop = (cmd == "stop" && result.is_ok())
        || result.as_ref().is_ok_and(|v| {
            cmd == "update.install" && v["status"] == "installing"
                || cmd == "snapshot" && v["update"]["status"] == "installing"
        });
    let response = match result {
        Ok(data) => {
            let mut reply = json!({"ok":true});
            reply["data"] = data;
            reply
        }
        Err(e) => json!({"ok":false,"error":clip(&e.to_string(),2048)}),
    };
    let mut wire = serde_json::to_vec(&response)?;
    // The Swift transport rejects replies over 64 MiB. Let the viewer retry
    // a smaller page instead of dropping the socket on an exceptionally wide row.
    if cmd == "document.data" && wire.len() > 64 * 1024 * 1024 {
        wire = serde_json::to_vec(&json!({
            "ok":false, "error":"This data page is too large. Request fewer rows."
        }))?;
    }
    wire.push(b'\n');
    let written = tokio::time::timeout(Duration::from_secs(10), socket.write_all(&wire)).await;
    if cmd == "broker.next" && !matches!(written, Ok(Ok(()))) {
        app.broker.disconnected(id);
    }
    if stop {
        app.shutdown.cancel();
    }
    written??;
    Ok(())
}

#[cfg(test)]
pub(super) mod tests;
