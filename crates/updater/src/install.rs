//! The service starts this helper only after the owner requests installation.
//! The helper never stops an existing UI or service and never opens the history database.
use crate::{bundle::Info, manifest::Manifest, *};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize)]
struct Plan {
    root: PathBuf,
    stage: PathBuf,
}

const INCOMPLETE: &[u8] = b"Update incomplete.\n";
const ROLLED_BACK: &[u8] = b"Update rolled back.\n";

fn failure_marker(root: &Path, build: u64) -> PathBuf {
    root.join(format!("update-rollback-{build}"))
}

pub(crate) fn check_previous_failure(root: &Path, build: u64) -> Result<()> {
    let marker = failure_marker(root, build);
    if !marker.try_exists()? {
        return Ok(());
    }
    if manifest::read(&marker, ROLLED_BACK.len() as u64).is_ok_and(|b| b == ROLLED_BACK) {
        bail!("The previous update did not start. Helix restored your app. Check again to retry.")
    }
    bail!("The previous update did not finish. Check again to retry.")
}

fn executable(pid: i32) -> Result<PathBuf> {
    let path = helix_process::executable(pid).context("The updating process has exited.")?;
    Ok(Path::new(&path).canonicalize()?)
}

fn binary(app: &Path, name: &str) -> PathBuf {
    app.join("Contents/MacOS").join(name)
}

pub(crate) fn handoff(app: &Path, root: &Path, stage: &Path) -> Result<()> {
    let mut child = Command::new(binary(app, "helix-update"))
        .arg("--apply")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Unable to start the update helper.")?;
    let ready = (|| -> Result<()> {
        let plan = Plan {
            root: root.to_path_buf(),
            stage: stage.to_path_buf(),
        };
        child
            .stdin
            .take()
            .context("Missing update helper input pipe.")?
            .write_all(&serde_json::to_vec(&plan)?)?;
        let mut pipe = child
            .stdout
            .take()
            .context("Missing update helper confirmation pipe.")?;
        ensure!(
            helix_process::readable(&pipe, Duration::from_secs(20))?,
            "The update helper did not start in time."
        );
        let mut ack = [0; 1];
        pipe.read_exact(&mut ack)
            .context("Update verification failed. Check for updates to try again.")?;
        ensure!(ack == [1], "Update helper rejected this build.");
        Ok(())
    })();
    if ready.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    ready
}

struct Lease(File);

impl Drop for Lease {
    fn drop(&mut self) {
        // A concurrent fork can retain the file description until exec.
        // Release the lock when the installer finishes using it.
        let _ = self.0.unlock();
    }
}

