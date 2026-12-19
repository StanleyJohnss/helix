//! This executable runs *inside* Seatbelt. It accepts no project root,
//! credentials, output file, service socket or run identifiers.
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
    // The forbidden metadata probe is only a startup assertion. Process
    // isolation comes from the policy installed by sandbox-exec before exec.
    ensure!(
        unsafe { libc::getpgrp() == libc::getpid() && libc::getppid() == parent }
            && parent > 1
            && std::fs::metadata("/private/etc/hosts")
                .is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied),
        "Refusing to run without project isolation"
    );
    // macOS has no Linux-style parent-death signal. Reap this group on an
    // abrupt service exit, without looking up any persisted PID.
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_millis(250));
            // SAFETY: getppid observes this child's parent. The process is its
            // own group leader and the sandbox prohibits leaving that group.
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
    io::stdin()
        .take(1024 * 1024 + 1)
        .read_to_string(&mut input)?;
    ensure!(input.len() <= 1024 * 1024, "Job input exceeds 1 MiB");
    match op.as_str() {
        "code" => code::run(&input)?,
        "patch" => println!("{}", local::patch(&input)?),
        "image" => local::image(&input)?,
        "wait_file" => local::wait_file(&input)?,
        _ => bail!("Unknown worker operation"),
    }
    Ok(0)
}

fn bash() -> Command {
    // The initial NUL-terminated script is consumed before interactive input,
    // keeping model-supplied text out of the process list.
    let mut bash = Command::new("/bin/bash");
    bash.args([
        "--noprofile",
        "--norc",
        "-e",
        "-o",
        "pipefail",
        "-c",
        r#"IFS= read -r -d '' helix_script && eval -- "$helix_script""#,
    ]);
    bash
}
