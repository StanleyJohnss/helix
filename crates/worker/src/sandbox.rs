use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    io::{self, Error},
    mem::MaybeUninit,
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::process::Command;

const PROFILE: &str = include_str!("worker.sb");
pub(super) enum Access {
    Work,
    View,
    Read,
}

/// Use this for an explicitly trusted local extension that needs project writes.
pub fn sandbox_command(
    cwd: &Path,
    private_root: &Path,
    executable: &Path,
    args: &[String],
) -> Result<Command> {
    external(cwd, private_root, executable, args, true)
}

/// Single-process servers run with a read-only view of the project. In
/// particular discovery cannot write configuration or spawn background work.
pub fn sandbox_read_only_command(
    cwd: &Path,
    private_root: &Path,
    executable: &Path,
    args: &[String],
) -> Result<Command> {
    external(cwd, private_root, executable, args, false)
}

fn external(
    cwd: &Path,
    private_root: &Path,
    executable: &Path,
    args: &[String],
    writable: bool,
) -> Result<Command> {
    let private = private_root
        .canonicalize()
        .context("Helix data folder is unavailable")?;
    let root = workspace(cwd, Some(&private))?;
    let program = executable
        .canonicalize()
        .context("Extension executable is unavailable")?;
    ensure!(
        !program.starts_with(&private) && !program.starts_with(&root),
        "Server must be installed outside project and Helix data directories"
    );
    let mut cmd = command(
        &root,
        &program,
        if writable { Access::Work } else { Access::Read },
        None,
        None,
    )?;
    cmd.args(args);
    Ok(cmd)
}

/// Validate a granted project root before exposing project-specific tools.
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

// The service owns assignment. A grant names exactly one UUID component.
pub(super) fn directory_id(name: &str) -> bool {
    name.split('-').map(str::len).eq([8, 4, 4, 4, 12])
        && name.bytes().all(|c| c == b'-' || c.is_ascii_hexdigit())
}

