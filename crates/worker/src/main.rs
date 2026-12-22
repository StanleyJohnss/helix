//! Run a job in a process group supervised by the Helix service.
mod code;
mod local;

use anyhow::{Context, Result, bail, ensure};
use std::{
    env,
    io::{self, Read},
    os::unix::process::ExitStatusExt,
    process::{Command, ExitCode},
    thread,
    time::Duration,
};

fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<u8> {
    let op = env::args().nth(1).context("Use Helix to start a worker")?;
    let parent = env::args()
        .nth(2)
        .context("Missing supervisor")?
        .parse::<libc::pid_t>()?;
    // SAFETY: these calls only inspect the supervisor and process group.
    ensure!(
        parent > 1 && unsafe { libc::getpgrp() == libc::getpid() && libc::getppid() == parent },
        "Run the worker under the Helix service"
    );
    // macOS has no Linux-style parent-death signal. Reap this group on an
    // abrupt service exit, without looking up any persisted PID.
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_millis(250));
            // SAFETY: getppid observes this child's parent. The process is its
            // own group leader. Signal only processes still in this group.
            if unsafe { libc::getppid() } != parent {
                unsafe { libc::kill(0, libc::SIGKILL) };
                std::process::exit(1);
            }
        }
    });

    // Route textual output through one pipe, preserving write order. Image
    // jobs keep stderr separate for metadata and decode failures.
    if op != "image" && unsafe { libc::dup2(libc::STDOUT_FILENO, libc::STDERR_FILENO) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    if op == "bash" {
        // The shell owns graceful signal handling. Caught signals reset on
        // exec, so its own traps work and the supervisor can return its status.
        extern "C" fn defer_to_shell(_: libc::c_int) {}
        for signal in [libc::SIGINT, libc::SIGTERM] {
            let handler = defer_to_shell as *const () as libc::sighandler_t;
            if unsafe { libc::signal(signal, handler) } == libc::SIG_ERR {
                return Err(io::Error::last_os_error().into());
            }
        }
        let status = bash().status().context("Starting Bash")?;
        if let Some(signal @ (libc::SIGINT | libc::SIGTERM)) = status.signal() {
            unsafe {
                libc::signal(signal, libc::SIG_DFL);
                libc::raise(signal);
            }
        }
        return Ok(status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)) as u8);
    }

    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    match op.as_str() {
        "code" => code::run(&input)?,
        "patch" => println!("{}", local::patch(&input)?),
        "image" => local::image(&input)?,
        "wait_file" => local::wait_file(&input)?,
        "fetch" => return fetch(&input),
        _ => bail!("Unknown worker operation"),
    }
    Ok(0)
}

/// Download a project's dependencies without running any of its code.
/// Cargo runs from the private HOME so the project's own `.cargo/config`,
/// which can name programs to run, is never read.
fn fetch(input: &str) -> Result<u8> {
    let (mode, snapshot) = input.split_once('\0').context("Invalid fetch request")?;
    let snapshot = std::path::Path::new(snapshot);
    let home = env::var_os("HOME").context("Missing HOME")?;
    let mut cargo = Command::new("cargo");
    cargo.arg("fetch");
    if mode == "locked" {
        cargo.arg("--locked");
    }
    let status = cargo
        .arg("--manifest-path")
        .arg(snapshot.join("Cargo.toml"))
        .current_dir(home)
        .env_remove("CARGO_NET_GIT_FETCH_WITH_CLI")
        .status()
        .context("Starting cargo")?;
    // Keep the lock file cargo resolved, so offline builds use the same set.
    // Relative to the project: the sandbox cannot read the folder itself.
    if status.success() {
        let lock = std::fs::read(snapshot.join("Cargo.lock"))?;
        if std::fs::read("Cargo.lock").ok().as_deref() != Some(&lock[..]) {
            std::fs::write("Cargo.lock", lock)?;
        }
    }
    Ok(status.code().unwrap_or(1) as u8)
}

fn bash() -> Command {
    // The initial NUL-terminated script is consumed before interactive input,
    // keeping model-supplied text out of the process list.
    let mut bash = Command::new("bash");
    bash.args([
        "-e",
        "-o",
        "pipefail",
        "-c",
        r#"IFS= read -r -d '' helix_script && eval -- "$helix_script""#,
    ]);
    bash
}
