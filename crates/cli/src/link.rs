//! One request per connection to the running service, as in Transport.swift.
//! Both sides check the peer's user and the path of its executable.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CString, OsString},
    fmt, fs,
    io::{ErrorKind, Read, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    ptr::null_mut,
    thread::sleep,
    time::{Duration, Instant},
};

const REQUEST: usize = 16 * 1024 * 1024;
const REPLY: u64 = 64 * 1024 * 1024;

/// The connection closed after the command was sent, so its outcome is unknown.
#[derive(Debug)]
pub struct Lost;

impl fmt::Display for Lost {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Lost contact with Helix Service. Check the chat before trying again.")
    }
}
impl std::error::Error for Lost {}

pub struct Link {
    root: PathBuf,
    service: PathBuf,
}

impl Link {
    pub fn new() -> Result<Self> {
        // The kernel reports real paths, so the installed link is resolved first.
        let app = std::env::current_exe()?.canonicalize()?;
        Ok(Self {
            root: root()?,
            service: app.with_file_name("helix-service"),
        })
    }

    pub fn bundle(&self) -> Result<&Path> {
        self.service
            .ancestors()
            .nth(3)
            .filter(|path| path.join("Contents/Info.plist").is_file())
            .context("Run this command from an installed copy of Helix.")
    }

    /// Read from a service that is already running. Following a task must not
    /// restart a service the owner stopped or one an update is replacing.
    pub fn read(&self, cmd: &str, args: Value) -> Result<Value> {
        let socket = UnixStream::connect(self.socket()).map_err(|_| Lost)?;
        self.exchange(socket, cmd, args)
    }

    /// Start the service if it is not running. A command is sent only once.
    pub fn send(&self, cmd: &str, args: Value) -> Result<Value> {
        // A stopping service closes its socket up to seven seconds before it
        // lets a new one start.
        let end = Instant::now() + Duration::from_secs(15);
        let mut child: Option<(libc::pid_t, Instant)> = None;
        let socket = loop {
            match UnixStream::connect(self.socket()) {
                Ok(socket) => break socket,
                Err(error)
                    if !matches!(
                        error.kind(),
                        ErrorKind::NotFound | ErrorKind::ConnectionRefused
                    ) =>
                {
                    return Err(error).context("Couldn't reach Helix Service.");
                }
                Err(_) => {}
            }
            ensure!(Instant::now() < end, "Helix Service did not start.");
            let starting = child.is_some_and(|(pid, at)| {
                // SAFETY: pid is the child this loop spawned. WNOHANG never
                // blocks and waitpid accepts null when we need no exit status.
                let result = unsafe { libc::waitpid(pid, null_mut(), libc::WNOHANG) };
                // On a signal, probe again on the next iteration instead of
                // launching a second service while the first is starting.
                let running = result == 0
                    || (result < 0
                        && std::io::Error::last_os_error().kind() == ErrorKind::Interrupted);
                running || at.elapsed() < Duration::from_secs(1)
            });
            if !starting {
                child = Some((self.launch()?, Instant::now()));
            }
            sleep(Duration::from_millis(100));
        };
        self.exchange(socket, cmd, args)
    }

    fn exchange(&self, mut socket: UnixStream, cmd: &str, args: Value) -> Result<Value> {
        self.verify(&socket)?;
        if cmd != "thread.wait" {
            socket.set_read_timeout(Some(Duration::from_secs(45)))?;
        }
        socket.set_write_timeout(Some(Duration::from_secs(45)))?;
        let id = uuid::Uuid::new_v4().to_string();
        let mut request = serde_json::to_vec(&json!({"cmd":cmd,"args":args,"id":id}))?;
        request.push(b'\n');
        ensure!(request.len() <= REQUEST, "This request is too large.");
        socket.write_all(&request).map_err(|_| Lost)?;
        let mut reply = Vec::new();
        socket
            .take(REPLY)
            .read_to_end(&mut reply)
            .map_err(|_| Lost)?;
        if reply.pop() != Some(b'\n') {
            return Err(Lost.into());
        }
        let mut reply: Value = serde_json::from_slice(&reply).map_err(|_| Lost)?;
        if reply["ok"] != true {
            bail!(
                "{}",
                reply["error"]
                    .as_str()
                    .unwrap_or("The service declined this request.")
            );
        }
        Ok(reply["data"].take())
    }

    /// Start the service as macOS starts the app: without this shell's
    /// variables and open files, and answerable to macOS for its own
    /// permissions. It serves every later task, not just this command.
    fn launch(&self) -> Result<libc::pid_t> {
        let home = std::env::home_dir().unwrap_or_else(|| "/".into());
        self.launch_from(&home)
    }

