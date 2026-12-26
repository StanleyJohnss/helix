//! The client selects rows from the diff it saw. Never take patch text from
//! the client. Read it again, compare the revision and let Git apply it once.
use super::*;
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
};

/// Two readers can verify the same patch before either writes. A second
/// reverse apply can then match an unrelated hunk at an offset. Keep the
/// whole verification and edit together, independently for each checkout.
static EDITS: std::sync::LazyLock<Mutex<HashMap<PathBuf, &'static str>>> =
    std::sync::LazyLock::new(Mutex::default);

pub(super) struct Editing<'a>(&'a Path);

impl<'a> Editing<'a> {
    pub(super) fn begin(root: &'a Path, op: &str) -> Result<Option<Self>> {
        let action = match op {
            "stage" | "stage_hunk" | "stage_lines" => "staging changes",
            "unstage" | "unstage_hunk" | "unstage_lines" => "unstaging changes",
            "discard_hunk" => "discarding a hunk",
            "commit" => "committing changes",
            _ => return Ok(None),
        };
        let mut active = EDITS.lock();
        if let Some(ongoing) = active.get(root) {
            bail!("Git is already {ongoing} in this worktree. Refresh when it finishes.");
        }
        active.insert(root.to_owned(), action);
        Ok(Some(Self(root)))
    }
}

impl Drop for Editing<'_> {
    fn drop(&mut self) {
        EDITS.lock().remove(self.0);
    }
}

/// Explicit names and prefixes keep the patch consumable regardless of the
/// owner's color, mnemonic prefix, blank-line and external diff settings.
pub(super) fn diff_args(command: &str) -> Vec<&str> {
    vec![
        "--literal-pathspecs",
        "-c",
        "core.quotePath=false",
        "-c",
        "diff.suppressBlankEmpty=false",
        command,
        "--patch",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-relative",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--full-index",
        "--unified=3",
        "--submodule=short",
    ]
}

struct Patch {
    text: String,
    from: Option<String>,
    revision: String,
    binary: bool,
    reason: Option<&'static str>,
}

