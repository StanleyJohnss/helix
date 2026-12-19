//! Native process entry point. The service has a separate lifetime.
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
    // SAFETY: The linked AppKit module exports this C ABI and requires main-thread execution.
    std::process::exit(unsafe { helix_main() });
}
