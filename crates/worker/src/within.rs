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

#[cfg(test)]
mod tests {
    use super::resolve_within;
    use std::{fs, os::unix::fs::symlink, path::Path};

    #[test]
    fn rejects_links_that_leave_the_root_and_keeps_inner_ones() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let (root, outside) = (base.join("root"), base.join("outside"));
        fs::create_dir_all(root.join("dir")).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("secret"), "x").unwrap();
        fs::write(root.join("dir/file"), "y").unwrap();
        symlink(outside.join("secret"), root.join("file_link")).unwrap();
        symlink(&outside, root.join("dir_link")).unwrap();
        symlink(outside.join("missing"), root.join("dangling")).unwrap();
        symlink("dir/file", root.join("inner")).unwrap();
        for bad in [
            "file_link",
            "dir_link/secret",
            "dangling",
            "../outside/secret",
        ] {
            assert!(resolve_within(&root, Path::new(bad)).is_err(), "{bad}");
        }
        assert_eq!(
            resolve_within(&root, Path::new("inner")).unwrap(),
            root.join("dir/file")
        );
    }
}