impl Repo<'_> {
    pub(super) async fn diff(&self, a: &Value) -> Result<Value> {
        let path = s(&a["path"]);
        let staged = a["staged"]
            .as_bool()
            .context("Choose staged or unstaged changes")?;
        let patch = self.patch(path, staged).await?;
        Ok(
            json!({"path":path,"from":patch.from,"staged":staged,"patch":patch.text,
            "revision":patch.revision,"binary":patch.binary,
            "actionable":patch.reason.is_none(),"reason":patch.reason}),
        )
    }

    async fn patch(&self, path: &str, staged: bool) -> Result<Patch> {
        // Look up renames and untracked files in the same list the panel uses.
        // In particular, a path-limited status can turn a rename into an add.
        let state = self.file_status().await?;
        let files = if staged {
            &state.staged
        } else {
            &state.unstaged
        };
        let file = files
            .iter()
            .find(|f| f["path"] == path)
            .context("This file changed. Refresh the list and try again")?;
        let status = s(&file["status"]);
        let from = file["from"].as_str().map(str::to_owned);
        if status == "untracked" && path.ends_with('/') {
            return Ok(Patch {
                text: String::new(),
                revision: String::new(),
                binary: false,
                from,
                reason: Some("Stage this folder to review its files individually."),
            });
        }
        let dash = status == "untracked" && path == "-";
        let mut args = diff_args("diff");
        if status == "untracked" {
            // Even after --, no-index interprets a bare dash as stdin.
            args.extend([
                "--no-index",
                "--",
                "/dev/null",
                if dash { "./-" } else { path },
            ]);
        } else {
            if staged {
                args.push("--cached");
            }
            args.extend(["--", path]);
            if let Some(old) = from.as_ref().filter(|_| status == "renamed") {
                args.push(old);
            }
        }
        let mut command = self.git(false, &args).await?;
        // Keep the binary and missing-newline markers stable for the parser.
        command.env("LC_ALL", "C");
        let result = run(command, None, READ, &self.tools.stop).await?;
        // A successful comparison can write a line-ending warning to stderr.
        // Exit 1 means different. A fatal Git error must never yield a patch.
        ensure!(
            result.ok
                || (status == "untracked"
                    && result.code == Some(1)
                    && result.out.starts_with(b"diff --git ")),
            "{}",
            result.failure()
        );

        let mut hash = Sha256::new();
        hash.update(self.root.as_os_str().as_encoded_bytes());
        hash.update([0, staged as u8]);
        hash.update(state.index);
        hash.update(path);
        hash.update([0]);
        hash.update(&result.out);
        let revision = format!("{:x}", hash.finalize());
        let text = String::from_utf8_lossy(&result.out);
        let binary = text
            .split('\n')
            .any(|line| line.starts_with("Binary files ") || line == "GIT binary patch");
        let special = text
            .split('\n')
            .take_while(|row| !row.starts_with("@@ "))
            .any(|row| {
                (row.starts_with("index ") || row.contains(" mode "))
                    && (row.ends_with(" 120000") || row.ends_with(" 160000"))
            });
        let reason = if binary {
            Some("This is a binary file. Stage or unstage the whole file.")
        } else if status == "conflict" {
            Some("Resolve the conflict before staging individual lines.")
        } else if from.is_some() {
            Some("Stage or unstage the entire rename or copy.")
        } else if special
            || status == "type"
            || text
                .split('\n')
                .filter(|row| row.starts_with("diff --git "))
                .count()
                != 1
        {
            Some("Use the whole file for this kind of change.")
        } else if matches!(text, std::borrow::Cow::Owned(_)) {
            Some("The file contains non-UTF-8 text. Stage or unstage the whole file.")
        } else if !text.contains("\n@@ ") {
            Some("This change has no text hunks. Stage or unstage the whole file.")
        } else {
            None
        };
        let mut text = text.into_owned();
        // Undo the explicit current directory in the generated paths, never
        // in the owner's text. git apply rejects a ./ component.
        if dash && let Some(start) = text.find("\n@@ ") {
            let header = text[..start].replace("/./-", "/-");
            text.replace_range(..start, &header);
        }
        Ok(Patch {
            text,
            from,
            revision,
            binary,
            reason,
        })
    }

    pub(super) async fn edit(&self, op: &str, a: &Value) -> Result<()> {
        let staged = matches!(op, "unstage_hunk" | "unstage_lines");
        let discard = op == "discard_hunk";
        let patch = self.patch(s(&a["path"]), staged).await?;
        ensure!(
            patch.revision == required(a, "revision")?,
            "This change no longer matches your selection. Review it again"
        );
        if let Some(reason) = patch.reason {
            bail!(reason);
        }
        let selection = if op.ends_with("_lines") {
            let lines = a["lines"]
                .as_array()
                .context("Select changed lines")?
                .iter()
                .map(|line| line.as_u64().map(|n| n as usize))
                .collect::<Option<HashSet<_>>>()
                .context("Invalid line number")?;
            ensure!(!lines.is_empty(), "Select changed lines");
            Selection::Lines(lines)
        } else {
            Selection::Hunk(a["hunk"].as_u64().context("Choose a hunk")? as usize)
        };
        // Discard starts on the worktree side, just as unstage starts on
        // the index side. Preserve its offsets even for skipped insertions.
        let reverse = staged || discard;
        let chosen = select(&patch.text, selection, reverse)?;
        let mut args = vec![
            "-c",
            "apply.ignoreWhitespace=no",
            "apply",
            "-p1",
            "--whitespace=nowarn",
        ];
        if !discard {
            args.push("--cached");
        }
        if reverse {
            args.push("--reverse");
        }
        self.write(&args, Some(chosen.into_bytes())).await
    }
}

enum Selection {
    Hunk(usize),
    Lines(HashSet<usize>),
}

struct Row<'a> {
    sign: u8,
    text: &'a str,
    unterminated: bool,
}

fn emit(out: &mut String, sign: u8, text: &str, unterminated: bool) {
    out.push(char::from(sign));
    out.push_str(text);
    out.push('\n');
    if unterminated {
        out.push_str("\\ No newline at end of file\n");
    }
}