    fn launch_from(&self, home: &Path) -> Result<libc::pid_t> {
        // SAFETY: the Darwin responsibility setter takes the address of a
        // spawn attribute handle and an int flag, returning an int status.
        unsafe extern "C" {
            fn responsibility_spawnattrs_setdisclaim(
                attr: *mut libc::posix_spawnattr_t,
                disclaim: libc::c_int,
            ) -> libc::c_int;
        }
        ensure!(
            self.service.is_file(),
            "Run this command from an installed copy of Helix."
        );
        let program = CString::new(self.service.as_os_str().as_bytes())?;
        let home = CString::new(home.as_os_str().as_bytes())?;
        let vars = environment()?;
        let mut envp: Vec<_> = vars.iter().map(|var| var.as_ptr().cast_mut()).collect();
        envp.push(null_mut());
        let argv = [program.as_ptr().cast_mut(), null_mut()];
        let mut pid = 0;
        let mut spawn = Spawn::new().context("Couldn't prepare Helix Service.")?;
        // SAFETY: Spawn owns initialized attributes and file actions. All
        // C strings live through posix_spawn, argv and envp end with null,
        // and pid is writable. Each setup error stops before spawning.
        unsafe {
            check(libc::posix_spawnattr_setflags(
                &mut spawn.attr,
                libc::POSIX_SPAWN_CLOEXEC_DEFAULT as _,
            ))?;
            check(responsibility_spawnattrs_setdisclaim(&mut spawn.attr, 1))?;
            for fd in 0..3 {
                check(libc::posix_spawn_file_actions_addopen(
                    &mut spawn.actions,
                    fd,
                    c"/dev/null".as_ptr(),
                    libc::O_RDWR,
                    0,
                ))?;
            }
            check(libc::posix_spawn_file_actions_addchdir_np(
                &mut spawn.actions,
                home.as_ptr(),
            ))?;
            check(libc::posix_spawn(
                &mut pid,
                program.as_ptr(),
                &spawn.actions,
                &spawn.attr,
                argv.as_ptr(),
                envp.as_ptr(),
            ))
            .context("Couldn't start Helix Service.")?;
        }
        Ok(pid)
    }

    fn socket(&self) -> PathBuf {
        let path = self.root.join("control.sock");
        if path.as_os_str().len() <= 103 {
            return path;
        }
        let key = format!("{:x}", Sha256::digest(self.root.as_os_str().as_bytes()));
        let uid = helix_process::uid();
        format!("/private/tmp/helix-{uid}-{}/control.sock", &key[..16]).into()
    }

    fn verify(&self, socket: &UnixStream) -> Result<()> {
        // It may have exited right after accepting the connection.
        let uid = helix_process::peer_uid(socket).ok_or(Lost)?;
        let peer = helix_process::peer_executable(socket).ok_or(Lost)?;
        ensure!(
            uid == helix_process::effective_uid() && peer == self.service.as_os_str(),
            "Couldn't verify Helix Service. Check for another copy of Helix running on this Mac."
        );
        Ok(())
    }
}

// The POSIX spawn functions return the error number directly.
fn check(code: libc::c_int) -> std::io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(code))
    }
}

struct Spawn {
    attr: libc::posix_spawnattr_t,
    actions: libc::posix_spawn_file_actions_t,
}

impl Spawn {
    fn new() -> std::io::Result<Self> {
        let (mut attr, mut actions) = (null_mut(), null_mut());
        // SAFETY: each initializer receives writable storage for one handle.
        // If the second fails, only attr has been initialized and needs cleanup.
        unsafe {
            check(libc::posix_spawnattr_init(&mut attr))?;
            if let Err(error) = check(libc::posix_spawn_file_actions_init(&mut actions)) {
                libc::posix_spawnattr_destroy(&mut attr);
                return Err(error);
            }
        }
        Ok(Self { attr, actions })
    }
}

impl Drop for Spawn {
    fn drop(&mut self) {
        // SAFETY: new returned both initialized handles. No other owner can
        // destroy them and posix_spawn no longer borrows either one.
        unsafe {
            libc::posix_spawn_file_actions_destroy(&mut self.actions);
            libc::posix_spawnattr_destroy(&mut self.attr);
        }
    }
}

/// What launchd gives an app. The service reads the rest from a login shell.
fn environment() -> Result<Vec<CString>> {
    let mut names = vec!["HOME", "USER", "LOGNAME", "SHELL", "TMPDIR"];
    // Over SSH this is the remote agent, which goes away with the session.
    if std::env::var_os("SSH_CONNECTION").is_none() {
        names.push("SSH_AUTH_SOCK");
    }
    if cfg!(feature = "fixture") {
        names.extend(["HELIX_HOME", "HELIX_FIXTURE"]);
    }
    let mut vars = vec![CString::new("PATH=/usr/bin:/bin:/usr/sbin:/sbin")?];
    for name in names {
        if let Some(value) = std::env::var_os(name) {
            let mut var = OsString::from(name);
            var.push("=");
            var.push(value);
            vars.push(CString::new(var.into_vec())?);
        }
    }
    Ok(vars)
}

fn root() -> Result<PathBuf> {
    #[cfg(feature = "fixture")]
    let root = {
        ensure!(
            std::env::var("HELIX_FIXTURE").as_deref() == Ok("1"),
            "Set HELIX_FIXTURE=1 for this test-only build"
        );
        PathBuf::from(std::env::var_os("HELIX_HOME").context("Set HELIX_HOME")?)
    };
    #[cfg(not(feature = "fixture"))]
    let root = std::env::home_dir()
        .context("No login directory available")?
        .join("Library/Application Support/org.helix.desktop");
    fs::canonicalize(root).context("Open Helix once before using this command.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invalid_launch_directory_must_not_start_the_service_elsewhere() {
        let link = Link {
            root: "/".into(),
            service: "/usr/bin/true".into(),
        };
        let path = "/".repeat(libc::PATH_MAX as usize + 1);
        let result = link.launch_from(Path::new(&path));
        if let Ok(pid) = result {
            // SAFETY: this is the direct child we just started. No status is needed.
            unsafe { libc::waitpid(pid, null_mut(), 0) };
            panic!("ignored a failed spawn file action");
        }
        assert_eq!(
            result
                .unwrap_err()
                .downcast_ref::<std::io::Error>()
                .unwrap()
                .raw_os_error(),
            Some(libc::ENAMETOOLONG)
        );
    }
}
