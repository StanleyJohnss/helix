use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};

/// Resolve `relative` under `root`, following every symlink, and require the
/// final target to stay inside the canonical root. Intermediate links, links
/// to outside directories and dangling links are all rejected.
pub fn resolve_within(root: &Path, relative: &Path) -> Result<PathBuf> {
    let root = root.canonicalize().context("Cannot resolve the root")?;
    let target = root
        .join(relative)
        .canonicalize()
        .context("Cannot resolve the path")?;
    ensure!(
        target.starts_with(&root),
        "Path resolves outside the allowed directory"
    );
    Ok(target)
}
