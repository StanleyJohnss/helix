//! Local prebuilt updates, with an optional HTTPS channel using the same signing key.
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

#[cfg(test)]
#[path = "../../../scripts/fuzz.rs"]
mod fuzz;
