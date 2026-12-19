use anyhow::{Result, bail};
use std::path::Path;

fn main() -> Result<()> {
    // Updater staging directories, handoff files and signing keys belong to the current user.
    unsafe {
        libc::umask(0o077);
    }
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [cmd] if cmd == "--apply" => helix_updater::apply()?,
        [cmd, dir] if cmd == "key" => println!("{}", helix_updater::public_key(Path::new(dir))?),
        [cmd, dir, app, feed] if cmd == "stage" => {
            helix_updater::stage(Path::new(dir), Path::new(app), Path::new(feed))?
        }
        _ => bail!("Expected key DIRECTORY or stage DIRECTORY Helix.app Updates."),
    }
    Ok(())
}
