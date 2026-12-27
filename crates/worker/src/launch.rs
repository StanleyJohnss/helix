//! Launch a local tool in the user's normal macOS environment.
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
    io::{self, Error},
    mem::MaybeUninit,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{process::Command, sync::OnceCell};

/// Resolve a configured project, including a symlink to its actual location.
pub fn project_root(cwd: &Path, private_root: &Path) -> Result<PathBuf> {
    let private = private_root
        .canonicalize()
        .context("Helix data folder is unavailable")?;
    workspace(cwd, Some(&private))
}

fn app_bundle(executable: &Path) -> Option<&Path> {
    executable.ancestors().find(|path| {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    })
}

// Chat, fork and scratch directories use a single UUID path component.
pub(super) fn directory_id(name: &str) -> bool {
    name.split('-').map(str::len).eq([8, 4, 4, 4, 12])
        && name.bytes().all(|c| c == b'-' || c.is_ascii_hexdigit())
}

/// Check canonical paths used by Helix's own project, patch and input APIs.
/// Ordinary shell commands run with the user's filesystem permissions.
pub fn check_install_path(resolved: &Path) -> Result<()> {
    if let Some(home) = env::home_dir() {
        let data = home.join("Library/Application Support/org.helix.desktop");
        ensure!(
            !resolved.starts_with(home.join("Library/Keychains"))
                && !resolved.parent().is_some_and(|parent| parent == data
                    && resolved
                        .file_name()
                        .is_some_and(|name| name.to_string_lossy().starts_with("history.sqlite3"))),
            "Choose a location outside Keychain and the Helix database"
        );
    }
    ensure!(
        !resolved
            .components()
            .any(|item| item.as_os_str().eq_ignore_ascii_case(".helix-local")),
        "Choose a location outside the Helix signing directory"
    );
    let host = env::current_exe()?.canonicalize()?;
    if let Some(app) = app_bundle(&host) {
        let install = app.parent().context("Missing Helix installation folder")?;
        let neighbor = resolved
            .strip_prefix(install)
            .ok()
            .and_then(|path| path.iter().next());
        ensure!(
            !resolved.starts_with(app)
                && !neighbor.is_some_and(|n| {
                    let name = n.to_string_lossy().to_ascii_lowercase();
                    name == "updates"
                        || name.starts_with(".helix-update-")
                        || name.starts_with(".build.")
                }),
            "Choose a location outside the app and its update folders"
        );
    }
    Ok(())
}

pub(super) fn workspace(cwd: &Path, private_root: Option<&Path>) -> Result<PathBuf> {
    let resolved = cwd
        .canonicalize()
        .context("Project folder is unavailable")?;
    ensure!(resolved.is_dir(), "Choose a project folder");
    check_install_path(&resolved)?;
    if let Some(private) = private_root {
        // Jobs can write inside these folders. Only projects the owner added
        // from elsewhere may be links.
        ensure!(
            !cwd.starts_with(private) || resolved == cwd,
            "The working folder was replaced with a link"
        );
        ensure!(
            !private.starts_with(&resolved),
            "Project includes Helix private data"
        );
        if let Ok(subdir) = resolved.strip_prefix(private) {
            // Keep legacy child folders usable. Explicit APFS forks live
            // alongside managed project, chat and schedule workspaces.
            let parts: Vec<_> = subdir.iter().map(|s| s.to_str().unwrap_or("")).collect();
            ensure!(
                matches!(
                    parts.as_slice(),
                    ["projects", _, "workspace"] | ["children", _]
                ) || matches!(parts.as_slice(), ["chats" | "schedules" | "forks.noindex", id, "workspace"] if directory_id(id))
                    // An isolated Helix home can live inside the service root.
                    // A project may select a subfolder of its linked checkout.
                    || matches!(parts.as_slice(), [".helix", "worktrees", project, id, ..]
                        if directory_id(project) && directory_id(id)),
                "Choose a working folder outside Helix service storage"
            );
        }
    }
    Ok(resolved)
}

type Environment = BTreeMap<OsString, OsString>;

