//! Git is an object store here. SQLite owns history and IDs. Only the private
//! repository receives index updates, refs or new objects.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Output, Stdio},
};

mod capture;
pub(super) use capture::{Gaps, Names, covers, folded, ignore_case, readable};
#[cfg(test)]
mod tests;

#[derive(Clone)]
pub(super) struct Shadow {
    dir: PathBuf,
}

pub(super) struct Capture {
    root: PathBuf,
    pub tree: String,
    pub head: Option<String>,
    pub skipped_large_files: Vec<String>,
    pub ignored: Vec<String>,
    /// What this version leaves out because Helix may not read it. None if
    /// that was an error.
    pub gaps: Option<Gaps>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Entry {
    pub mode: u32,
    pub oid: String,
}

// Resolve the same Apple Git once instead of starting the developer tool
// shim for every private index, ref and diff. Fall back if Xcode moves.
fn executable() -> &'static Path {
    #[cfg(target_os = "macos")]
    {
        static GIT: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        let selected = GIT.get_or_init(|| {
            let output = Command::new("/usr/bin/xcrun")
                .args(["--find", "git"])
                .output()
                .ok()?;
            if !output.status.success() {
                return None;
            }
            let path = PathBuf::from(OsStr::from_bytes(output.stdout.strip_suffix(b"\n")?));
            path.is_absolute().then_some(path)
        });
        if let Some(path) = selected
            && path.is_file()
        {
            return path;
        }
    }
    Path::new("/usr/bin/git")
}

// These are service plumbing processes only. Shell tools keep the user's
// environment. In particular, a Git hook may have exported GIT_INDEX_FILE,
// GIT_DIR, a configuration override or even a trace destination.
pub(super) fn git(cwd: &Path) -> Command {
    let mut cmd = Command::new(executable());
    for (key, _) in std::env::vars_os() {
        if key.as_bytes().starts_with(b"GIT_") {
            cmd.env_remove(key);
        }
    }
    cmd.current_dir(cwd)
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.excludesFile=/dev/null",
            "-c",
            "core.attributesFile=/dev/null",
            "-c",
            "core.precomposeUnicode=false",
            // Patches name files as they are, so that the patch tool can
            // apply them.
            "-c",
            "core.quotePath=false",
            "-c",
            "gc.auto=0",
        ]);
    cmd
}

