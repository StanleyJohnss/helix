//! Compare the chat's current files (including commits) to the commit chosen
//! at creation. This is a review, never a copy-back into the main checkout.
use super::*;
use std::{collections::BTreeMap, io::Read};

fn row(path: &str, status: &str, diff: Option<&str>, note: Option<&str>) -> Value {
    json!({"path":path,"status":status,"diff":diff,"note":note,"digest":digest(diff.unwrap_or_default()),
           "applicable":false,"conflict":status=="conflict","runs_code":false})
}

fn tracked(bytes: &[u8]) -> Result<BTreeMap<String, Value>> {
    let mut files = BTreeMap::new();
    if bytes.is_empty() {
        return Ok(files);
    }
    // --raw -z --patch emits all NUL-delimited names before the patch, in
    // the same order. Never parse filenames back out of a quoted patch header.
    let boundary = bytes
        .windows(2)
        .position(|v| v == [0, 0])
        .context("Missing Git diff headers")?;
    let mut fields = std::str::from_utf8(&bytes[..boundary])?.split('\0');
    let text = String::from_utf8_lossy(&bytes[boundary + 2..]);
    let mut starts = std::iter::once(0).chain(
        text.match_indices("\ndiff --git ")
            .map(|(index, _)| index + 1),
    );
    let mut start = starts.next().unwrap_or_default();
    while let Some(record) = fields.next() {
        let path = fields.next().context("Missing changed file name")?;
        let end = starts.next().unwrap_or(text.len());
        ensure!(
            start < end && text[start..end].starts_with("diff --git "),
            "Git returned an incomplete patch"
        );
        let code = record
            .as_bytes()
            .last()
            .copied()
            .context("Missing change type")?;
        let status = if code == b'U' {
            "conflict"
        } else {
            status_name(code)
        };
        files.insert(
            path.to_owned(),
            row(path, status, Some(&text[start..end]), None),
        );
        start = end;
    }
    ensure!(start == text.len(), "Git returned an unexpected patch");
    Ok(files)
}

fn untracked(root: &Path, path: &str, remaining: usize) -> Result<Value> {
    let file = root.join(path);
    let meta = fs::symlink_metadata(&file)?;
    if meta.is_symlink() {
        return Ok(row(
            path,
            "symlink",
            None,
            Some(&format!("Link to {}", fs::read_link(file)?.display())),
        ));
    }
    if !meta.is_file() {
        return Ok(row(
            path,
            "added",
            None,
            Some("Open this path in the worktree to review it."),
        ));
    }
    let mut bytes = Vec::new();
    File::open(file)?
        .take(remaining as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > remaining {
        return Ok(row(
            path,
            "added",
            None,
            Some("This file does not fit in the diff. Open it in the worktree."),
        ));
    }
    match std::str::from_utf8(&bytes) {
        Ok(text) if !text.contains('\0') => {
            let patch = diffy::create_patch("", text).to_string();
            let body = patch.splitn(3, '\n').nth(2).unwrap_or_default();
            let diff = format!("--- /dev/null\n+++ b/{path}\n{body}");
            Ok(row(path, "added", Some(&diff), None))
        }
        _ => Ok(row(path, "binary", None, Some("New binary file"))),
    }
}

pub(super) async fn review(tools: &Tools, tree: &Tree) -> Result<Value> {
    let repo = Repo {
        tools,
        root: tree.path.clone(),
    };
    let mut args = patch::diff_args("diff");
    args.extend([
        "--raw",
        "-z",
        "--no-renames",
        "--ignore-submodules=none",
        &tree.base_sha,
        "--",
    ]);
    let diff = repo.read(&args).await?.check()?.out;
    let names = repo
        .read(&["ls-files", "--others", "--exclude-standard", "-z"])
        .await?
        .check()?
        .out;
    let root = repo.root;
    let stop = tools.stop.clone();
    let (files, truncated) = tokio::task::spawn_blocking(move || -> Result<_> {
        let mut files = tracked(&diff)?;
        let mut remaining = OUTPUT.saturating_sub(diff.len());
        let mut truncated = files.len() > LISTED;
        for path in std::str::from_utf8(&names)?.split_terminator('\0') {
            ensure!(!stop.is_cancelled(), "Helix Service stopped");
            if files.len() >= LISTED {
                truncated = true;
                break;
            }
            let mut added = untracked(&root, path, remaining)?;
            remaining = remaining.saturating_sub(s(&added["diff"]).len());
            if let Some(old) = files.get(path) {
                // A staged deletion can leave a new, untracked file of the same name.
                added["diff"] = json!(format!("{}{}", s(&old["diff"]), s(&added["diff"])));
                added["status"] = json!("modified");
                added["digest"] = json!(digest(s(&added["diff"])));
            }
            files.insert(path.to_owned(), added);
        }
        Ok((
            files.into_values().take(LISTED).collect::<Vec<_>>(),
            truncated,
        ))
    })
    .await??;
    Ok(
        json!({"project":tree.project,"original":tree.path,"workspace":tree.path,"worktree":tree.row(),
              "trusted":false,"copy":false,"files":files,"truncated":truncated}),
    )
}
