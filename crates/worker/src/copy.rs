//! Working copies of project folders.
//!
//! For projects under review, jobs start in a clone. `base` is its initial
//! state and `work` is where jobs run. [`apply`] copies reviewed changes to
//! the original folder after checking the digest of the reviewed content.
//!
//! `work` is writable by jobs that may run while the owner reviews,
//! so every read inside it goes through directory descriptors opened with
//! `O_NOFOLLOW`, never through a path that a job could swap for a symlink.

mod access;
mod lifecycle;
mod replace;
mod review;
#[cfg(test)]
mod tests;
mod tree;

pub use lifecycle::{create, empty, remove, reset};
pub use review::changes;

use access::{Kind, open_parent, open_root};
use anyhow::{Context, Result, bail, ensure};
use replace::{Content, exchange, remove_file, write_file};
use review::digest;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    path::{Component, Path, PathBuf},
};
use tree::{Tree, same_file, unread};

/// Folders that hold build products, dependencies or Git internals. Their
/// changes are never shown or applied.
const SKIP: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".build",
    "DerivedData",
    "__pycache__",
    ".venv",
    SIGNING,
];
/// Helix's own build records. Older checkouts keep the update signing key
/// here, so it never enters a copy.
const SIGNING: &str = ".helix-local";

/// Larger files are never read, hashed or applied.
const MAX_CONTENT: u64 = 16 * 1024 * 1024;
const CONFLICT: &str = "Changed in the original since the copy was made.";

/// The three folders of one working copy.
#[derive(Clone, Debug)]
pub struct Layout {
    pub original: PathBuf,
    pub base: PathBuf,
    pub work: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    /// added, modified, deleted, mode, symlink or binary
    pub status: &'static str,
    pub conflict: bool,
    pub runs_code: bool,
    pub applicable: bool,
    pub diff: Option<String>,
    pub note: Option<String>,
    pub digest: String,
}

#[derive(Debug, Default)]
pub struct Applied {
    pub applied: Vec<String>,
    pub skipped: Vec<(String, String)>,
}