/// All service-side paths must be canonical before this check. The same
/// boundaries apply to copied inputs, which are read outside the worker.
pub fn check_install_path(resolved: &Path) -> Result<()> {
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

// Authorization belongs to the service. Refuse broad grants even on a caller
// error and avoid following a project root that was replaced with a symlink.
pub(super) fn workspace(cwd: &Path, private_root: Option<&Path>) -> Result<PathBuf> {
    ensure!(
        !cwd.iter().any(|part| matches!(
            part.to_ascii_lowercase().to_str(),
            Some(
                "archive"
                    | ".helix-local"
                    | ".git"
                    | ".ssh"
                    | ".aws"
                    | ".gnupg"
                    | ".kube"
                    | ".codex"
                    | ".env"
            )
        )),
        "Choose a project outside protected data"
    );
    let resolved = cwd
        .canonicalize()
        .context("Project folder is unavailable")?;
    let normal = ["/tmp", "/var", "/etc"]
        .into_iter()
        .find_map(|prefix| {
            cwd.strip_prefix(prefix)
                .ok()
                .map(|suffix| Path::new("/private").join(&prefix[1..]).join(suffix))
        })
        .unwrap_or_else(|| cwd.to_owned());
    ensure!(
        resolved == normal && resolved.is_dir(),
        "Use a real absolute project folder"
    );
    ensure!(
        resolved.components().count() >= 4,
        "Choose a dedicated project folder"
    );
    check_install_path(&resolved)?;
    if let Some(private) = private_root {
        ensure!(
            !private.starts_with(&resolved),
            "Project includes Helix private data"
        );
        if let Ok(subdir) = resolved.strip_prefix(private) {
            let parts: Vec<_> = subdir.iter().map(|s| s.to_str().unwrap_or("")).collect();
            ensure!(
                matches!(
                    parts.as_slice(),
                    ["projects", _, "workspace"] | ["children", _]
                ) || matches!(parts.as_slice(), ["chats", id, "workspace"] if directory_id(id)),
                "Only dedicated work folders are accessible in Helix storage"
            );
        }
    }
    if let Some(home) = env::home_dir() {
        ensure!(
            !home.starts_with(&resolved),
            "Project includes the home folder"
        );
        for folder in [
            "Library/Keychains",
            "Library/Application Support/Helix",
            "Library/Application Support/org.helix.desktop",
        ] {
            let protected = home.join(folder);
            let dedicated = private_root
                .is_some_and(|private| private == protected && resolved.starts_with(private));
            ensure!(
                dedicated
                    || !(resolved.starts_with(&protected) || protected.starts_with(&resolved)),
                "Choose a project outside private application and account folders"
            );
        }
    }
    ensure!(
        ![
            "/System",
            "/Library",
            "/Applications",
            "/usr",
            "/bin",
            "/private/etc"
        ]
        .iter()
        .any(|p| resolved.starts_with(p)),
        "Choose a user project folder"
    );
    Ok(resolved)
}

pub(super) fn command(
    root: &Path,
    program: &Path,
    access: Access,
    context: Option<&Path>,
    scratch: Option<&Path>,
) -> Result<Command> {
    let mut cmd = Command::new("/usr/bin/sandbox-exec");
    ensure!(
        fs::metadata(program).is_ok_and(|m| m.is_file()),
        "Missing worker executable"
    );
    let bundle = app_bundle(program).unwrap_or(program);
    let host = env::current_exe()?.canonicalize()?;
    let app = app_bundle(&host);
    let protect = app.unwrap_or(host.parent().context("Missing service executable")?);
    let install = app.and_then(Path::parent).unwrap_or(protect);
    // Only the bundled, standalone ripgrep is available. Never inherit the
    // service launcher's PATH or search another application's resources.
    let rg = program.with_file_name("rg");
    let packaged = app.is_some()
        && program == host.with_file_name("helix-worker")
        && rg.is_file()
        && rg.canonicalize()? == rg;
    let mut search_path = vec![Path::new("/usr/bin"), Path::new("/bin")];
    if packaged {
        search_path.push(rg.parent().context("Missing search tool folder")?);
    }
    for (key, path) in [
        ("ROOT", root),
        ("PROGRAM", program),
        ("BUNDLE", bundle),
        ("NOTES", context.unwrap_or(root)),
        ("SCRATCH", scratch.unwrap_or(root)),
        ("HOST", protect),
        ("FEED", &install.join("Updates")),
        ("UPDATE_STAGE", &install.join(".helix-update-")),
        ("BUILD_STAGE", &install.join(".build.")),
        ("SEARCH", if packaged { &rg } else { program }),
    ] {
        cmd.arg("-D").arg(format!(
            "{key}={}",
            path.to_str().context("Path must be UTF-8")?
        ));
    }
    cmd.arg("-D")
        .arg(if context.is_some() {
            "CONTEXT=yes"
        } else {
            "CONTEXT=no"
        })
        .arg("-D")
        .arg(if scratch.is_some() {
            "TEMP=yes"
        } else {
            "TEMP=no"
        })
        .arg("-D")
        .arg(match access {
            Access::Work => "ACCESS=work",
            Access::View => "ACCESS=view",
            Access::Read => "ACCESS=read",
        })
        .arg("-p")
        .arg(PROFILE)
        .arg(program)
        .current_dir(root)
        .env_clear()
        .env("PATH", env::join_paths(search_path)?)
        .env("LANG", "en_US.UTF-8")
        .env("HOME", root)
        .env("TMPDIR", scratch.unwrap_or(root))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    if let Some(notes) = context {
        cmd.env("HELIX_CONTEXT_DIR", notes);
    }
    if let Some(scratch) = scratch {
        cmd.env("HELIX_SCRATCH", scratch);
    }
    let max_processes = process_budget()?;
    // SAFETY: no allocation, locks, or nontrivial Rust destructors between
    // fork and exec. Only syscalls touching the freshly forked child.
    unsafe {
        cmd.pre_exec(move || {
            seal_fds()?;
            libc::umask(0o077);
            for (resource, bound) in [
                (libc::RLIMIT_CORE, 0),
                (libc::RLIMIT_CPU, 300),
                (libc::RLIMIT_FSIZE, 128 * 1024 * 1024),
                (libc::RLIMIT_NOFILE, 256),
                (libc::RLIMIT_NPROC, max_processes),
            ] {
                let mut limit = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                if libc::getrlimit(resource, &mut limit) != 0 {
                    return Err(Error::last_os_error());
                }
                limit.rlim_max = limit.rlim_max.min(bound);
                limit.rlim_cur = limit.rlim_cur.min(limit.rlim_max);
                if libc::setrlimit(resource, &limit) != 0 {
                    return Err(Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    Ok(cmd)
}

// Darwin counts all processes of the real UID for RLIMIT_NPROC, not just
// children of this job. Apply a small margin to a current snapshot.
fn process_budget() -> io::Result<u64> {
    const PROC_RUID_ONLY: u32 = 5;
    let mut ids = [0 as libc::pid_t; 8192];
    // SAFETY: output points to a valid array of the exact advertised size.
    let bytes = unsafe {
        libc::proc_listpids(
            PROC_RUID_ONLY,
            libc::getuid(),
            ids.as_mut_ptr().cast(),
            size_of_val(&ids) as i32,
        )
    };
    if bytes <= 0 {
        return Err(Error::last_os_error());
    }
    Ok(bytes as u64 / size_of::<libc::pid_t>() as u64 + 64)
}

// Explicitly mark all inherited descriptors close-on-exec, including any a
// third-party library opened without CLOEXEC. Do not close Rust's exec-error
// pipe here. Fail closed instead of scanning a truncated descriptor list.
fn seal_fds() -> io::Result<()> {
    let mut fds = [MaybeUninit::<libc::proc_fdinfo>::uninit(); 4096];
    let size = size_of_val(&fds) as i32;
    // SAFETY: kernel fills an array of proc_fdinfo. Read only complete entries.
    unsafe {
        let n = libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDLISTFDS,
            0,
            fds.as_mut_ptr().cast(),
            size,
        );
        if n <= 0 || n >= size {
            return Err(Error::from_raw_os_error(libc::EMFILE));
        }
        for entry in fds.iter().take((n / libc::PROC_PIDLISTFD_SIZE) as usize) {
            let fd = entry.assume_init_ref().proc_fd;
            if fd < 3 {
                continue;
            }
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags < 0
                || (flags & libc::FD_CLOEXEC == 0
                    && libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) < 0)
            {
                return Err(Error::last_os_error());
            }
        }
    }
    Ok(())
}
