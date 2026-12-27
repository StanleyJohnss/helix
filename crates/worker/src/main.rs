//! Run a job in a process group supervised by the Helix service.
mod code;
mod events;
mod local;

use anyhow::{Context, Result, bail, ensure};
use std::{
    env,
    io::{self, Read},
    os::unix::process::ExitStatusExt,
    process::{Command, ExitCode},
    thread,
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
    ensure!(
        // SAFETY: these calls only read the current process group and IDs.
        parent > 1 && unsafe { libc::getpgrp() == libc::getpid() && libc::getppid() == parent },
        "Run the worker under the Helix service"
    );
    let supervisor = events::Events::new()?;
    supervisor
        .watch_exit(parent)
        .context("Watching the Helix service")?;
    // Close the registration race, including reuse of a departed parent's PID.
    ensure!(
        // SAFETY: getppid reads only the caller's parent ID.
        unsafe { libc::getppid() } == parent,
        "Supervisor exited"
    );
    thread::spawn(move || {
        // The queue watches only this supervisor's exit. Do not leave an
        // unmanaged job behind if the monitor itself fails.
        let _ = supervisor.wait(None);
        // SAFETY: the worker is the group leader. Signal only the current
        // group, never a PID loaded from disk.
        unsafe { libc::kill(0, libc::SIGKILL) };
        std::process::exit(1);
    });

    // Route textual output through one pipe, preserving write order. Image
    // jobs keep stderr separate for metadata and decode failures.
    // SAFETY: the supervisor supplied both pipes. dup2 atomically replaces
    // stderr before any user code runs, leaving both standard fds open.
    if op != "image" && unsafe { libc::dup2(libc::STDOUT_FILENO, libc::STDERR_FILENO) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    if op == "bash" {
        // The shell owns graceful signal handling. Caught signals reset on
        // exec, so its own traps work and the supervisor can return its status.
        extern "C" fn defer_to_shell(_: libc::c_int) {}
        for signal in [libc::SIGINT, libc::SIGTERM] {
            let handler = defer_to_shell as *const () as libc::sighandler_t;
            // SAFETY: the C handler has static lifetime and performs no work.
            if unsafe { libc::signal(signal, handler) } == libc::SIG_ERR {
                return Err(io::Error::last_os_error().into());
            }
        }
        let status = bash().status().context("Starting Bash")?;
        if let Some(signal @ (libc::SIGINT | libc::SIGTERM)) = status.signal() {
            // SAFETY: signal is INT or TERM. Restore the system disposition
            // before raising the same signal on this process.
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
        "fetch" => return fetch(),
        _ => bail!("Unknown worker operation"),
    }
    Ok(0)
}

/// Start Cargo outside the project so it skips project-specific config.
fn fetch() -> Result<u8> {
    let manifest = env::current_dir()?.join("Cargo.toml");
    let home = env::var_os("HOME").context("Missing HOME")?;
    let status = Command::new("cargo")
        .arg("fetch")
        .arg("--manifest-path")
        .arg(manifest)
        .current_dir(home)
        .env_remove("CARGO_NET_GIT_FETCH_WITH_CLI")
        .status()
        .context("Starting cargo")?;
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
