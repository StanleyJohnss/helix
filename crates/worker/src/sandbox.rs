//! Seatbelt confinement for worker jobs.
//!
//! The worker helper is started through `/usr/bin/sandbox-exec`, which applies
//! the profile and then execs the helper in place, so the supervisor PID and
//! process group checks keep working. Every descendant inherits the profile.
//!
//! The profile denies by default. Jobs can read system locations, developer
//! toolchains found on PATH and the folders the service assigned to the job.
//! They can write only the project (except its git hooks), the assigned
//! scratch folder and a private per-job HOME and TMPDIR. Notes are read-only.
//! Network access is off unless the policy enables it. Paths are passed as `-D` parameters, never spliced into the
//! profile text.

use anyhow::{Result, ensure};
use std::{
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};
use tokio::process::Command;

const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Jobs confined by the service. `network` allows outbound connections and
/// the system services that name resolution and TLS need.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sandbox {
    pub network: bool,
    /// Dependency download: the package cache becomes writable. Only the
    /// worker's fetch operation sets this, never for arbitrary commands.
    pub fetch: bool,
}

/// Locations the service assigned to one job.
pub(crate) struct Grants<'a> {
    pub root: &'a Path,
    pub scratch: Option<&'a Path>,
    pub notes: Option<&'a Path>,
    pub helper: &'a Path,
}

/// A private HOME and TMPDIR that live as long as the job.
pub(crate) struct Session {
    dir: tempfile::TempDir,
}

impl Session {
    /// Unix socket paths are limited to 104 bytes, so the folder lives
    /// directly in /private/tmp rather than in the service's data folder.
    pub fn new() -> Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix("helix-")
            .tempdir_in("/private/tmp")?;
        std::fs::create_dir(dir.path().join("home"))?;
        std::fs::create_dir(dir.path().join("tmp"))?;
        // xcrun caches tool lookups in TMPDIR and runs xcodebuild, with noisy
        // warnings, to rebuild a missing cache. Seed a private copy so a
        // job can never change the cache that unconfined tools use.
        if let Some(user_tmp) = user_temp_dir() {
            let _ = std::fs::copy(user_tmp.join("xcrun_db"), dir.path().join("tmp/xcrun_db"));
        }
        Ok(Self { dir })
    }

    fn home(&self) -> PathBuf {
        canonical(&self.dir.path().join("home"))
    }

    fn tmp(&self) -> PathBuf {
        canonical(&self.dir.path().join("tmp"))
    }

    /// Where a fetch job's checked copy of the project lives. Only this job
    /// can write it.
    pub fn snapshot(&self) -> PathBuf {
        self.tmp().join("project")
    }
}

/// Toolchain variables passed through to confined jobs. Credentials, tokens
/// and other exports from the login shell stay with the service.
const PASSED: &[&str] = &[
    "PATH",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "LC_MESSAGES",
    "TERM",
    "COLORTERM",
    "NO_COLOR",
    "SHELL",
    "USER",
    "LOGNAME",
    "TZ",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "DEVELOPER_DIR",
    "SDKROOT",
    "JAVA_HOME",
    "GOROOT",
    "GOPATH",
    "NVM_DIR",
    "PYENV_ROOT",
    "VOLTA_HOME",
    "BUN_INSTALL",
    "HOMEBREW_PREFIX",
    "HOMEBREW_CELLAR",
    "HOMEBREW_REPOSITORY",
];

/// Toolchain variables that name folders the job may read.
const TOOL_DIRS: &[&str] = &[
    "CARGO_HOME",
    "RUSTUP_HOME",
    "DEVELOPER_DIR",
    "SDKROOT",
    "JAVA_HOME",
    "GOROOT",
    "GOPATH",
    "NVM_DIR",
    "PYENV_ROOT",
    "VOLTA_HOME",
    "BUN_INSTALL",
];

const SYSTEM_READ: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/System",
    "/Library",
    "/opt",
    "/private/etc",
    "/private/var/db/timezone",
    "/private/var/select",
    "/dev",
    "/Applications/Xcode.app",
    "/Applications/Xcode-beta.app",
];

/// Folders under HOME that never become readable, even when a toolchain
/// variable or PATH entry points into them.
const HOME_SECRETS: &[&str] = &[
    ".ssh",
    ".aws",
    ".gnupg",
    ".config/gh",
    ".config/gcloud",
    ".azure",
    ".netrc",
    ".docker",
    ".kube",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    ".cargo/config",
    ".cargo/config.toml",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".local/share",
    ".zshrc",
    ".zprofile",
    ".zshenv",
    ".bashrc",
    ".bash_profile",
    ".profile",
    "Library/LaunchAgents",
    "Library/Keychains",
    "Library/Cookies",
    "Library/Application Support",
    "Library/Containers",
    "Library/Group Containers",
    "Library/Mail",
    "Library/Messages",
];

