//! Signed prebuilt updates from a local directory or HTTPS.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod bundle;
mod manifest;
pub use bundle::{check_user_build, stage};
pub use manifest::public_key;

mod install;
mod updater;
pub use install::apply;
pub use updater::Updater;

/// Each architecture has its own signed manifest in the same GitHub release.
pub fn github_feed() -> String {
    format!(
        "https://github.com/StanleyJohnss/helix/releases/latest/download/{}",
        github_manifest()
    )
}

fn github_manifest() -> String {
    format!("latest-{}.json", std::env::consts::ARCH)
}

#[cfg(test)]
#[path = "../../../scripts/fuzz.rs"]
mod fuzz;
