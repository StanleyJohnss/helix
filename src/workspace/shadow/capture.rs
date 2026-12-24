use super::*;
use crate::workspace::BUILD_DIRS;
use std::{
    collections::{HashMap, HashSet},
    io::BufWriter,
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
};

const LARGE: u64 = 5 * 1024 * 1024;
/// Git itself keeps fewer new objects than this as separate files.
const PACK: usize = 100;
/// Packing reads a file twice. Above roughly 100 KB that costs more than
/// creating its object file.
const SMALL: u64 = 64 * 1024;

// Git can report unreadable directories and ignore files only on stderr,
// returning a successful but partial listing. Never turn that into a deletion.
fn complete(output: &Output, root: &Path) -> Result<()> {
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    // A symlink named .gitignore is a source link, never an ignore rule
    // in Git. Distinguish Git's ELOOP warning from an incomplete walk.
    ensure!(
        diagnostics.lines().all(|line| line
            .strip_prefix("warning: unable to access '")
            .and_then(|s| s.strip_suffix("': Too many levels of symbolic links"))
            .is_some_and(
                |p| Path::new(p).file_name() == Some(OsStr::new(".gitignore"))
                    && root.join(p).is_symlink()
            )),
        "Incomplete workspace scan: {}",
        diagnostics.trim()
    );
    Ok(())
}

fn list(cmd: &mut Command) -> Result<Vec<u8>> {
    let output = cmd.output()?;
    complete(
        &output,
        cmd.get_current_dir().context("Missing workspace path")?,
    )?;
    checked(output)
}

fn append_path(input: &mut Vec<u8>, path: &Path) {
    input.extend(path.as_os_str().as_bytes());
    input.push(0);
}

fn path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsStr::from_bytes(bytes))
}

// Match Git's native .gitignore behavior on the source volume. The shadow
// repository may live on a different volume with different case rules.
fn ignore_case(root: &Path) -> Result<bool> {
    let dir = fs::File::open(root)?;
    // SAFETY: dir owns the descriptor for the duration of fpathconf.
    Ok(unsafe { libc::fpathconf(dir.as_raw_fd(), libc::_PC_CASE_SENSITIVE) } == 0)
}

fn build_dir(name: &OsStr, fold: bool) -> bool {
    BUILD_DIRS
        .iter()
        .any(|d| name == *d || (fold && name.eq_ignore_ascii_case(*d)))
}

fn excluded(name: &Path, fold: bool) -> bool {
    name.iter().any(|part| part.eq_ignore_ascii_case(".git"))
        || name
            .parent()
            .is_some_and(|dir| dir.iter().any(|part| build_dir(part, fold)))
}

fn binary(file: &Path) -> Result<bool> {
    // Git's initial byte sample also catches NULs in e.g. UTF-16. An incomplete
    // final UTF-8 character at the edge of the sample is still plain text.
    let mut bytes = [0; 8192];
    fs::File::open(file)?.read_exact(&mut bytes)?;
    Ok(bytes.contains(&0) || std::str::from_utf8(&bytes).is_err_and(|e| e.error_len().is_some()))
}

// There is only one writer per shadow repository. Drop the temporary index
// after each use and recover from an interrupted write on the next scan.
struct Stage(PathBuf);

impl Stage {
    fn new(dir: &Path) -> Result<Self> {
        let dir = dir.join("staging");
        if dir.try_exists()? {
            fs::remove_dir_all(&dir)?;
        }
        fs::create_dir(&dir)?;
        Ok(Self(dir))
    }

