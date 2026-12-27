//! Build the list of changes, diffs and digests from the same file contents.

use super::{
    CONFLICT, Change, Layout, MAX_CONTENT,
    access::{Kind, Meta},
    folded, hex,
    tree::{Tree, same_file, unread},
};
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

const MAX_FILES: usize = 5_000;
const MAX_FILE_DIFF: u64 = 512 * 1024;
const MAX_TOTAL_DIFF: usize = 4 * 1024 * 1024;

/// Paths whose content tools run without asking: hooks, build scripts,
/// editor tasks and shell environment files.
fn runs_code(rel: &Path, exec: bool) -> bool {
    let name = rel
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    exec || matches!(
        name.as_str(),
        "build.rs"
            | "Makefile"
            | "makefile"
            | "GNUmakefile"
            | "justfile"
            | "Justfile"
            | ".envrc"
            | "package.json"
            | ".pre-commit-config.yaml"
            | "setup.py"
            | "Cargo.toml"
            | "build.gradle"
            | "Podfile"
            | "pyproject.toml"
            | "Rakefile"
            | "Gemfile"
            | "mise.toml"
            | ".mise.toml"
            | ".tool-versions"
            | ".gitattributes"
            | ".gitmodules"
            | ".npmrc"
            | ".mcp.json"
            | "AGENTS.md"
            | "agents.md"
            | "AGENTS.override.md"
            | "agents.override.md"
            | "CLAUDE.md"
            | "claude.md"
            | "rust-toolchain"
            | "rust-toolchain.toml"
    ) || name.ends_with(".sh")
        || name.ends_with(".mk")
        // Editor, agent and CI folders at any depth.
        || rel.iter().any(|part| {
            matches!(
                folded(part).as_str(),
                ".vscode" | ".idea" | ".cargo" | ".husky" | ".helix" | ".claude" | ".cursor" | ".devcontainer" | ".github"
            )
        })
}

fn rel_string(rel: &Path) -> String {
    rel.to_string_lossy().into_owned()
}

/// Digest of the exact bytes and executable bit the owner reviews.
pub(super) fn digest(data: &[u8], exec: bool) -> String {
    let mut hasher = Sha256::new();
    hasher.update(Sha256::digest(data));
    hasher.update([u8::from(exec)]);
    hex(&hasher.finalize())
}

fn text_diff(rel: &str, old: &[u8], new: &[u8]) -> Option<String> {
    let (old, new) = (
        std::str::from_utf8(old).ok()?,
        std::str::from_utf8(new).ok()?,
    );
    let patch = diffy::create_patch(old, new).to_string();
    let body = patch.splitn(3, '\n').nth(2).unwrap_or("");
    Some(format!("--- a/{rel}\n+++ b/{rel}\n{body}"))
}