fn checked(output: Output) -> Result<Vec<u8>> {
    ensure!(
        output.status.success(),
        "Workspace Git failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}

fn run(cmd: &mut Command) -> Result<Vec<u8>> {
    checked(cmd.output().context("Cannot run Git for the workspace")?)
}

fn line(cmd: &mut Command) -> Result<String> {
    let bytes = run(cmd)?;
    Ok(String::from_utf8(bytes)?.trim_end_matches('\n').to_owned())
}

// Drain both output pipes while feeding NUL-delimited path lists. A large
// check-ignore response can fill the pipe before Git has read its entire input.
fn feed(cmd: &mut Command, input: &[u8]) -> Result<Output> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    std::thread::scope(|scope| {
        let writer = child
            .stdin
            .take()
            .context("Missing Git input pipe")
            .and_then(|mut stdin| {
                std::thread::Builder::new()
                    .spawn_scoped(scope, move || stdin.write_all(input))
                    .context("Cannot start the Git input writer")
            });
        // Reap Git even if the writer could not start. Join the writer even
        // if reading Git's output failed, so a panic cannot escape the scope.
        let output = child.wait_with_output();
        let written = writer?
            .join()
            .map_err(|_| anyhow::anyhow!("The Git input writer panicked"))?;
        let output = output?;
        if output.status.success() {
            written?;
        }
        Ok(output)
    })
}

fn records(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split(|b| *b == 0).filter(|s| !s.is_empty())
}

fn entries(bytes: &[u8]) -> Result<BTreeMap<PathBuf, Entry>> {
    records(bytes)
        .map(|record| {
            let mut parts = record.splitn(2, |b| *b == b'\t');
            let fields = std::str::from_utf8(parts.next().context("Missing Git entry fields")?)?;
            let path = PathBuf::from(OsStr::from_bytes(parts.next().context("Missing Git path")?));
            let mut fields = fields.split_ascii_whitespace();
            let mode = u32::from_str_radix(fields.next().context("Missing Git mode")?, 8)?;
            ensure!(
                matches!(mode, 0o100644 | 0o100755 | 0o120000),
                "Unexpected Git entry for {}",
                path.display()
            );
            // ls-tree uses "mode blob oid", ls-files --stage uses "mode oid 0".
            let oid = fields
                .find(|field| *field != "blob")
                .context("Missing Git object")?;
            Ok((
                path,
                Entry {
                    mode,
                    oid: oid.to_owned(),
                },
            ))
        })
        .collect()
}

impl Shadow {
    pub(super) fn open(dir: &Path) -> Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        if !dir.join("HEAD").try_exists()? {
            run(git(dir).args(["init", "--bare", "--template=", "--quiet", "."]))?;
        }
        // Highest precedence, including over nested .gitattributes. Stage the
        // user's actual bytes without clean filters, encoding or EOL conversion.
        fs::create_dir_all(dir.join("info"))?;
        let path = dir.join("info/attributes");
        let raw = b"* -text -crlf !eol -ident -filter !working-tree-encoding\n";
        if fs::read(&path).as_deref().ok() != Some(raw.as_slice()) {
            fs::write(path, raw)?;
        }
        Ok(Self {
            dir: dir.to_owned(),
        })
    }

    fn git(&self) -> Command {
        let mut cmd = git(&self.dir);
        cmd.env("GIT_DIR", &self.dir);
        cmd
    }

    pub(super) fn store_blob(&self, data: &[u8]) -> Result<String> {
        let output = feed(self.git().args(["hash-object", "-w", "--stdin"]), data)?;
        Ok(String::from_utf8(checked(output)?)?.trim().to_owned())
    }

    pub(super) fn keep(&self, id: &str, tree: &str) -> Result<()> {
        run(self
            .git()
            .args(["update-ref", &format!("refs/helix/{id}"), tree]))?;
        Ok(())
    }

    pub(super) fn forget(&self, id: &str) -> Result<()> {
        run(self
            .git()
            .args(["update-ref", "-d", &format!("refs/helix/{id}")]))?;
        Ok(())
    }

    // A crash can leave a ref ahead of the SQLite commit or behind an expiry.
    // Remove only stale Helix roots, in a single private ref transaction.
    pub(super) fn reconcile(&self, keep: &BTreeSet<String>) -> Result<()> {
        let refs = line(
            self.git()
                .args(["for-each-ref", "--format=%(refname)", "refs/helix/"]),
        )?;
        let mut commands = Vec::new();
        for reference in refs.lines() {
            if let Some(id) = reference.strip_prefix("refs/helix/")
                && !keep.contains(id)
            {
                writeln!(commands, "delete {reference}")?;
            }
        }
        if !commands.is_empty() {
            checked(feed(self.git().args(["update-ref", "--stdin"]), &commands)?)?;
        }
        Ok(())
    }

    /// A killed or failed import leaves its unfinished pack and a report. The
    /// caller holds the project's gate, so no other import is running.
    fn discard_partial_packs(&self) -> Result<()> {
        for (dir, prefix) in [("objects/pack", "tmp_"), ("", "fast_import_crash_")] {
            for entry in fs::read_dir(self.dir.join(dir))? {
                let entry = entry?;
                if entry.file_name().as_bytes().starts_with(prefix.as_bytes()) {
                    fs::remove_file(entry.path())?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn gc(&self) -> Result<()> {
        self.discard_partial_packs()?;
        run(self.git().args(["gc", "--quiet", "--prune=now"]))?;
        Ok(())
    }

    pub(super) fn entries(&self, tree: &str) -> Result<BTreeMap<PathBuf, Entry>> {
        entries(&run(self.git().args(["ls-tree", "-rz", tree]))?)
    }

    pub(super) fn reader(&self) -> Result<Reader> {
        let mut child = self
            .git()
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let Some(stdout) = child.stdout.take() else {
            let _ = child.wait();
            bail!("Missing Git cat-file output pipe");
        };
        Ok(Reader {
            child,
            out: BufReader::new(stdout),
        })
    }

    /// Files of `to` whose names `from` does not have.
    pub(super) fn added(&self, from: &str, to: &str) -> Result<Vec<PathBuf>> {
        let names = run(self.git().args([
            "diff",
            "--no-renames",
            "--name-only",
            "--diff-filter=A",
            "-z",
            from,
            to,
            "--",
        ]))?;
        Ok(records(&names)
            .map(|name| PathBuf::from(OsStr::from_bytes(name)))
            .collect())
    }

    fn comparison(&self) -> Command {
        let mut cmd = self.git();
        cmd.args([
            "--literal-pathspecs",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
        ]);
        cmd
    }

    /// Show renames as a single row. An empty path list requests diffstats.
    pub(super) fn turn_diff(&self, from: &str, to: &str, paths: &[&str]) -> Result<Vec<u8>> {
        let mut cmd = self.comparison();
        cmd.arg("--find-renames");
        if paths.is_empty() {
            cmd.args(["--numstat", "-z"]);
        } else {
            cmd.args(["--patch", "--src-prefix=a/", "--dst-prefix=b/"]);
        }
        run(cmd.args([from, to, "--"]).args(paths))
    }

    pub(super) fn diff(
        &self,
        from: Option<&str>,
        to: &str,
        files: &[String],
        patch: bool,
    ) -> Result<Value> {
        let empty;
        let from = match from {
            Some(oid) => oid,
            None => {
                empty = line(self.git().arg("mktree"))?;
                &empty
            }
        };
        let compare = |format: &[&str]| {
            run(self
                .comparison()
                .arg("--no-renames")
                .args(format)
                .args([from, to, "--"])
                .args(files))
        };
        let mut paths = Vec::new();
        let (mut added, mut deleted) = (0_u64, 0_u64);
        let stats = compare(&["--numstat", "-z"])?;
        let text = String::from_utf8_lossy(&stats);
        crate::git::stats::parse(&text, |stat| {
            added += stat.counts.added;
            deleted += stat.counts.removed;
            paths.push(stat.path);
        })?;
        let mut result = json!({"changed_files":paths.len(), "files":paths, "insertions":added, "deletions":deleted});
        if patch {
            result["patch"] = json!(String::from_utf8_lossy(&compare(&["--patch"])?));
        }
        Ok(result)
    }
}

/// One process per merge, including when the project contains thousands of files.
pub(super) struct Reader {
    child: Child,
    out: BufReader<ChildStdout>,
}

impl Reader {
    pub(super) fn blob(&mut self, oid: &str) -> Result<Vec<u8>> {
        ensure!(
            oid.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid Git object"
        );
        let input = self
            .child
            .stdin
            .as_mut()
            .context("Missing Git cat-file input pipe")?;
        writeln!(input, "{oid}")?;
        let mut line = String::new();
        self.out.read_line(&mut line)?;
        let size = line
            .trim_end()
            .strip_prefix(&format!("{oid} blob "))
            .context("Missing workspace blob")?
            .parse::<usize>()?;
        // Include the separator, but grow the buffer only as bytes arrive.
        // A corrupt length alone must never trigger a giant allocation.
        let length = size.checked_add(1).context("Invalid Git blob length")?;
        let mut data = Vec::new();
        self.out
            .by_ref()
            .take(length as u64)
            .read_to_end(&mut data)?;
        ensure!(
            data.len() == length && data.pop() == Some(b'\n'),
            "Invalid Git blob response"
        );
        Ok(data)
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.child.stdin.take();
        let _ = std::io::copy(&mut self.out, &mut std::io::sink());
        let _ = self.child.wait();
    }
}