    fn index(&self) -> PathBuf {
        self.0.join("index")
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Shadow {
    fn work(&self, root: &Path, fold: bool) -> Command {
        let mut cmd = self.git();
        cmd.current_dir(root)
            .env("GIT_WORK_TREE", root)
            .env("GIT_INDEX_FILE", self.dir.join("empty-index"))
            .args(["-c", "core.bare=false", "-c"])
            .arg(format!("core.ignoreCase={fold}"));
        cmd
    }

    pub(in crate::workspace) fn paths(&self, root: &Path) -> Result<Vec<PathBuf>> {
        Ok(self.scan(root, false)?.0)
    }

    fn scan(&self, root: &Path, omissions: bool) -> Result<(Vec<PathBuf>, Vec<String>)> {
        let fold = ignore_case(root)?;
        let mut files = Vec::new();
        let mut hidden = Vec::new();
        let mut dirs = Vec::new();
        let mut nested = Vec::new();
        let mut pending = vec![PathBuf::new()];
        while let Some(prefix) = pending.pop() {
            // With an empty private index every real file is an "other", so
            // tracked and untracked paths obey the same .gitignore rules.
            let mut cmd = self.work(&root.join(&prefix), fold);
            cmd.args([
                "ls-files",
                "--others",
                "-z",
                "--exclude-per-directory=.gitignore",
                "-x",
                ".[gG][iI][tT]",
            ]);
            for dir in BUILD_DIRS {
                cmd.arg("-x").arg(format!("{dir}/"));
            }
            for file in records(&list(&mut cmd)?) {
                let relative = prefix.join(OsStr::from_bytes(file));
                if file.ends_with(b"/") {
                    // ls-files treats embedded repositories as one directory.
                    // Capture their real source files, never their admin data.
                    pending.push(relative);
                } else if !excluded(&relative, fold) {
                    if prefix.as_os_str().is_empty() {
                        files.push(relative);
                    } else {
                        nested.push(relative);
                    }
                }
            }
            // A .gitignore can hide itself. Remember names, never bytes, so
            // a historical merge can distinguish omissions from deletions.
            if omissions {
                for file in records(&list(cmd.args(["--ignored", "--directory"]))?) {
                    let relative =
                        prefix.join(OsStr::from_bytes(file.strip_suffix(b"/").unwrap_or(file)));
                    if excluded(&relative, fold) {
                        continue;
                    }
                    if file.ends_with(b"/") {
                        if !relative
                            .file_name()
                            .is_some_and(|part| build_dir(part, fold))
                        {
                            dirs.push(relative);
                        }
                    } else {
                        hidden.push(relative.to_string_lossy().into_owned());
                    }
                }
            }
        }
        if !nested.is_empty() {
            let ignored = self.ignored(root, &nested)?;
            files.extend(nested.into_iter().filter(|p| !ignored.contains(p)));
            if omissions {
                hidden.extend(ignored.iter().map(|p| p.to_string_lossy().into_owned()));
            }
            files.sort_unstable();
        }
        if !dirs.is_empty() {
            // --directory also prints unignored parents whose only children
            // were ignored. Only actual directory rules cover all descendants.
            hidden.extend(
                self.ignored(root, &dirs)?
                    .iter()
                    .map(|p| format!("{}/", p.display())),
            );
        }
        hidden.sort_unstable();
        hidden.dedup();
        Ok((files, hidden))
    }

    pub(in crate::workspace) fn ignored(
        &self,
        root: &Path,
        paths: &[PathBuf],
    ) -> Result<HashSet<PathBuf>> {
        let fold = ignore_case(root)?;
        let mut ignored = HashSet::new();
        let mut input = Vec::new();
        for name in paths {
            if excluded(name, fold)
                || name
                    .ancestors()
                    .skip(1)
                    .any(|dir| root.join(dir).is_symlink())
            {
                ignored.insert(name.clone());
            } else {
                // check-ignore rejects --literal-pathspecs. A ./ prefix also
                // treats filenames starting with a colon as ordinary names.
                input.extend(b"./");
                append_path(&mut input, name);
            }
        }
        if !input.is_empty() {
            let out = feed(
                self.work(root, fold)
                    .args(["check-ignore", "--no-index", "-z", "--stdin"]),
                &input,
            )?;
            complete(&out, root)?;
            // Exit 1 means no match.
            if out.status.code() != Some(1) {
                ignored.extend(
                    records(&checked(out)?).map(|p| path(p.strip_prefix(b"./").unwrap_or(p))),
                );
            }
        }
        Ok(ignored)
    }

    fn has_pack(&self) -> Result<bool> {
        for entry in fs::read_dir(self.dir.join("objects/pack"))? {
            if entry?.path().extension().is_some_and(|e| e == "pack") {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Creating a file per object takes most of the first scan of a project
    /// with many small files. Write one pack instead. Staging then finds these
    /// objects by content, so a file that changes meanwhile is still read
    /// correctly.
    pub(super) fn pack(&self, root: &Path, files: &[PathBuf]) -> Result<()> {
        let mut child = self
            .git()
            // The effort Git spends on separate object files. Its pack defaults
            // are several times slower.
            .args(["-c", "pack.compression=1"])
            .args(["fast-import", "--quiet", "--depth=0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = BufWriter::new(child.stdin.take().unwrap());
        let written = (|| -> Result<()> {
            for name in files {
                let Ok(file) = fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
                    .open(root.join(name))
                else {
                    continue;
                };
                if !file.metadata()?.is_file() {
                    continue;
                }
                let mut bytes = Vec::new();
                file.take(SMALL).read_to_end(&mut bytes)?;
                writeln!(input, "blob\ndata {}", bytes.len())?;
                input.write_all(&bytes)?;
                input.write_all(b"\n")?;
            }
            input.flush()?;
            Ok(())
        })();
        drop(input);
        let status = child.wait()?;
        written?;
        ensure!(status.success(), "Cannot pack the workspace files");
        Ok(())
    }

    fn stage(&self, root: &Path, paths: &[PathBuf], fresh: bool) -> Result<(Stage, Vec<String>)> {
        let stage = Stage::new(&self.dir)?;
        let mut input = Vec::new();
        let mut small = Vec::new();
        let mut skipped = Vec::new();
        let mut repositories = HashMap::new();
        for name in paths {
            let file = root.join(name);
            let info = fs::symlink_metadata(&file)?;
            if !info.is_file() && !info.is_symlink() {
                continue;
            }
            if info.is_file() && info.len() > LARGE && binary(&file)? {
                let prefix = name
                    .ancestors()
                    .skip(1)
                    .find(|dir| root.join(dir).join(".git").exists())
                    .unwrap_or(Path::new(""));
                let index = stage.0.join(format!("source-{}", repositories.len()));
                let tracked = match repositories.entry(prefix) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(tracked(&root.join(prefix), &index)?)
                    }
                };
                if !tracked.contains(name.strip_prefix(prefix)?) {
                    skipped.push(name.to_string_lossy().into_owned());
                    continue;
                }
            }
            if fresh && info.is_file() && info.len() <= SMALL {
                small.push(name.clone());
            }
            append_path(&mut input, name);
        }
        if fresh {
            self.discard_partial_packs()?;
        }
        // Only a faster way to store the same objects. A failure must not keep
        // the space that staging needs.
        if small.len() >= PACK && self.pack(root, &small).is_err() {
            self.discard_partial_packs()?;
        }
        checked(feed(
            self.work(root, false)
                .env("GIT_INDEX_FILE", stage.index())
                .args(["update-index", "--add", "-z", "--stdin"]),
            &input,
        )?)?;
        Ok((stage, skipped))
    }

    pub(in crate::workspace) fn capture(&self, root: &Path) -> Result<Capture> {
        let head = git(root)
            .args(["rev-parse", "--verify", "--quiet", "HEAD"])
            .output()?;
        let head = head
            .status
            .success()
            .then(|| String::from_utf8_lossy(&head.stdout).trim().to_owned());
        let (paths, ignored) = self.scan(root, true)?;
        // Without saved snapshots, the repository has few of these objects.
        // One pack is enough even if no scan has succeeded yet.
        let fresh = !self.dir.join("refs/helix").exists()
            && !self.dir.join("packed-refs").exists()
            && !self.has_pack()?;
        let (stage, skipped_large_files) = self.stage(root, &paths, fresh)?;
        let tree = line(
            self.git()
                .env("GIT_INDEX_FILE", stage.index())
                .arg("write-tree"),
        )?;
        Ok(Capture {
            root: root.to_owned(),
            tree,
            head,
            skipped_large_files,
            ignored,
        })
    }

    // Git silently omits FIFOs, sockets and empty directories. If such
    // an entry replaced a source, remember that omission just like an
    // ignored file. Only inspect apparent deletions, without opening them.
    pub(in crate::workspace) fn omissions(
        &self,
        image: &Capture,
        before: Option<&str>,
    ) -> Result<Vec<String>> {
        let mut omitted = image.ignored.clone();
        if let Some(old) = before.filter(|tree| *tree != image.tree) {
            let deleted = run(self.git().args([
                "diff",
                "--no-renames",
                "--name-only",
                "--diff-filter=D",
                "-z",
                old,
                &image.tree,
                "--",
            ]))?;
            for name in records(&deleted) {
                match image.root.join(OsStr::from_bytes(name)).symlink_metadata() {
                    Ok(meta) if !meta.is_file() && !meta.is_symlink() => {
                        omitted.push(String::from_utf8_lossy(name).into_owned());
                    }
                    Err(e)
                        if !matches!(
                            e.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                        ) =>
                    {
                        return Err(e.into());
                    }
                    _ => (),
                }
            }
            omitted.sort_unstable();
            omitted.dedup();
        }
        Ok(omitted)
    }

    pub(in crate::workspace) fn record(
        &self,
        root: &Path,
        paths: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Entry>> {
        let (stage, _) = self.stage(root, paths, false)?;
        entries(&run(self
            .git()
            .env("GIT_INDEX_FILE", stage.index())
            .args(["ls-files", "--stage", "-z"]))?)
    }
}

// Query the user's index only when a large binary needs classification. Even
// read-only Git with optional locks disabled updates sharedindex.* mtimes on
// split-index checkouts. Run ls-files against a private copy of those files.
fn tracked(root: &Path, private: &Path) -> Result<HashSet<PathBuf>> {
    let resolve = |flag: &str| -> Result<PathBuf> {
        let bytes = run(git(root).args(["rev-parse", "--path-format=absolute", flag]))?;
        Ok(path(bytes.strip_suffix(b"\n").context("Missing Git path")?))
    };
    // A folder can contain a .git marker without being a Git checkout.
    // Keep capturing its source and report large binaries as untracked.
    let Ok(admin) = resolve("--absolute-git-dir") else {
        return Ok(HashSet::new());
    };
    let index = admin.join("index");
    if !index.try_exists()? {
        return Ok(HashSet::new());
    }
    fs::create_dir(private)?;
    fs::write(private.join("HEAD"), b"ref: refs/heads/helix\n")?;
    fs::copy(&index, private.join("index"))?;
    for item in fs::read_dir(&admin)? {
        let item = item?;
        if item.file_name().as_bytes().starts_with(b"sharedindex.") && item.file_type()?.is_file() {
            fs::copy(item.path(), private.join(item.file_name()))?;
        }
    }
    let bytes = list(
        git(root)
            .env("GIT_DIR", private)
            .env("GIT_COMMON_DIR", resolve("--git-common-dir")?)
            .env("GIT_WORK_TREE", resolve("--show-toplevel")?)
            .args(["ls-files", "--cached", "-z", "--", "."]),
    )?;
    Ok(records(&bytes).map(path).collect())
}