/// Every reviewable difference between `base` and `work`, and whether the
/// list was cut short.
pub fn changes(layout: &Layout) -> Result<(Vec<Change>, bool)> {
    let base = Tree::open(&layout.base)?;
    let work = Tree::open(&layout.work)?;
    let original = (layout.original.canonicalize().map_err(anyhow::Error::from))
        .and_then(|path| Tree::open(&path))
        .context("The project folder is missing")?;
    let (before, after) = (base.walk()?, work.walk()?);
    let unread = unread(&before, &after);
    let paths: BTreeSet<&PathBuf> = before.keys().chain(after.keys()).collect();
    let mut out = Vec::new();
    let mut diff_bytes = 0usize;
    let mut truncated = false;
    for rel in paths {
        let (b, w) = (before.get(rel), after.get(rel));
        let folder = |m: Option<&Meta>| m.is_some_and(|m| m.kind == Kind::Dir);
        if (folder(b) && folder(w)) || unread.iter().any(|d| d != rel && rel.starts_with(d)) {
            continue;
        }
        if let (Some(bm), Some(wm)) = (b, w)
            && bm.kind == wm.kind
            && (bm.same_stat(wm) || (bm.kind == Kind::Link && base.link(rel)? == work.link(rel)?))
        {
            continue;
        }
        let path = rel_string(rel);
        let mut change = Change {
            path: path.clone(),
            status: "modified",
            conflict: false,
            runs_code: runs_code(rel, w.is_some_and(Meta::exec)),
            applicable: false,
            diff: None,
            note: None,
            digest: "deleted".into(),
        };
        let link =
            b.is_some_and(|m| m.kind == Kind::Link) || w.is_some_and(|m| m.kind == Kind::Link);
        let special =
            b.is_some_and(|m| m.kind == Kind::Other) || w.is_some_and(|m| m.kind == Kind::Other);
        let closed = folder(b) || folder(w);
        if link || special || closed {
            if out.len() >= MAX_FILES {
                truncated = true;
                break;
            }
            change.status = if link { "symlink" } else { "binary" };
            change.digest = "unavailable".into();
            change.note = Some(if link {
                "Symbolic links are not applied. Create it yourself if you want it.".into()
            } else if closed {
                "This folder cannot be read, so its changes are not shown.".into()
            } else {
                "Special files are not applied.".into()
            });
            out.push(change);
            continue;
        }
        let fits = |m: Option<&Meta>| m.is_none_or(|m| m.size <= MAX_CONTENT);
        if !fits(b) || !fits(w) {
            if out.len() >= MAX_FILES {
                truncated = true;
                break;
            }
            change.digest = "unavailable".into();
            change.note = Some("Too large to review here. Copy it yourself after checking.".into());
            out.push(change);
            continue;
        }
        // Read each side once. The digest, the diff and the status all come
        // from these buffers, so the owner approves exactly what is shown.
        let old = b.map(|_| base.read(rel, MAX_CONTENT)).transpose()?;
        let new = match w {
            Some(_) => match work.read(rel, MAX_CONTENT) {
                Ok(data) => Some(data),
                // The job removed or replaced it while we looked.
                Err(_) => continue,
            },
            None => None,
        };
        let exec = w.is_some_and(Meta::exec);
        if let (Some(old), Some(new), Some(bm)) = (&old, &new, b)
            && old == new
            && bm.exec() == exec
        {
            continue;
        }
        if out.len() >= MAX_FILES {
            truncated = true;
            break;
        }
        if let Some(new) = &new {
            change.digest = digest(new, exec);
        }
        change.status = match (&old, &new) {
            (None, Some(_)) => "added",
            (Some(_), None) => "deleted",
            (Some(old), Some(new)) if old == new => "mode",
            _ => "modified",
        };
        match change.status {
            "deleted" => change.applicable = true,
            "mode" => {
                change.applicable = true;
                change.note = Some(if exec {
                    "Made executable. The content is unchanged.".into()
                } else {
                    "No longer executable. The content is unchanged.".into()
                });
            }
            _ if old.as_ref().is_some_and(|d| d.len() as u64 > MAX_FILE_DIFF)
                || new.as_ref().is_some_and(|d| d.len() as u64 > MAX_FILE_DIFF) =>
            {
                change.note = Some("Too large to show. Copy it yourself after checking.".into());
            }
            _ => {
                let empty = Vec::new();
                match text_diff(
                    &path,
                    old.as_ref().unwrap_or(&empty),
                    new.as_ref().unwrap_or(&empty),
                ) {
                    Some(diff) if diff_bytes + diff.len() <= MAX_TOTAL_DIFF => {
                        diff_bytes += diff.len();
                        change.diff = Some(diff);
                        change.applicable = true;
                    }
                    Some(_) => {
                        change.note = Some(
                            "Too many changes to show at once. Apply some and refresh.".into(),
                        );
                    }
                    None => {
                        change.status = "binary";
                        change.note = Some(
                            "Binary files are not applied. Copy it yourself after checking.".into(),
                        );
                    }
                }
            }
        }
        // The owner may have edited the original since the copy was made.
        let same = original.meta(rel).and_then(|current| match (b, &current) {
            (None, None) => Ok(true),
            (Some(bm), Some(om)) => same_file(&base, bm, &original, om, rel),
            _ => Ok(false),
        });
        change.conflict = !matches!(same, Ok(true));
        if change.conflict {
            change.applicable = false;
            change.note = Some(match same {
                Ok(_) => CONFLICT.into(),
                Err(error) => format!("The original cannot be read: {error}"),
            });
        }
        out.push(change);
    }
    Ok((out, truncated))
}
