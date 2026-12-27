use anyhow::{Result, bail};
use std::path::Path;

fn main() -> Result<()> {
    // Updater staging directories, handoff files and signing keys belong to the current user.
    // SAFETY: only this process's mask changes, before creating files or threads.
    unsafe {
        libc::umask(0o077);
    }
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [cmd] if cmd == "--apply" => helix_updater::apply()?,
        [cmd] if cmd == "github-feed" => println!("{}", helix_updater::github_feed()),
        [cmd, dir] if cmd == "key" => println!("{}", helix_updater::public_key(Path::new(dir))?),
        [cmd, dir, app] if cmd == "check-user-build" => {
            println!(
                "{}",
                helix_updater::check_user_build(Path::new(dir), Path::new(app))?
            )
        }
        [cmd, dir, app, feed] if cmd == "stage" => {
            helix_updater::stage(Path::new(dir), Path::new(app), Path::new(feed))?
        }
        _ => bail!("Expected github-feed, key, check-user-build or stage."),
    }
    Ok(())
}