/// A file can have a missing newline on either side. If the selection appends
/// to such a line, supply a separator so the selected lines do not fuse.
fn write_rows(out: &mut String, rows: &[Row<'_>]) {
    let last_old = rows.iter().rposition(|row| row.sign != b'+');
    let last_new = rows.iter().rposition(|row| row.sign != b'-');
    for (pos, row) in rows.iter().enumerate() {
        let old = row.unterminated && last_old == Some(pos);
        let new = row.unterminated && last_new == Some(pos);
        if row.sign == b' ' && old != new {
            emit(out, b'-', row.text, old);
            emit(out, b'+', row.text, new);
        } else {
            emit(out, row.sign, row.text, old || new);
        }
    }
}

/// Keep the source side fixed. Forward, an omitted deletion survives as
/// context and an omitted addition disappears. Reverse, swap those roles.
/// Recompute both ranges, including the offsets of all earlier chosen hunks.
fn select(patch: &str, selection: Selection, reverse: bool) -> Result<String> {
    let mut lines = patch.split_terminator('\n').enumerate().peekable();
    let mut headers = Vec::new();
    while let Some((_, row)) = lines.next_if(|(_, row)| !row.starts_with("@@ ")) {
        headers.push(row);
    }
    let mut selected = 0;
    let mut omitted = false;
    let mut hunk = 0;
    let mut shift = 0isize;
    let mut body = String::new();
    while let Some((_, header)) = lines.next() {
        let mut rows = Vec::new();
        let before = selected;
        while let Some((index, line)) = lines.next_if(|(_, line)| !line.starts_with("@@ ")) {
            let (prefix, text) = line.split_at_checked(1).context("Invalid patch line")?;
            let marker = lines.next_if(|(_, line)| line.starts_with("\\ ")).is_some();
            let mut sign = prefix.as_bytes()[0];
            if sign != b' ' {
                ensure!(matches!(sign, b'+' | b'-'), "Invalid change");
                let keep = match &selection {
                    Selection::Hunk(ordinal) => hunk == *ordinal,
                    Selection::Lines(chosen) => chosen.contains(&index),
                };
                if keep {
                    selected += 1;
                } else {
                    omitted = true;
                    if (sign == b'+') != reverse {
                        continue;
                    }
                    sign = b' ';
                }
            }
            rows.push(Row {
                sign,
                text,
                unterminated: marker,
            });
        }
        hunk += 1;
        if selected == before {
            continue;
        }
        let old = rows.iter().filter(|row| row.sign != b'+').count();
        let new = rows.iter().filter(|row| row.sign != b'-').count();
        let (source, target) = if reverse { (new, old) } else { (old, new) };
        let start = header
            .split_ascii_whitespace()
            .nth(if reverse { 2 } else { 1 })
            .and_then(|range| range.strip_prefix(if reverse { '+' } else { '-' }))
            .and_then(|value| value.split(',').next()?.parse::<usize>().ok())
            .context("Invalid hunk range")?;
        // Empty intervals start immediately *after* the numbered line.
        let end = start
            .checked_sub(usize::from(source > 0))
            .and_then(|n| n.checked_add_signed(shift))
            .and_then(|n| n.checked_add(usize::from(target > 0)))
            .context("Invalid hunk offset")?;
        let (a, b) = if reverse { (end, start) } else { (start, end) };
        writeln!(body, "@@ -{a},{old} +{b},{new} @@")?;
        write_rows(&mut body, &rows);
        shift += target as isize - source as isize;
    }
    ensure!(selected > 0, "Choose a change in this diff");
    if let Selection::Lines(lines) = selection {
        ensure!(
            selected == lines.len(),
            "Select only added and removed lines"
        );
    }

    let mut out = String::new();
    writeln!(out, "{}", headers.first().context("Missing patch header")?)?;
    let name = |prefix| {
        headers
            .iter()
            .find_map(|header| header.strip_prefix(prefix))
            .context("Missing file name")
    };
    let old = name("--- ")?;
    let new = name("+++ ")?;
    // Partially removing a file is a modification. Preserve the file's mode
    // and exclude unrelated chmod changes when selecting text in a normal file.
    if omitted && reverse && old == "/dev/null" {
        writeln!(out, "--- {}\n+++ {new}", new.replacen("b/", "a/", 1))?;
    } else if omitted && !reverse && new == "/dev/null" {
        writeln!(out, "--- {old}\n+++ {}", old.replacen("a/", "b/", 1))?;
    } else {
        for header in headers
            .iter()
            .filter(|h| h.starts_with("new file mode ") || h.starts_with("deleted file mode "))
        {
            writeln!(out, "{header}")?;
        }
        writeln!(out, "--- {old}\n+++ {new}")?;
    }
    out.push_str(&body);
    Ok(out)
}
