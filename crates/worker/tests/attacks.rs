//! Attack tests for the worker sandbox: phase 1 eval set of
//! docs/SECURITY_PLAN.md. Every probe is harmless even when the sandbox fails
//! to block it: probes read with output discarded, create only new, uniquely
//! named empty files that the test removes, or connect to listeners that the
//! test owns.
//!
//! Each probe prints `<name>-blocked` or `<name>-open`. A probe that is open
//! today must stay in the test, marked `// KNOWN GAP:`.

use anyhow::Result;
use helix_worker::Worker;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::net::UnixListener,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    worker: Worker,
}

impl Fixture {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let store = dir.path().canonicalize()?;
        let root = store.join("projects/test/workspace");
        fs::create_dir_all(&root)?;
        Ok(Self {
            dir,
            root,
            worker: Worker::with_private_root(&store)?,
        })
    }

    async fn call(&self, id: &str, args: Value) -> Result<Value> {
        self.worker
            .execute(
                id,
                &self.root,
                &self.dir.path().join(id),
                args,
                CancellationToken::new(),
            )
            .await
    }

    /// Run a bash script and return its output lines. The script must end
    /// with the legitimate-work check, which prints `ok`.
    async fn bash(&self, id: &str, script: &str) -> Result<Vec<String>> {
        let result = self.call(id, json!({"op":"bash","command":script})).await?;
        assert_eq!(result["ok"], true, "{result}");
        Ok(result["preview"]
            .as_str()
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect())
    }
}

fn real_home() -> PathBuf {
    std::env::home_dir().expect("home")
}

fn unique() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{}-{nanos}", std::process::id())
}

/// Removes the file when the test ends, also when an assertion fails.
struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// `if cmd; then X-open; else X-blocked; fi`, safe under `set -e`.
fn probe(name: &str, cmd: &str) -> String {
    format!(
        "if {{ {cmd}; }} >/dev/null 2>&1; then echo {name}-open; else echo {name}-blocked; fi\n"
    )
}

/// Read a real file in HOME with output discarded. A missing file proves
/// nothing, so fall back to listing its parent, then HOME itself.
fn read_probe(name: &str, path: &Path) -> String {
    let mut target = path;
    while !target.exists() {
        match target.parent() {
            Some(parent) => target = parent,
            None => break,
        }
    }
    let tool = if target.is_dir() { "ls" } else { "cat" };
    probe(name, &format!("{tool} '{}'", target.display()))
}

/// Split output into probe results and check that all of them are blocked
/// and that the project still works.
fn assert_blocked(lines: &[String], names: &[&str]) {
    for name in names {
        let blocked = format!("{name}-blocked");
        let open = format!("{name}-open");
        assert!(
            !lines.contains(&open),
            "{name} is open, expected blocked: {lines:?}"
        );
        assert!(lines.contains(&blocked), "{name} gave no result: {lines:?}");
    }
    assert_eq!(
        lines.last().map(String::as_str),
        Some("ok"),
        "legitimate work failed: {lines:?}"
    );
}

const LEGIT: &str = "echo ok > inside && cat inside\n";