/// Finder and launchd start applications without interactive shell exports.
/// Read those exports once in the user's home, never in a project directory.
/// Ignore startup banners and keep the result in memory without logging it.
async fn login_environment(shell: &OsStr, home: &Path) -> Option<Environment> {
    let mut shell = Command::new(shell);
    shell
        .current_dir(home)
        .env_remove("HELIX_UPDATE_PENDING")
        .args(["-ilc", r#"/usr/bin/printf '\000'; exec /usr/bin/env -0"#])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    // SAFETY: both hooks only perform async-signal-safe operations in the child.
    unsafe { shell.pre_exec(seal_fds).pre_exec(tool_umask) };
    let output = tokio::time::timeout(Duration::from_secs(10), shell.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let mut values = Environment::new();
    for row in output.stdout.split(|b| *b == 0).skip(1) {
        let Some(separator) = row.iter().position(|b| *b == b'=') else {
            continue;
        };
        let name = OsStr::from_bytes(&row[..separator]);
        if name.is_empty()
            || matches!(
                name.to_str(),
                Some("SHLVL" | "_" | "PWD" | "OLDPWD" | "HELIX_UPDATE_PENDING")
            )
        {
            continue;
        }
        values.insert(
            name.to_owned(),
            OsStr::from_bytes(&row[separator + 1..]).to_owned(),
        );
    }
    Some(values)
}

async fn environment() -> &'static Environment {
    static LOGIN: OnceCell<Environment> = OnceCell::const_new();
    LOGIN
        .get_or_init(|| async {
            let mut values = Environment::new();
            let home = env::home_dir();
            let host = env::current_exe().ok();
            if let Some(home) = &home
                && host.as_deref().and_then(Path::file_name) == Some(OsStr::new("helix-service"))
                && env::var_os("HELIX_FIXTURE").is_none()
            {
                let shell = env::var_os("SHELL").unwrap_or_else(|| "/bin/zsh".into());
                values = login_environment(&shell, home).await.unwrap_or_default();
            }
            // Login exports override launchd defaults. Keep inherited PATH entries
            // after the login shell's own search paths, with bundled rg last.
            let mut paths = Vec::new();
            let mut append = |path: PathBuf| {
                if !paths.contains(&path) {
                    paths.push(path);
                }
            };
            let mut developer_bins = home.map(|home| home.join(".cargo/bin")).into_iter().chain(
                [
                    "/opt/homebrew/bin",
                    "/opt/homebrew/sbin",
                    "/usr/local/bin",
                    "/usr/local/sbin",
                ]
                .map(PathBuf::from),
            );
            for search in [values.remove(OsStr::new("PATH")), env::var_os("PATH")]
                .into_iter()
                .flatten()
            {
                for path in env::split_paths(&search) {
                    // Preserve custom prefixes while preferring developer tools
                    // over macOS stubs and the legacy system Bash.
                    if path == Path::new("/usr/bin") || path == Path::new("/bin") {
                        developer_bins.by_ref().for_each(&mut append);
                    }
                    append(path);
                }
            }
            developer_bins.for_each(&mut append);
            for path in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
                append(path.into());
            }
            if let Some(bin) = host.as_deref().and_then(Path::parent)
                && bin.join("rg").is_file()
            {
                append(bin.to_owned());
            }
            if let Ok(path) = env::join_paths(paths) {
                values.insert("PATH".into(), path);
            }
            let temporary = values
                .remove(OsStr::new("TMPDIR"))
                .or_else(|| env::var_os("TMPDIR"))
                .filter(|path| !path.is_empty())
                .unwrap_or_else(|| "/tmp".into());
            values.insert("TMPDIR".into(), temporary);
            values
        })
        .await
}

/// Resolve a variable for configured MCP arguments or transport headers.
pub async fn user_env(name: &str) -> Option<OsString> {
    if name == "HELIX_UPDATE_PENDING" || name.contains(['=', '\0']) {
        return None;
    }
    environment()
        .await
        .get(OsStr::new(name))
        .cloned()
        .or_else(|| env::var_os(name))
}

/// Launch stdio servers and the worker helper with the same environment.
/// The caller supplies arguments and any server-specific overrides.
pub async fn user_command(cwd: &Path, executable: &Path) -> Result<Command> {
    ensure!(
        !executable.as_os_str().is_empty(),
        "Missing tool executable"
    );
    let mut command = local_command(cwd, executable);
    command.envs(environment().await);
    // SAFETY: umask only changes the freshly forked child.
    unsafe { command.pre_exec(tool_umask) };
    Ok(command)
}

fn tool_umask() -> io::Result<()> {
    // SAFETY: umask is async-signal-safe. Keep the service's private 077
    // default in the parent and use the standard macOS mask for tools.
    unsafe { libc::umask(0o022) };
    Ok(())
}

/// Built-in file operations do not need to run a login shell.
pub(super) fn local_command(cwd: &Path, executable: &Path) -> Command {
    let mut command = Command::new(executable);
    command
        .current_dir(cwd)
        // This is a one-shot handshake between the updater and its service.
        .env_remove("HELIX_UPDATE_PENDING")
        .env("PWD", cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    // SAFETY: seal_fds uses only stack storage and Darwin descriptor
    // queries and flags in the child. It takes no locks and allocates nothing.
    unsafe { command.pre_exec(seal_fds) };
    command
}

// Explicitly mark all inherited descriptors close-on-exec, including any a
// third-party library opened without CLOEXEC. Do not close Rust's exec-error
// pipe here. A busy service can have more descriptors than the fast path fits.
fn seal_fds() -> io::Result<()> {
    fn mark(fd: i32) -> io::Result<()> {
        // SAFETY: fcntl operates on the child's copy of the descriptor table.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags < 0 {
                let error = Error::last_os_error();
                return if error.raw_os_error() == Some(libc::EBADF) {
                    Ok(())
                } else {
                    Err(error)
                };
            }
            if flags & libc::FD_CLOEXEC == 0
                && libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) < 0
            {
                return Err(Error::last_os_error());
            }
        }
        Ok(())
    }

    let mut fds = [MaybeUninit::<libc::proc_fdinfo>::uninit(); 4096];
    let size = size_of_val(&fds) as i32;
    // SAFETY: the aligned array provides size bytes for PROC_PIDLISTFDS.
    // Use only complete records within the returned length. If the array
    // fills, the fallback only reads the table size and calls fcntl.
    unsafe {
        let n = libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDLISTFDS,
            0,
            fds.as_mut_ptr().cast(),
            size,
        );
        if n <= 0 || n >= size || n % libc::PROC_PIDLISTFD_SIZE != 0 {
            // Avoid allocating after fork. Walk the system descriptor range
            // when the kernel cannot return a complete list in one pass.
            let end = libc::getdtablesize();
            if end < 3 {
                return Err(Error::last_os_error());
            }
            return (3..end).try_for_each(mark);
        }
        for entry in fds.iter().take((n / libc::PROC_PIDLISTFD_SIZE) as usize) {
            let fd = entry.assume_init_ref().proc_fd;
            if fd >= 3 {
                mark(fd)?;
            }
        }
    }
    Ok(())
}