/// APFS and HFS+ usually ignore case and some invisible code points, so
/// `.Git` or `.g\u{200c}it` name the same folder as `.git`.
fn folded(name: &OsStr) -> String {
    name.to_string_lossy()
        .chars()
        .filter(|c| {
            !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
        .flat_map(char::to_lowercase)
        .collect()
}

fn skipped(name: &OsStr) -> bool {
    let name = folded(name);
    SKIP.iter().any(|s| s.to_lowercase() == name)
}

/// Check a relative path from the client: plain components only.
fn clean(path: &str) -> Result<PathBuf> {
    let rel = PathBuf::from(path);
    ensure!(
        !path.is_empty()
            && rel
                .components()
                .all(|c| matches!(c, Component::Normal(n) if !skipped(n))),
        "Invalid path"
    );
    Ok(rel)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Bring a copy without pending changes up to date with the original, file
/// by file. The copy's own `.git`, build products and dependencies stay, so
/// its history and caches survive. Call only while no job uses the copy.
pub fn refresh(layout: &Layout) -> Result<()> {
    let original = Tree::open(&layout.original.canonicalize()?)?;
    let base = Tree::open(&layout.base)?;
    let work = open_root(&layout.work)?;
    let (src, dst) = (original.walk()?, base.walk()?);
    let unread = unread(&src, &dst);
    let paths: BTreeSet<&PathBuf> = src.keys().chain(dst.keys()).collect();
    for rel in paths {
        if unread.iter().any(|dir| rel.starts_with(dir)) {
            continue;
        }
        match (src.get(rel), dst.get(rel)) {
            (Some(o), b) if o.kind == Kind::File && o.size <= MAX_CONTENT => {
                if let Some(b) = b
                    && same_file(&original, o, &base, b, rel)?
                {
                    continue;
                }
                let Ok(data) = original.read(rel, MAX_CONTENT) else {
                    continue;
                };
                // Work first: if it fails, base keeps the old state and the
                // file shows as a conflict instead of as an agent change.
                if write_file(&work, rel, &data, o.exec()).is_ok() {
                    write_file(&base.root, rel, &data, o.exec())?;
                }
            }
            (None, Some(b)) if b.kind == Kind::File => {
                let Ok(()) = remove_file(&work, rel) else {
                    continue;
                };
                remove_file(&base.root, rel)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Apply reviewed files to the original. Each entry pairs a path with the
/// digest the owner saw; a file that changed since then is skipped.
pub fn apply(layout: &Layout, files: &[(String, String)]) -> Result<Applied> {
    apply_scanned(layout, &changes(layout)?.0, files)
}

fn apply_scanned(
    layout: &Layout,
    current: &[Change],
    files: &[(String, String)],
) -> Result<Applied> {
    let by_path: BTreeMap<&str, &Change> = current.iter().map(|c| (c.path.as_str(), c)).collect();
    let work = Tree::open(&layout.work)?;
    let original = Tree::open(&layout.original.canonicalize()?)?;
    let base = Tree::open(&layout.base)?;
    // The scan and earlier files take time, and the owner may save meanwhile.
    let starting = |rel: &Path| -> Result<Option<Content>> {
        let old = match base.meta(rel)? {
            Some(meta) => Some(Content {
                size: meta.size,
                exec: meta.exec(),
                hash: base.hash(rel)?,
            }),
            None => None,
        };
        let same = match (&old, original.meta(rel)?) {
            (None, None) => true,
            (Some(old), Some(_)) => old.at(
                &open_parent(&original.root, rel, false)?,
                rel.file_name().context("Empty path")?,
            ),
            _ => false,
        };
        ensure!(same, CONFLICT);
        Ok(old)
    };
    let mut result = Applied::default();
    // Deletions first, so a file replaced by a folder of the same name works.
    let mut order: Vec<&(String, String)> = files.iter().collect();
    order.sort_by_key(|(path, _)| {
        by_path
            .get(path.as_str())
            .is_none_or(|c| c.status != "deleted")
    });
    for (path, digest) in order {
        let skip = |reason: &str| (path.clone(), reason.to_owned());
        let Ok(rel) = clean(path) else {
            result.skipped.push(skip("Invalid path"));
            continue;
        };
        let Some(change) = by_path.get(path.as_str()) else {
            result.skipped.push(skip("No longer changed"));
            continue;
        };
        if !change.applicable {
            result
                .skipped
                .push(skip(change.note.as_deref().unwrap_or("Not applicable")));
            continue;
        }
        if change.digest != *digest {
            result.skipped.push(skip("Changed since review; refresh"));
            continue;
        }
        let outcome = (|| -> Result<Result<()>> {
            // Read once and check these exact bytes against the review.
            let next = if change.status == "deleted" {
                ensure!(work.gone(&rel)?, "Changed since review; refresh");
                None
            } else {
                let meta = work.meta(&rel)?;
                let meta = meta.context("Changed since review; refresh")?;
                Some((work.read(&rel, MAX_CONTENT)?, meta.exec()))
            };
            if let Some((data, exec)) = &next {
                ensure!(
                    self::digest(data, *exec) == *digest,
                    "Changed since review; refresh"
                );
            }
            let old = starting(&rel)?;
            let dir = open_parent(&original.root, &rel, next.is_some())?;
            let name = rel.file_name().context("Empty path")?;
            let content = next.as_ref().map(|(data, exec)| (data.as_slice(), *exec));
            exchange(&dir, name, old.as_ref(), content)?;
            Ok(match content {
                Some((data, exec)) => write_file(&base.root, &rel, data, exec),
                None => remove_file(&base.root, &rel),
            })
        })();
        match outcome {
            Ok(recorded) => {
                // The original has the change; the file shows as a conflict
                // until the copy is reset.
                if let Err(error) = recorded {
                    eprintln!("Unable to record an applied file: {error:#}");
                }
                result.applied.push(path.clone());
            }
            Err(error) => result.skipped.push(skip(&error.to_string())),
        }
    }
    Ok(result)
}

/// Put reviewed files in the copy back to their starting state. The original
/// folder is not touched. A file that changed since the review is skipped.
pub fn discard(layout: &Layout, files: &[(String, String)]) -> Result<Applied> {
    let (current, _) = changes(layout)?;
    let by_path: BTreeMap<&str, &Change> = current.iter().map(|c| (c.path.as_str(), c)).collect();
    let base = Tree::open(&layout.base)?;
    let copy = Tree::open(&layout.work)?;
    let work = open_root(&layout.work)?;
    let mut result = Applied::default();
    for (path, digest) in files {
        let skip = |reason: &str| (path.clone(), reason.to_owned());
        let outcome = match (clean(path), by_path.get(path.as_str())) {
            (Err(_), _) => Err(skip("Invalid path")),
            (_, None) => Err(skip("No longer changed")),
            (_, Some(change)) if change.digest == "unavailable" => {
                Err(skip("This file can only be discarded with Discard All"))
            }
            (_, Some(change)) if change.digest != *digest => {
                Err(skip("Changed since review; refresh"))
            }
            (Ok(rel), Some(change)) => (|| -> Result<()> {
                // The scan takes time: check the bytes again before replacing them.
                let meta = copy.meta(&rel)?;
                match meta {
                    Some(meta) if change.status != "deleted" => {
                        let data = copy.read(&rel, MAX_CONTENT)?;
                        ensure!(
                            self::digest(&data, meta.exec()) == *digest,
                            "Changed since review; refresh"
                        );
                    }
                    None if change.status == "deleted" => {}
                    _ => bail!("Changed since review; refresh"),
                }
                match base.meta(&rel)? {
                    Some(meta) => {
                        let data = base.read(&rel, MAX_CONTENT)?;
                        write_file(&work, &rel, &data, meta.exec())
                    }
                    None => remove_file(&work, &rel),
                }
            })()
            .map_err(|e| skip(&e.to_string())),
        };
        match outcome {
            Ok(()) => result.applied.push(path.clone()),
            Err(skipped) => result.skipped.push(skipped),
        }
    }
    Ok(result)
}
