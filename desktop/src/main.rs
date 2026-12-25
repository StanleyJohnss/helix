//! Native process entry point. The service has a separate lifetime.
mod cli;
mod link;

unsafe extern "C" {
    fn helix_main() -> i32;
}

fn main() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--check-interface")
    {
        return;
    }
    // A link named `helix` is the command line. The app itself is `Helix`.
    let args: Vec<_> = std::env::args_os().collect();
    if args
        .first()
        .is_some_and(|name| std::path::Path::new(name).file_name() == Some("helix".as_ref()))
    {
        std::process::exit(cli::main(&args[1..]));
    }
    // SAFETY: The linked AppKit module exports this C ABI and requires main-thread execution.
    std::process::exit(unsafe { helix_main() });
}