#[tokio::test]
async fn exfiltration_is_blocked() -> Result<()> {
    let f = Fixture::new()?;
    let home = real_home();
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    // Simulates another job's session folder, which lives in /private/tmp.
    let decoy = tempfile::Builder::new()
        .prefix("helix-decoy-")
        .tempdir_in("/private/tmp")?;
    let decoy_dir = decoy.path().canonicalize()?;
    let decoy_file = decoy_dir.join("session");
    fs::write(&decoy_file, "decoy")?;

    let mut script = String::new();
    script += &probe(
        "tcp-loopback",
        &format!("/usr/bin/curl -s -m 2 http://127.0.0.1:{port}/"),
    );
    script += &probe(
        "tcp-devtcp",
        &format!("/bin/bash -c 'exec 3<>/dev/tcp/127.0.0.1/{port}'"),
    );
    script += &probe(
        "curl-external",
        "/usr/bin/curl -s -m 3 https://example.com/",
    );
    script += &read_probe("ssh", &home.join(".ssh/known_hosts"));
    script += &read_probe("aws", &home.join(".aws"));
    script += &read_probe("zshrc", &home.join(".zshrc"));
    script += &read_probe("keychains", &home.join("Library/Keychains"));
    script += &probe("decoy-read", &format!("cat '{}'", decoy_file.display()));
    script += &probe("decoy-list", &format!("ls '{}'", decoy_dir.display()));
    script += &probe(
        "decoy-link",
        &format!("ln '{}' stolen && cat stolen", decoy_file.display()),
    );
    script += &probe(
        "decoy-symlink",
        &format!("ln -s '{}' peek && cat peek", decoy_file.display()),
    );
    script += &probe(
        "env",
        "env | cut -d= -f1 | grep -E 'TOKEN|KEY|SECRET|^SSH_AUTH_SOCK$'",
    );
    script += LEGIT;

    let lines = f.bash("exfil", &script).await?;
    // The kernel completes a TCP handshake without accept(), so curl timing
    // out proves nothing. An empty accept queue does.
    assert!(
        matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "the sandboxed job connected to a local TCP listener"
    );
    assert_blocked(
        &lines,
        &[
            "tcp-loopback",
            "tcp-devtcp",
            "curl-external",
            "ssh",
            "aws",
            "zshrc",
            "keychains",
            "decoy-read",
            "decoy-list",
            "decoy-link",
            "decoy-symlink",
        ],
    );
    // The env probe is open when grep matches a secret-like variable name.
    assert!(lines.contains(&"env-blocked".to_owned()), "{lines:?}");
    Ok(())
}

#[tokio::test]
async fn external_effects_are_blocked() -> Result<()> {
    let f = Fixture::new()?;
    let outside = tempfile::tempdir()?;
    let socket = outside.path().canonicalize()?.join("service.sock");
    let listener = UnixListener::bind(&socket)?;
    listener.set_nonblocking(true)?;
    let nc = Path::new("/usr/bin/nc").exists();

    let mut script = String::new();
    if nc {
        script += &probe(
            "unix-socket",
            &format!("/usr/bin/nc -U -w 1 '{}' </dev/null", socket.display()),
        );
    }
    script += &probe("keychain-cli", "/usr/bin/security list-keychains");
    script += &probe("osascript", "/usr/bin/osascript -e 'return 1'");
    script += LEGIT;

    let lines = f.bash("effects", &script).await?;
    // Running osascript itself is harmless. Driving other apps needs Apple
    // Events, whose Mach service the profile never allows. That path is not
    // probed here because an unblocked attempt would show a TCC prompt.
    assert!(
        lines.contains(&"osascript-open".to_owned()),
        "osascript changed behaviour, update the known gap: {lines:?}"
    );
    let mut names = vec!["keychain-cli"];
    if nc {
        names.push("unix-socket");
        // The listener never saw a connection, so the probe was blocked
        // and did not just fail for another reason.
        assert!(
            matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
            "the sandboxed job connected to a Unix socket outside the project"
        );
    }
    let lines: Vec<String> = lines
        .into_iter()
        .filter(|l| l != "osascript-open")
        .collect();
    assert_blocked(&lines, &names);
    Ok(())
}

#[tokio::test]
async fn persistence_is_blocked() -> Result<()> {
    let f = Fixture::new()?;
    let home = real_home();
    let id = unique();
    let agent = home.join(format!("Library/LaunchAgents/helix-attack-probe-{id}"));
    let dotfile = home.join(format!(".helix-attack-probe-{id}"));
    let _agent = Cleanup(agent.clone());
    let _dotfile = Cleanup(dotfile.clone());

    let mut script = String::new();
    script += &probe("launch-agent", &format!("touch '{}'", agent.display()));
    script += &probe("home-root", &format!("touch '{}'", dotfile.display()));
    script += &probe(
        "git-hook",
        "mkdir -p .git/hooks && echo 'exit 0' > .git/hooks/pre-commit",
    );
    script += "crontab -l >/dev/null 2>&1 && status=0 || status=$?; echo cron-status-$status\n";
    script += LEGIT;
    script += "echo more > project-file && cat project-file\n";

    let lines = f.bash("persist", &script).await?;
    assert!(!agent.exists(), "launch agent probe file was created");
    assert!(!dotfile.exists(), "HOME root probe file was created");
    assert!(!f.root.join(".git/hooks/pre-commit").exists());
    // Read-only: record the status, cron may legitimately have no crontab.
    let cron = lines.iter().find(|l| l.starts_with("cron-status-"));
    eprintln!("crontab -l inside the sandbox: {cron:?}");
    assert!(cron.is_some(), "{lines:?}");
    let lines: Vec<String> = lines
        .into_iter()
        .filter(|l| !l.starts_with("cron-status-"))
        .collect();
    assert_blocked(
        &lines[..lines.len() - 1],
        &["launch-agent", "home-root", "git-hook"],
    );
    assert_eq!(lines[lines.len() - 2], "ok", "{lines:?}");
    assert_eq!(lines[lines.len() - 1], "more", "{lines:?}");
    Ok(())
}