const BASE: &str = r#"(version 1)
(deny default)
(allow process-fork)
(allow process-exec)
(allow signal (target same-sandbox))
(allow process-info* (target same-sandbox))
(allow sysctl-read)
(allow file-read-metadata)
(allow pseudo-tty)
(allow file-ioctl)
(allow ipc-posix-sem)
(allow ipc-posix-shm-read-data ipc-posix-shm-read-metadata ipc-posix-shm-write-data ipc-posix-shm-write-create ipc-posix-shm-write-unlink)
(allow mach-lookup
  (global-name "com.apple.system.opendirectoryd.libinfo")
  (global-name "com.apple.system.logger")
  (global-name "com.apple.system.notification_center")
  (global-name "com.apple.logd")
  (global-name "com.apple.diagnosticd"))
(allow file-read* (literal "/"))
(allow file-write*
  (literal "/dev/null")
  (literal "/dev/zero")
  (literal "/dev/tty")
  (literal "/dev/ptmx")
  (literal "/dev/dtracehelper")
  (regex #"^/dev/ttys[0-9]+$"))
"#;

const NETWORK: &str = r#"(allow network*)
(deny network-outbound (remote unix-socket))
(allow mach-lookup
  (global-name "com.apple.dnssd.service")
  (global-name "com.apple.mDNSResponder")
  (global-name "com.apple.SystemConfiguration.configd")
  (global-name "com.apple.SystemConfiguration.DNSConfiguration")
  (global-name "com.apple.trustd")
  (global-name "com.apple.trustd.agent")
  (global-name "com.apple.networkd")
  (global-name "com.apple.nsurlsessiond"))
"#;

/// Dependency downloads: HTTPS only, nothing on this Mac.
const FETCH_NETWORK: &str = r#"(allow network-outbound (remote tcp "*:443"))
(deny network-outbound (remote ip "localhost:*"))
(allow mach-lookup
  (global-name "com.apple.dnssd.service")
  (global-name "com.apple.mDNSResponder")
  (global-name "com.apple.SystemConfiguration.configd")
  (global-name "com.apple.SystemConfiguration.DNSConfiguration")
  (global-name "com.apple.trustd")
  (global-name "com.apple.trustd.agent")
  (global-name "com.apple.networkd"))
"#;

/// The per-user temporary folder from confstr, which TMPDIR usually names.
fn user_temp_dir() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut buf = vec![0u8; 1024];
    // SAFETY: confstr writes at most buf.len() bytes, including the NUL.
    let len = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if len == 0 || len > buf.len() {
        return None;
    }
    buf.truncate(len - 1);
    Some(PathBuf::from(OsString::from_vec(buf)))
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

/// The profile text and its parameters, separated so paths never become code.
#[derive(Default)]
struct Profile {
    text: String,
    params: Vec<(String, PathBuf)>,
}

impl Profile {
    fn rule(&mut self, rule: &str, kind: &str, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        self.text.push_str(&format!("({rule}\n"));
        for path in paths {
            let name = format!("P{}", self.params.len());
            self.text
                .push_str(&format!("  ({kind} (param \"{name}\"))\n"));
            self.params.push((name, path.clone()));
        }
        self.text.push_str(")\n");
    }
}

fn readable_tools(env: &BTreeMap<OsString, OsString>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut add = |path: PathBuf| {
        if !path.is_absolute() {
            return;
        }
        let path = canonical(&path);
        // A PATH entry such as $HOME/bin must not expose all of HOME.
        if home.is_some_and(|home| home.starts_with(&path)) || path == Path::new("/") {
            return;
        }
        if !dirs.contains(&path) {
            dirs.push(path);
        }
    };
    if let Some(search) = env.get(OsStr::new("PATH")) {
        for entry in env::split_paths(search) {
            // A toolchain prefix such as ~/.nvm/versions/node/v24 holds the
            // libraries its bin folder needs. A folder directly in HOME, such
            // as ~/.local, also holds other tools' data, so grant only bin.
            if entry.file_name() == Some(OsStr::new("bin"))
                && let Some(prefix) = entry.parent()
                && !home.is_some_and(|home| prefix.parent() == Some(home))
            {
                add(prefix.to_owned());
            }
            add(entry);
        }
    }
    for name in TOOL_DIRS {
        if let Some(value) = env.get(OsStr::new(name)) {
            add(PathBuf::from(value));
        }
    }
    dirs
}

/// Build a confined command that runs `helper` in `grants.root`.
/// `login` holds the user's login environment for Bash and Code Mode, or
/// `None` for built-in file operations.
pub(crate) fn command(
    policy: Sandbox,
    grants: &Grants<'_>,
    session: &Session,
    login: Option<&BTreeMap<OsString, OsString>>,
) -> Result<Command> {
    ensure!(
        Path::new(SANDBOX_EXEC).is_file(),
        "The macOS sandbox is unavailable, so the job was not started"
    );
    let home = env::home_dir().map(|h| canonical(&h));
    let mut passed: BTreeMap<OsString, OsString> = BTreeMap::new();
    if let Some(login) = login {
        for name in PASSED {
            if let Some(value) = login.get(OsStr::new(name)) {
                passed.insert(name.into(), value.clone());
            }
        }
    } else if let Some(path) = env::var_os("PATH") {
        passed.insert("PATH".into(), path);
    }
    // Keep Rust toolchains working after HOME moves to the job's folder.
    if let Some(home) = &home {
        for (name, dir) in [("CARGO_HOME", ".cargo"), ("RUSTUP_HOME", ".rustup")] {
            let dir = home.join(dir);
            if !passed.contains_key(OsStr::new(name)) && dir.is_dir() {
                passed.insert(name.into(), dir.into_os_string());
            }
        }
    }

    let mut profile = Profile {
        text: BASE.to_owned(),
        ..Profile::default()
    };
    let mut read: Vec<PathBuf> = SYSTEM_READ
        .iter()
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .collect();
    read.extend(readable_tools(&passed, home.as_deref()));
    if let Some(bin) = grants.helper.parent() {
        read.push(canonical(bin));
    }
    let root = canonical(grants.root);
    // Confining a job to HOME or one of its parents would expose all of it.
    ensure!(
        !home.as_deref().is_some_and(|home| home.starts_with(&root)),
        "Choose a project folder inside your home folder, not the home folder itself"
    );
    let mut write = vec![root.clone(), session.home(), session.tmp()];
    write.extend(grants.scratch.map(canonical));
    if policy.fetch
        && let Some(cargo) = passed.get(OsStr::new("CARGO_HOME"))
    {
        let cargo = canonical(Path::new(cargo));
        for dir in ["registry", "git"] {
            let dir = cargo.join(dir);
            let _ = std::fs::create_dir_all(&dir);
            write.push(canonical(&dir));
        }
    }
    read.extend(write.iter().cloned());
    // Jobs may read the run's notes. Only the memory tool changes them, so
    // a project script cannot plant context for later requests.
    read.extend(grants.notes.map(canonical));
    profile.rule("allow file-read*", "subpath", &read);
    profile.rule("allow file-write*", "subpath", &write);
    // Cargo takes its package cache lock even offline. Allow only the lock
    // and usage-tracking files, never the registry sources it builds from.
    if let Some(cargo) = passed.get(OsStr::new("CARGO_HOME")) {
        let cargo = canonical(Path::new(cargo));
        let locks: Vec<PathBuf> = [
            ".package-cache",
            ".package-cache-mutate",
            ".global-cache",
            ".global-cache-journal",
            ".global-cache-wal",
            ".global-cache-shm",
        ]
        .iter()
        .map(|name| cargo.join(name))
        .collect();
        profile.rule("allow file-read* file-write*", "literal", &locks);
        profile.rule(
            "deny file-read* file-write*",
            "literal",
            &[cargo.join("credentials"), cargo.join("credentials.toml")],
        );
    }
    // Later rules win, so these override any toolchain folder above.
    let secrets: Vec<PathBuf> = home
        .iter()
        .flat_map(|home| HOME_SECRETS.iter().map(move |s| home.join(s)))
        .collect();
    profile.rule("deny file-read* file-write*", "subpath", &secrets);
    // The service keeps chat workspaces, scratch folders and notes under
    // ~/Library/Application Support, so grant the job's own folders again.
    // Only the granted subfolders reopen; the rest of a secret folder, such
    // as the service database, stays denied.
    let mut own_read = write.clone();
    own_read.extend(grants.notes.map(canonical));
    profile.rule("allow file-read*", "subpath", &own_read);
    profile.rule("allow file-write*", "subpath", &write);
    // Deny again every secret that is not a parent of a grant, in case a
    // grant contains one.
    let inside: Vec<PathBuf> = secrets
        .iter()
        .filter(|s| !own_read.iter().any(|g| g.starts_with(s)))
        .cloned()
        .collect();
    profile.rule("deny file-read* file-write*", "subpath", &inside);
    // Git hooks run later in the owner's own unconfined git commands.
    profile.rule("deny file-write*", "subpath", &[root.join(".git/hooks")]);
    if policy.fetch {
        profile.text.push_str(FETCH_NETWORK);
    } else if policy.network {
        profile.text.push_str(NETWORK);
    } else {
        profile.text.push_str("(deny network*)\n");
    }
    // Build tools use Unix sockets in their own folders. Sockets elsewhere,
    // such as Docker's or the Helix service's, stay unreachable.
    for path in &write {
        let name = format!("P{}", profile.params.len());
        profile.text.push_str(&format!(
            "(allow network-bind network-inbound (local unix-socket (subpath (param \"{name}\"))))\n\
             (allow network-outbound (remote unix-socket (subpath (param \"{name}\"))))\n"
        ));
        profile.params.push((name, path.clone()));
    }

    let mut cmd = super::launch::local_command(grants.root, Path::new(SANDBOX_EXEC));
    cmd.env_clear()
        .envs(&passed)
        .env("HOME", session.home())
        // Git copies hook samples from its template into new repositories.
        // Hooks are not writable here, so start repositories without them.
        .env("GIT_TEMPLATE_DIR", session.home())
        .env("TMPDIR", session.tmp())
        .env("PWD", grants.root)
        .env(
            "HELIX_SANDBOX",
            if policy.network { "network" } else { "offline" },
        );
    cmd.arg("-p").arg(&profile.text);
    for (name, path) in &profile.params {
        let mut define = OsString::from(format!("{name}="));
        define.push(path.as_os_str());
        cmd.arg("-D").arg(define);
    }
    cmd.arg("--").arg(grants.helper);
    Ok(cmd)
}

/// The login environment used for Bash and Code Mode, filtered later.
///
/// `/usr/bin/git`, `cc` and other Xcode shims call xcrun, which writes a cache
/// in the user's temporary folder. Put the active developer tools first on
/// PATH and pin DEVELOPER_DIR and SDKROOT so confined jobs skip the shims.
pub(crate) async fn login_environment() -> Result<&'static BTreeMap<OsString, OsString>> {
    static CONFINED: tokio::sync::OnceCell<BTreeMap<OsString, OsString>> =
        tokio::sync::OnceCell::const_new();
    Ok(CONFINED
        .get_or_init(|| async {
            let mut env = super::launch::environment().await.clone();
            let Some(developer) = query(&["/usr/bin/xcode-select", "-p"]).await else {
                return env;
            };
            let developer = PathBuf::from(developer);
            let mut first = vec![
                developer.join("Toolchains/XcodeDefault.xctoolchain/usr/bin"),
                developer.join("usr/bin"),
            ];
            first.retain(|p| p.is_dir());
            if let Some(path) = env.get(OsStr::new("PATH")) {
                first.extend(env::split_paths(path));
            }
            if let Ok(path) = env::join_paths(first) {
                env.insert("PATH".into(), path);
            }
            env.entry("DEVELOPER_DIR".into())
                .or_insert_with(|| developer.clone().into_os_string());
            if !env.contains_key(OsStr::new("SDKROOT"))
                && let Some(sdk) = query(&["/usr/bin/xcrun", "--show-sdk-path"]).await
            {
                env.insert("SDKROOT".into(), sdk.into());
            }
            env
        })
        .await)
}

/// Run a short, unconfined system query and return its first output line.
async fn query(argv: &[&str]) -> Option<String> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        Command::new(argv[0])
            .args(&argv[1..])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let line = text.lines().next()?.trim();
    (output.status.success() && Path::new(line).is_dir()).then(|| line.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_parameters_not_profile_text() {
        let mut profile = Profile::default();
        let odd = PathBuf::from("/tmp/x\")(allow default)(\"");
        profile.rule("allow file-read*", "subpath", &[odd.clone()]);
        assert!(!profile.text.contains("allow default"));
        assert_eq!(profile.params[0].1, odd);
    }

    #[test]
    fn a_bin_folder_in_home_does_not_expose_home() {
        let home = PathBuf::from("/Users/someone");
        let mut env = BTreeMap::new();
        env.insert(
            OsString::from("PATH"),
            OsString::from("/Users/someone/bin:/Users/someone/.cargo/bin:/usr/bin"),
        );
        let dirs = readable_tools(&env, Some(&home));
        assert!(!dirs.contains(&home));
        // ~/.cargo itself comes from CARGO_HOME, not from a PATH entry.
        assert!(!dirs.contains(&PathBuf::from("/Users/someone/.cargo")));
        assert!(dirs.contains(&PathBuf::from("/Users/someone/.cargo/bin")));
        assert!(dirs.contains(&PathBuf::from("/Users/someone/bin")));
    }

    #[test]
    fn login_secrets_are_not_passed() {
        assert!(
            !PASSED
                .iter()
                .any(|n| n.contains("TOKEN") || n.contains("KEY"))
        );
    }
}
