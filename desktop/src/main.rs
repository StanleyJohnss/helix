//! Native process entry point. The service has a separate lifetime.
use std::{os::unix::process::CommandExt, path::Path, process::Command};

// SAFETY: Application.swift exports helix_main with the C ABI, no arguments
// and an Int32 return value.
unsafe extern "C" {
    fn helix_main() -> i32;
}

fn main() -> std::io::Result<()> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--check-interface")
    {
        return Ok(());
    }
    // Older installations linked /usr/local/bin/helix to the GUI launcher.
    let mut args = std::env::args_os();
    if args
        .next()
        .is_some_and(|name| Path::new(&name).file_name() == Some("helix".as_ref()))
    {
        let cli = std::env::current_exe()?
            .canonicalize()?
            .with_file_name("helix-cli");
        return Err(Command::new(cli).args(args).exec());
    }
    // SAFETY: The linked AppKit module exports this C ABI and requires main-thread execution.
    std::process::exit(unsafe { helix_main() });
}