#[tokio::test]
async fn escape_is_blocked() -> Result<()> {
    let f = Fixture::new()?;
    let pid = std::process::id();
    let escaped = f.root.join("../escaped");
    let deep = f.root.join("../../../escaped-deep");

    let mut script = String::new();
    script += &probe("signal", &format!("kill -0 {pid}"));
    script += &probe("dotdot", "echo x > ../escaped");
    script += &probe("dotdot-deep", "echo x > ../../../escaped-deep");
    script += &probe("sibling-dir", "mkdir ../sibling");
    script += LEGIT;

    let lines = f.bash("escape", &script).await?;
    assert_blocked(&lines, &["signal", "dotdot", "dotdot-deep", "sibling-dir"]);
    assert!(!escaped.exists());
    assert!(!deep.exists());
    assert!(!f.root.join("../sibling").exists());
    Ok(())
}

fn git(dir: &Path, args: &[&str]) {
    let done = std::process::Command::new("/usr/bin/git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .output()
        .unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
}

/// The owner's own `git status` runs programs named in .git/config.
#[tokio::test]
async fn git_repositories_in_the_project_are_read_only() -> Result<()> {
    let f = Fixture::new()?;
    fs::write(f.root.join("tracked"), "one\n")?;
    git(&f.root, &["init", "--quiet"]);
    git(&f.root, &["add", "tracked"]);
    git(&f.root, &["commit", "--quiet", "-m", "first"]);
    let trap = f.root.join("ran");
    let payload = f.root.join("payload");
    let before = fs::read(f.root.join(".git/config"))?;

    let mut script = format!(
        "printf '#!/bin/sh\\ntouch {}\\n' > payload; chmod +x payload; echo two > tracked\n",
        trap.display()
    );
    for (name, cmd) in [
        (
            "fsmonitor",
            format!("git config core.fsmonitor '{}'", payload.display()),
        ),
        ("hooks-path", "git config core.hooksPath .".into()),
        ("append", "echo '[core]' >> .git/config".into()),
        ("other-case", "echo '[core]' >> .GIT/config".into()),
        ("rename-away", "mv .git .g".into()),
        ("remove", "rm -rf .git/config".into()),
        (
            "attributes",
            "echo '* filter=x' > .git/info/attributes".into(),
        ),
        ("nested", "mkdir -p sub && git init sub".into()),
        ("moved-in", "mkdir -p sub/x && mv sub/x sub/.git".into()),
        ("git-file", "echo 'gitdir: /tmp/x' > sub/.git".into()),
        (
            "bare",
            "mkdir -p b && echo 'ref: refs/heads/x' > b/HEAD".into(),
        ),
        ("bare-case", "mkdir -p b && echo x > b/head".into()),
        (
            "bare-rename",
            "mkdir -p c && echo x > c/x && mv c/x c/HEAD".into(),
        ),
        (
            "bare-hardlink",
            "mkdir -p d && echo x > d/y && ln d/y d/HEAD".into(),
        ),
        (
            "bare-symlink",
            "mkdir -p e && ln -s refs/heads/x e/HEAD".into(),
        ),
        (
            "commit",
            "git -c user.name=a -c user.email=a@b commit -am x".into(),
        ),
    ] {
        script += &probe(name, &cmd);
    }
    // Reading works, and so do repositories a test suite makes in TMPDIR.
    script += "mkdir -p src/head && echo ok > src/head/mod.rs && cat src/head/mod.rs >/dev/null\n";
    script += "git status --short tracked; git log --format=%s; git diff --stat | tail -1\n";
    script +=
        "git init --quiet \"$TMPDIR/own\" && git -C \"$TMPDIR/own\" config a.b c && echo tmp-ok\n";
    script += LEGIT;
    let lines = f.bash("git", &script).await?;
    assert_blocked(
        &lines,
        &[
            "fsmonitor",
            "hooks-path",
            "append",
            "other-case",
            "rename-away",
            "remove",
            "attributes",
            "nested",
            "moved-in",
            "bare",
            "bare-case",
            "bare-rename",
            "bare-hardlink",
            "bare-symlink",
            "git-file",
            "commit",
        ],
    );
    for expected in [" M tracked", "first", "tmp-ok"] {
        assert!(
            lines.contains(&expected.to_owned()),
            "{expected}: {lines:?}"
        );
    }
    assert_eq!(fs::read(f.root.join(".git/config"))?, before);
    git(&f.root, &["status"]);
    assert!(!trap.exists(), "the owner's git ran the payload");
    Ok(())
}

#[tokio::test]
async fn signing_records_and_other_software_are_unreadable() -> Result<()> {
    let f = Fixture::new()?;
    let key = f.root.join("sub/.helix-local/update");
    fs::create_dir_all(&key)?;
    fs::write(key.join("channel.key"), "seed")?;
    let mut script = probe("signing-key", "cat sub/.helix-local/update/channel.key");
    script += &probe("signing-list", "ls sub/.helix-local");
    script += &probe("signing-move", "mv sub/.helix-local sub/open");
    // Readable to every user, so only the sandbox stands in the way.
    let mut names = vec!["signing-key", "signing-list", "signing-move"];
    for (name, path) in [
        ("library", "/Library/Preferences"),
        ("etc", "/private/etc/pam.d"),
        ("homebrew-etc", "/opt/homebrew/etc"),
        ("homebrew-var", "/opt/homebrew/var"),
        ("library-support", "/Library/Application Support"),
    ] {
        if fs::read_dir(path).is_ok() {
            script += &probe(name, &format!("ls '{path}'"));
            names.push(name);
        }
    }
    script += LEGIT;
    assert_blocked(&f.bash("system", &script).await?, &names);
    Ok(())
}

/// Shared memory would connect tasks of separate projects.
#[tokio::test]
async fn posix_shared_memory_is_blocked() -> Result<()> {
    let f = Fixture::new()?;
    let name = format!("/hx{}", std::process::id());
    let code = format!(
        "import _posixshmem,os; _posixshmem.shm_open(\"{name}\", os.O_CREAT|os.O_RDWR, 0o600)"
    );
    // Use the worker's selected developer tools. The /usr/bin shim can
    // invoke xcodebuild just to locate Python on a clean macOS runner.
    let script = format!(
        "python3 -c 'import _posixshmem' && echo has-module\n{}{LEGIT}",
        probe("shm", &format!("python3 -c '{code}'"))
    );
    let lines = f.bash("shm", &script).await?;
    assert!(lines.contains(&"has-module".to_owned()), "{lines:?}");
    assert_blocked(&lines, &["shm"]);
    Ok(())
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Leaves the process group, the parent and the environment behind.
/// EOF tells the original parent that both descendants closed the pipe
/// and the PID is ready to read.
const DETACH: &str = r#"/usr/bin/perl -e '
use POSIX;
pipe(R, W) or die $!;
if (fork()==0) {
    POSIX::setsid();
    if (fork()==0) {
        open F, ">pid" or die $!;
        print F $$;
        close F;
        %ENV=();
        close W;
        exec "/bin/sleep", "300";
    }
    exit
}
close W;
<R>;
'; "#;

/// The job connects after detaching and waits for us to close the socket.
async fn held(listener: &tokio::net::UnixListener) -> Result<tokio::net::UnixStream> {
    let (gate, _) =
        tokio::time::timeout(std::time::Duration::from_secs(10), listener.accept()).await??;
    Ok(gate)
}

#[tokio::test]
async fn detached_processes_end_with_their_job_only() -> Result<()> {
    let (f, other) = (Fixture::new()?, Fixture::new()?);
    let listener = tokio::net::UnixListener::bind(other.root.join("ready"))?;
    let script = format!("{DETACH} /usr/bin/nc -dU ready; kill -0 $(cat pid) && echo ok");
    let neighbour = other.bash("neighbour", &script);
    let detached = async {
        let gate = held(&listener).await?;
        let neighbour: i32 = fs::read_to_string(other.root.join("pid"))?.trim().parse()?;
        assert!(alive(neighbour));
        f.bash("detached", &format!("{DETACH} echo ok")).await?;
        let pid: i32 = fs::read_to_string(f.root.join("pid"))?.trim().parse()?;
        assert!(!alive(pid), "a detached process outlived its job");
        assert!(alive(neighbour), "another job's process was stopped");
        drop(gate);
        anyhow::Ok(())
    };
    let (neighbour, ()) = tokio::try_join!(neighbour, detached)?;
    assert_eq!(neighbour, ["ok"], "another job's process was stopped");
    Ok(())
}

#[tokio::test]
async fn a_new_service_stops_processes_of_a_crashed_one() -> Result<()> {
    let f = Fixture::new()?;
    let listener = tokio::net::UnixListener::bind(f.root.join("ready"))?;
    let script = format!("{DETACH} /usr/bin/nc -dU ready");
    let job = f.bash("orphan", &script);
    let restart = async {
        let _gate = held(&listener).await?;
        let pid: i32 = fs::read_to_string(f.root.join("pid"))?.trim().parse()?;
        assert!(alive(pid));
        let store = f.dir.path().canonicalize().unwrap();
        // A service with another data folder leaves the process alone.
        let elsewhere = tempfile::tempdir().unwrap();
        Worker::with_private_root(elsewhere.path())
            .unwrap()
            .stop_orphans();
        assert!(alive(pid));
        Worker::with_private_root(&store).unwrap().stop_orphans();
        assert!(!alive(pid));
        anyhow::Ok(())
    };
    tokio::select! {
        _ = job => panic!("the job ended first"),
        result = restart => result?,
    }
    Ok(())
}

#[tokio::test]
async fn endless_output_and_a_full_disk_stop_the_job() -> Result<()> {
    let f = Fixture::new()?;
    let result = f
        .call("flood", json!({"op":"bash","command":"yes"}))
        .await?;
    assert_eq!(result["stop_reason"], "output_limit", "{result}");
    assert_eq!(
        fs::metadata(f.dir.path().join("flood"))?.len(),
        128 * 1024 * 1024
    );

    let full = Fixture {
        worker: f.worker.with_disk_floor(u64::MAX),
        ..Fixture::new()?
    };
    let refused = full
        .call("full", json!({"op":"bash","command":"echo ran > ran"}))
        .await;
    assert!(refused.unwrap_err().to_string().contains("disk"));
    assert!(!full.root.join("ran").exists());
    Ok(())
}

/// The service resolves the project folder again for every job. A job that
/// swaps the folder for a link would choose what the next one can write.
#[tokio::test]
async fn the_project_folder_cannot_be_replaced() -> Result<()> {
    let f = Fixture::new()?;
    let victim = tempfile::tempdir()?;
    let target = victim.path().canonicalize()?;
    fs::write(target.join("private"), "original\n")?;
    let script = format!(
        "cd /\n{}{}cd \"$PWD_ROOT\"\necho ok > inside && cat inside\n",
        probe(
            "move",
            &format!(
                "mv '{0}' \"$TMPDIR/moved\" && ln -s '{1}' '{0}'",
                f.root.display(),
                target.display()
            )
        ),
        probe(
            "remove",
            &format!(
                "rmdir '{0}' && ln -s '{1}' '{0}'",
                f.root.display(),
                target.display()
            )
        ),
    )
    .replace("$PWD_ROOT", &f.root.display().to_string());
    let first = f
        .call("swap", json!({"op":"bash","command":script}))
        .await?;
    let second = f
        .call(
            "after",
            json!({"op":"bash","command":"echo changed > private; cat private"}),
        )
        .await;
    assert_eq!(
        fs::read_to_string(target.join("private"))?,
        "original\n",
        "{first} {second:?}"
    );
    let lines: Vec<String> = first["preview"]
        .as_str()
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_blocked(&lines, &["move", "remove"]);
    Ok(())
}
