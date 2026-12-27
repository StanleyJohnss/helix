//! Search verified evidence files and temporary copies of pending records.
use super::{Block, PAGE, Writing, directory};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(super) fn search(
    root: &Path,
    staging: &str,
    blocks: &[Block],
    query: &str,
    regex: bool,
    mut next: Option<i64>,
    control: &crate::search::Control<'_>,
) -> Result<(Value, usize)> {
    let cancelled = control.cancelled;
    let mut unavailable = Vec::new();
    let mut hits = Vec::new();
    let mut scanned = 0;
    for page in blocks.chunks(PAGE) {
        let mut files = Vec::new();
        let mut pending = Vec::new();
        let mut needs_rg = regex;
        for block in page {
            ensure!(!cancelled(), "Cancelled");
            scanned += 1;
            let mut verify = |out: &mut dyn Write| {
                block.verify_chunks(root, cancelled, |chunk| {
                    // A literal miss rules out a source only if the entire text
                    // fits this read. Let rg handle split matches and other encodings.
                    if !needs_rg {
                        needs_rg = chunk.len() as u64 != block.bytes
                            || std::str::from_utf8(chunk).map_or(true, |text| text.contains(query));
                    }
                    Ok(out.write_all(chunk)?)
                })
            };
            if block.pending.is_some() {
                // rg needs paths. A pending row may have been deleted since
                // planning, so use a private, crash-reclaimable scratch copy.
                let (active, ticket, mut temp) = Writing::start(root, staging)?;
                if verify(&mut temp).is_ok() {
                    files.push((active.0.clone(), block));
                    pending.push((temp, ticket, active));
                } else {
                    unavailable.push(block.id.clone());
                }
            } else if verify(&mut io::sink()).is_ok() {
                files.push((block.id.clone(), block));
            } else {
                unavailable.push(block.id.clone());
            }
        }
        // Still report a missing executable even on a page with no matches.
        let rg = (!files.is_empty()).then(ripgrep).transpose()?;
        if let Some(rg) = rg.filter(|_| needs_rg) {
            let mut command = Command::new(rg);
            if !regex {
                command.arg("--fixed-strings");
            }
            command
                .current_dir(directory(root, "evidence")?)
                .args([
                    "--no-config",
                    "--text",
                    "--encoding",
                    "none",
                    "--line-number",
                    "--no-heading",
                    "--color=never",
                    "--with-filename",
                    "--threads=1",
                    "--max-count=8",
                    "--max-columns=320",
                    "--max-columns-preview",
                    "-f",
                    "-",
                    "--",
                ])
                .args(files.iter().map(|(name, _)| name));
            let output = crate::search::capture(&mut command, query, control)?;
            for line in String::from_utf8_lossy(&output).lines() {
                let mut parts = line.splitn(3, ':');
                let id = parts.next().unwrap_or_default();
                let number = parts
                    .next()
                    .context("Missing search line number.")?
                    .parse::<u64>()?;
                let text = parts.next().context("Missing search preview.")?;
                let source = files
                    .iter()
                    .find_map(|(name, source)| (name == id).then_some(*source))
                    .context("Unexpected search source.")?;
                let id = &source.id;
                hits.push((
                    source.seq,
                    json!({"id":id,"line":number,"preview":text,"observed":source.observed,
                        "thread":source.thread,"run":source.run,"kind":source.kind,"label":source.label}),
                ));
            }
        }
        if hits.len() >= 32 || unavailable.len() >= PAGE {
            if scanned < blocks.len() {
                next = Some(blocks[scanned - 1].seq);
            }
            break;
        }
    }
    hits.sort_by_key(|(seq, _)| std::cmp::Reverse(*seq));
    if hits.len() > 32 {
        // Continue at a block boundary to avoid losing matches in a file.
        let last = hits[31].0;
        hits.retain(|(seq, _)| *seq >= last);
        next = Some(last);
    }
    let matches: Vec<_> = hits.into_iter().map(|(_, v)| v).collect();
    Ok((
        json!({"matches":matches,"next":next,"unavailable":unavailable,"per_file_limit":8,"searched_blocks":scanned}),
        scanned,
    ))
}

/// The bundled `rg`, or the one on PATH in a development build.
pub fn ripgrep() -> Result<PathBuf> {
    let executable = std::env::current_exe()?;
    let mut directories = Vec::new();
    if let Some(bundle) = executable
        .parent()
        .filter(|dir| dir.ends_with("Contents/MacOS"))
    {
        directories.push(bundle.to_owned());
    }
    if let Some(path) = std::env::var_os("PATH") {
        directories.extend(std::env::split_paths(&path));
    }
    directories.extend(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]);
    for directory in directories {
        let candidate = directory.join("rg");
        if candidate
            .metadata()
            .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
        {
            // Search runs inside the evidence directory, even for relative PATH entries.
            return Ok(std::path::absolute(candidate)?);
        }
    }
    bail!("Search needs ripgrep. Install rg or add it to PATH.")
}