fn lock(path: &Path) -> Result<Option<Lease>> {
    let f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(path)?;
    ensure!(f.metadata()?.is_file(), "Invalid update lock.");
    match f.try_lock() {
        Ok(()) => Ok(Some(Lease(f))),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn quarantine(root: &Path, wait: Duration) -> Result<(Lease, Lease)> {
    let until = Instant::now() + wait;
    loop {
        if let Some(ui) = lock(&root.join("interface.lock"))?
            && let Some(service) = lock(&root.join("service.lock"))?
        {
            return Ok((ui, service));
        }
        ensure!(
            Instant::now() < until,
            "Helix is still open. The update was not applied."
        );
        thread::sleep(Duration::from_millis(35));
    }
}

fn swap(app: &Path, next: &Path) -> Result<()> {
    let open = |path: &Path| -> Result<(File, CString)> {
        ensure!(
            path.symlink_metadata()?.is_dir(),
            "Update bundle is missing."
        );
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)
            .open(path.parent().context("Missing app folder.")?)?;
        let name = CString::new(
            path.file_name()
                .context("Missing application name.")?
                .as_bytes(),
        )?;
        Ok((dir, name))
    };
    let (a, original) = open(app)?;
    let (b, replacement) = open(next)?;
    // SAFETY: Both directory descriptors and both NUL-terminated basenames remain alive.
    let rc = unsafe {
        libc::renameatx_np(
            a.as_raw_fd(),
            original.as_ptr(),
            b.as_raw_fd(),
            replacement.as_ptr(),
            libc::RENAME_SWAP,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error())
            .context("The app folder does not support atomic updates.");
    }
    Ok(())
}

fn command(app: &Path, name: &str, root: &Path, fixture: bool) -> Result<Command> {
    let mut cmd = Command::new(binary(app, name));
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.current_dir(root);
    cmd.env_remove("HELIX_UPDATE_PENDING")
        .env_remove("HELIX_UPDATE_SMOKE")
        .env_remove("HELIX_UI_SMOKE");
    if fixture {
        cmd.env("HELIX_HOME", root).env("HELIX_FIXTURE", "1");
        if name == "Helix"
            && let Some(file) = std::env::var_os("HELIX_UPDATE_SMOKE")
        {
            let path = PathBuf::from(file);
            ensure!(
                path.parent()
                    .is_some_and(|p| p.canonicalize().is_ok_and(|p| p == root)),
                "Invalid fixture script."
            );
            let source = root.join(path.file_name().context("Missing fixture script name.")?);
            let destination = root.join("smoke.json");
            manifest::bounded_write(&destination, &manifest::read(&source, 1024 * 1024)?)?;
            cmd.env("HELIX_UI_SMOKE", destination);
        }
    }
    Ok(cmd)
}

// A replacement is a direct, unreaped child. Never use a persisted or reported PID to stop it.
fn stop(child: &mut Child, program: &Path) -> Result<()> {
    if child.try_wait()?.is_some() {
        return Ok(());
    }
    let pid = child.id() as i32;
    if executable(pid).is_ok_and(|p| p == program) {
        // SAFETY: pid is our unreaped child and the executable still matches.
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
    let until = Instant::now() + Duration::from_secs(6);
    while child.try_wait()?.is_none() {
        if Instant::now() >= until {
            ensure!(
                executable(pid)? == program,
                "The replacement process changed."
            );
            child.kill()?;
            child.wait()?;
            break;
        }
        thread::sleep(Duration::from_millis(30));
    }
    Ok(())
}

fn start(app: &Path, root: &Path, info: &Info) -> Result<()> {
    let marker = root.join(format!("update-ready-{}", info.build));
    let mut service = command(app, "helix-service", root, info.fixture)?
        .env("HELIX_UPDATE_PENDING", "1")
        .spawn()?;
    let mut ui = None;
    let result = (|| -> Result<()> {
        let until = Instant::now() + Duration::from_secs(20);
        while lock(&root.join("service.lock"))?.is_some() {
            ensure!(
                service.try_wait()?.is_none() && Instant::now() < until,
                "The new service failed to start."
            );
            thread::sleep(Duration::from_millis(20));
        }
        let process = ui.insert(command(app, "Helix", root, info.fixture)?.spawn()?);
        let expected = format!("{}\n{}\n", process.id(), service.id());
        loop {
            if manifest::read(&marker, 128).is_ok_and(|bytes| bytes == expected.as_bytes()) {
                return Ok(());
            }
            ensure!(
                service.try_wait()?.is_none()
                    && process.try_wait()?.is_none()
                    && Instant::now() < until,
                "The new app did not finish opening."
            );
            thread::sleep(Duration::from_millis(40));
        }
    })();
    if result.is_err() {
        if let Some(child) = &mut ui {
            stop(child, &binary(app, "Helix"))?;
        }
        stop(&mut service, &binary(app, "helix-service"))?;
    }
    result
}

/// The only installer entry point. Validate the parent and the prepared sibling before
/// acknowledging the handoff. No URL, target path, process ID or shell command is accepted.
pub fn apply() -> Result<()> {
    let app = bundle::current()?;
    let info = Info::load(&app)?;
    // SAFETY: getppid reads the calling process's parent ID without pointers.
    let parent = unsafe { libc::getppid() };
    ensure!(
        helix_process::effective_uid() != 0 && executable(parent)? == binary(&app, "helix-service"),
        "The installer must be launched by Helix."
    );
    let mut bytes = Vec::new();
    std::io::stdin().take(16385).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 16384, "Invalid update handoff.");
    let plan: Plan = serde_json::from_slice(&bytes)?;
    let root = &plan.root;
    manifest::private(root)?;
    let expected = if info.fixture {
        PathBuf::from(std::env::var_os("HELIX_HOME").context("Missing fixture root.")?)
    } else {
        std::env::home_dir()
            .context("No home folder.")?
            .join("Library/Application Support/org.helix.desktop")
    };
    ensure!(
        root == &expected.canonicalize()?
            && plan.stage.parent() == app.parent()
            && plan
                .stage
                .file_name()
                .is_some_and(|s| s.as_bytes().starts_with(b".helix-update-")),
        "Invalid update staging path."
    );
    manifest::private(&plan.stage)?;
    let next = plan.stage.join(bundle::STAGED_BUNDLE);
    let manifest = Manifest::verify(
        &manifest::read(&plan.stage.join("latest.json"), manifest::MANIFEST_LIMIT)?,
        &info,
    )?;
    bundle::verify(&app, &info, &next, &manifest.release)?;
    let update = Info::load(&next)?;
    let _lease = lock(&root.join("update.lock"))?.context("Another installation is active.")?;
    let failure = failure_marker(root, update.build);
    if failure.try_exists()? {
        fs::remove_file(&failure)?;
    }
    // SAFETY: setsid takes no arguments and detaches only this helper.
    unsafe {
        libc::setsid();
    }
    std::io::stdout().write_all(&[1])?;
    std::io::stdout().flush()?;
    let result = replace(&app, &next, root, info.build, &update, || {
        command(&app, "Helix", root, info.fixture)?.spawn()?;
        Ok(())
    });
    if result.is_err() && !failure.try_exists()? {
        manifest::bounded_write(&failure, INCOMPLETE)?;
    }
    result
}

fn replace(
    app: &Path,
    next: &Path,
    root: &Path,
    previous: u64,
    update: &Info,
    reopen: impl FnOnce() -> Result<()>,
) -> Result<()> {
    // Record the refusal before the old service polls, but a receipt error must
    // never prevent a restored app from opening.
    let resume = |reason: &[u8], error| {
        let receipt = manifest::bounded_write(&failure_marker(root, update.build), reason);
        reopen()?;
        receipt?;
        Err(error)
    };
    let locks = quarantine(root, Duration::from_secs(20))?;
    if let Err(e) = swap(app, next) {
        drop(locks);
        return resume(INCOMPLETE, e);
    }
    drop(locks);
    if let Err(e) = start(app, root, update) {
        let locks = quarantine(root, Duration::from_secs(5))?;
        swap(app, next)?;
        drop(locks);
        return resume(ROLLED_BACK, e);
    }
    let record = serde_json::json!({"current":update.build,"previous":previous,"backup":next});
    // Failure to write a convenience record cannot justify rolling back a healthy app.
    let _ = manifest::bounded_write(
        &root.join("last-update.json"),
        &serde_json::to_vec(&record)?,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_occupied_lock_prevents_installation_and_leaves_the_other_lock_free() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let ui = root.join("interface.lock");
        let service = root.join("service.lock");
        for (busy, free) in [(&ui, &service), (&service, &ui)] {
            let held = lock(busy)?.unwrap();
            // Simulate a child that inherited the descriptor before exec.
            let inherited = held.0.try_clone()?;
            assert!(quarantine(&root, Duration::ZERO).is_err());
            assert!(lock(free)?.is_some());
            drop(held);
            assert!(lock(busy)?.is_some());
            drop(inherited);
        }
        let _locks = quarantine(&root, Duration::ZERO)?;
        Ok(())
    }

    #[test]
    fn swap_exchanges_both_bundle_directories_without_copying_them() -> Result<()> {
        use std::os::unix::fs::MetadataExt;

        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let app = root.join("Helix.app");
        let next = root.join("stage").join(bundle::STAGED_BUNDLE);
        fs::create_dir(&app)?;
        fs::create_dir_all(&next)?;
        let original = app.metadata()?.ino();
        let candidate = next.metadata()?.ino();
        swap(&app, &next)?;
        assert_eq!(app.metadata()?.ino(), candidate);
        assert_eq!(next.metadata()?.ino(), original);
        Ok(())
    }

    #[test]
    fn a_failed_swap_reopens_the_untouched_app_without_reporting_a_rollback() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let app = root.join("Helix.app");
        fs::create_dir(&app)?;
        fs::write(app.join("build"), b"old")?;
        let update = Info::sample(String::new(), 2);
        let mut reopened = false;
        let result = replace(&app, &root.join("missing"), &root, 1, &update, || {
            assert_eq!(fs::read(app.join("build"))?, b"old");
            assert_eq!(fs::read(failure_marker(&root, 2))?, INCOMPLETE);
            reopened = true;
            Ok(())
        });
        assert!(result.is_err());
        assert!(reopened);
        let message = check_previous_failure(&root, 2).unwrap_err().to_string();
        assert!(!message.contains("restored"));
        Ok(())
    }

    #[test]
    fn rollback_reopens_the_original_app_even_when_the_marker_cannot_be_saved() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let app = root.join("Helix.app");
        let next = root.join("stage").join(bundle::STAGED_BUNDLE);
        fs::create_dir(&app)?;
        fs::create_dir_all(&next)?;
        fs::write(app.join("build"), b"old")?;
        fs::write(next.join("build"), b"new")?;
        let prior_backup = root.join("last-update.json");
        fs::write(&prior_backup, b"previous backup")?;
        let update = Info::sample(String::new(), 2);
        // The replacement has no service executable. Its first launch must fail.
        let marker = failure_marker(&root, update.build);
        for block_receipt in [false, true] {
            if block_receipt {
                fs::remove_file(&marker)?;
                fs::create_dir(&marker)?;
            }
            let mut reopened = false;
            let result = replace(&app, &next, &root, 1, &update, || {
                assert_eq!(fs::read(app.join("build"))?, b"old");
                assert_eq!(fs::read(next.join("build"))?, b"new");
                let _locks = quarantine(&root, Duration::ZERO)?;
                if !block_receipt {
                    assert_eq!(fs::read(&marker)?, ROLLED_BACK);
                    let message = check_previous_failure(&root, 2).unwrap_err().to_string();
                    assert!(message.contains("restored"));
                }
                reopened = true;
                Ok(())
            });
            assert!(result.is_err());
            assert!(reopened);
            assert_eq!(fs::read(&prior_backup)?, b"previous backup");
        }
        Ok(())
    }
}
