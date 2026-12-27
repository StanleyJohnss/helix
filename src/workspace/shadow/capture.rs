use super::*;
use crate::workspace::BUILD_DIRS;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    io::{self, BufWriter},
    os::unix::fs::OpenOptionsExt,
    path::Component,
};

const LARGE: u64 = 5 * 1024 * 1024;
/// Git itself keeps fewer new objects than this as separate files.
const PACK: usize = 100;
/// Packing reads a file twice. Above roughly 100 KB that costs more than
/// creating its object file.
const SMALL: u64 = 64 * 1024;
/// How often to stage files again that vanish and come back during a scan.
const ROUNDS: usize = 8;

/// Paths that Helix may not read. A folder stands for everything in it. The
/// empty path stands for the whole project.
pub(in crate::workspace) type Gaps = BTreeSet<PathBuf>;

pub(in crate::workspace) fn covers(gaps: &Gaps, name: &Path) -> bool {
    !gaps.is_empty() && name.ancestors().any(|part| gaps.contains(part))
}

/// A name to compare on a volume that ignores case. There, names can also
/// differ in Unicode form.
pub(in crate::workspace) fn folded(name: &Path, fold: bool) -> PathBuf {
    if !fold {
        return name.to_owned();
    }
    let name = name.to_string_lossy().to_lowercase();
    if name.is_ascii() {
        return name.into();
    }
    let form = icu_normalizer::DecomposingNormalizer::new_nfd();
    form.normalize(&name).into_owned().into()
}

/// Looks up files by exact name. A path can also resolve to a file whose name
/// differs in case or Unicode form, or to a folder that took its place.
pub(in crate::workspace) struct Names<'a> {
    root: &'a Path,
    dirs: HashMap<PathBuf, HashSet<OsString>>,
}

impl<'a> Names<'a> {
    pub fn new(root: &'a Path) -> Self {
        let dirs = HashMap::new();
        Self { root, dirs }
    }

    pub fn exists(&mut self, path: &Path) -> io::Result<bool> {
        match self.find(path) {
            Err(error) if missing(&error) => Ok(false),
            found => found,
        }
    }

    fn find(&mut self, path: &Path) -> io::Result<bool> {
        if self.root.join(path).symlink_metadata()?.is_dir() {
            return Ok(false);
        }
        let mut dir = PathBuf::new();
        for name in path {
            if !self.dirs.contains_key(&dir) {
                // Behind a link that took a folder's place are other files.
                if dir != Path::new("") && self.root.join(&dir).is_symlink() {
                    return Ok(false);
                }
                let names = fs::read_dir(self.root.join(&dir))?
                    .map(|entry| Ok(entry?.file_name()))
                    .collect::<io::Result<_>>()?;
                self.dirs.insert(dir.clone(), names);
            }
            if !self.dirs[&dir].contains(name) {
                return Ok(false);
            }
            dir.push(name);
        }
        Ok(true)
    }
}

fn missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

fn denied(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
}

/// Open a file, or read a link, without following links or waiting for a pipe.
pub(in crate::workspace) fn readable(file: &Path) -> io::Result<()> {
    match fs::read_link(file) {
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(file)
            .map(|_| ()),
        link => link.map(|_| ()),
    }
}

fn denial(text: &[u8]) -> bool {
    text.ends_with(b"': Permission denied") || text.ends_with(b"': Operation not permitted")
}

/// The folder that one of Git's warnings is about, if Helix may not read it
/// or its ignore rules. Without the rules, ignored files would look like
/// sources.
fn unreadable(line: &[u8], root: &Path) -> Option<PathBuf> {
    if !denial(line) {
        return None;
    }
    let line = &line[..line.windows(3).rposition(|part| part == b"': ")?];
    let dir = if let Some(dir) = line.strip_prefix(b"warning: could not open directory '") {
        Path::new(OsStr::from_bytes(dir))
    } else {
        let rules = Path::new(OsStr::from_bytes(
            line.strip_prefix(b"warning: unable to access '")?,
        ));
        (rules.file_name()? == ".gitignore").then(|| rules.parent())??
    };
    // Git calls the project itself ".". It prints control characters as
    // question marks, so such a name is uncertain. Use the folder above it.
    let dir: PathBuf = dir
        .components()
        .filter(|part| *part != Component::CurDir)
        .take_while(|part| !part.as_os_str().as_bytes().contains(&b'?'))
        .collect();
    (!root
        .join(&dir)
        .symlink_metadata()
        .is_err_and(|e| missing(&e)))
    .then_some(dir)
}

/// Warnings that do not make a listing incomplete.
fn harmless(line: &[u8], root: &Path) -> bool {
    // A symlink named .gitignore is a source link, never an ignore rule
    // in Git. Distinguish Git's ELOOP warning from an incomplete walk.
    if let Some(name) = line
        .strip_prefix(b"warning: unable to access '")
        .and_then(|s| s.strip_suffix(b"': Too many levels of symbolic links"))
    {
        let name = Path::new(OsStr::from_bytes(name));
        return name.file_name() == Some(OsStr::new(".gitignore")) && root.join(name).is_symlink();
    }
    // The folder was deleted during the walk.
    line.strip_prefix(b"warning: could not open directory '")
        .and_then(|s| s.strip_suffix(b"': No such file or directory"))
        .is_some_and(|dir| {
            root.join(OsStr::from_bytes(dir))
                .symlink_metadata()
                .is_err_and(|e| missing(&e))
        })
}

// Git can report unreadable directories and ignore files only on stderr,
// returning a successful but partial listing. Never turn that into a deletion.
// Collect the folders in `gaps` or fail without it.
fn complete(output: &Output, root: &Path, gaps: Option<&mut Vec<PathBuf>>) -> Result<()> {
    let lines = || {
        output
            .stderr
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty() && !harmless(line, root))
    };
    if lines().next().is_none() {
        return Ok(());
    }
    if let Some(gaps) = gaps
        && lines().any(denial)
    {
        // A line that cannot be read, such as one half of a name with a
        // line break, leaves only the whole folder as a certain answer.
        gaps.extend(lines().map(|line| unreadable(line, root).unwrap_or_default()));
        return Ok(());
    }
    bail!(
        "Incomplete workspace scan: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    )
}

fn list(cmd: &mut Command, gaps: Option<&mut Vec<PathBuf>>) -> Result<Vec<u8>> {
    let output = cmd.output()?;
    complete(
        &output,
        cmd.get_current_dir().context("Missing workspace path")?,
        gaps,
    )?;
    checked(output)
}

/// Every file of a project that can be a source, and what is left out.
#[derive(Default)]
struct Scan {
    files: Vec<PathBuf>,
    ignored: Vec<String>,
    gaps: Gaps,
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
pub(in crate::workspace) fn ignore_case(root: &Path) -> Result<bool> {
    let root = std::ffi::CString::new(root.as_os_str().as_bytes())?;
    // Opening the folder would need permission to list it.
    // SAFETY: root is NUL terminated and lives for the call.
    Ok(unsafe { libc::pathconf(root.as_ptr(), libc::_PC_CASE_SENSITIVE) } == 0)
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

fn binary(file: &Path) -> io::Result<bool> {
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

    pub(in crate::workspace) fn paths(&self, root: &Path) -> Result<(Vec<PathBuf>, Gaps)> {
        let scan = self.scan(root, false, true)?;
        Ok((scan.files, scan.gaps))
    }

    fn scan(&self, root: &Path, omissions: bool, partial: bool) -> Result<Scan> {
        // An empty directory cannot contain ignore rules or an unreadable
        // entry. Every scan checks again, including after a tool returns.
        if fs::read_dir(root).is_ok_and(|mut entries| entries.next().is_none()) {
            return Ok(Scan {
                files: Vec::new(),
                ignored: Vec::new(),
                gaps: Gaps::new(),
            });
        }
        let fold = ignore_case(root)?;
        let mut files = Vec::new();
        let mut hidden = Vec::new();
        let mut dirs = Vec::new();
        let mut nested = Vec::new();
        let mut gaps = Gaps::new();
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
            let mut found = Vec::new();
            for file in records(&list(&mut cmd, partial.then_some(&mut found))?) {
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
                cmd.args(["--ignored", "--directory"]);
                for file in records(&list(&mut cmd, partial.then_some(&mut found))?) {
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
            gaps.extend(
                found
                    .iter()
                    .map(|dir| prefix.join(dir))
                    .filter(|dir| !excluded(&dir.join("file"), fold)),
            );
        }
        for names in [&mut files, &mut nested, &mut dirs] {
            names.retain(|name| !covers(&gaps, name));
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
        Ok(Scan {
            files,
            ignored: hidden,
            gaps,
        })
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
            complete(&out, root, None)?;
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
        let written = (|| -> Result<()> {
            let stdin = child
                .stdin
                .take()
                .context("Missing Git fast-import input pipe")?;
            let mut input = BufWriter::new(stdin);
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
        let status = child.wait()?;
        written?;
        ensure!(status.success(), "Cannot pack the workspace files");
        Ok(())
    }

    /// Stage the files and return the skipped large ones. Files that vanish
    /// meanwhile are left out if they stay away. With `gaps`, so are files
    /// that Helix may not read, and `gaps` receives their names.
    fn stage(
        &self,
        root: &Path,
        paths: &[PathBuf],
        fresh: bool,
        mut gaps: Option<&mut Gaps>,
    ) -> Result<(Stage, Vec<String>)> {
        let stage = Stage::new(&self.dir)?;
        if fresh {
            self.discard_partial_packs()?;
        }
        if paths.is_empty() {
            // write-tree accepts a missing (new) index as the empty tree.
            return Ok((stage, Vec::new()));
        }
        let mut skipped = Vec::new();
        let mut repositories = HashMap::new();
        let mut pending: Vec<&PathBuf> = paths.iter().collect();
        let mut absent: Vec<&PathBuf> = Vec::new();
        // Only a scan that met a missing file pays for comparing the result.
        let mut compare = false;
        for round in 0.. {
            let mut chosen = Vec::new();
            let mut small = Vec::new();
            for name in pending {
                let file = root.join(name);
                let info = fs::symlink_metadata(&file).and_then(|info| {
                    let large = info.is_file() && info.len() > LARGE && binary(&file)?;
                    Ok((info, large))
                });
                let (info, large) = match info {
                    Ok(info) => info,
                    Err(e) if missing(&e) => {
                        absent.push(name);
                        continue;
                    }
                    Err(e) => match gaps.as_deref_mut() {
                        Some(gaps) if denied(&e) => {
                            gaps.insert(name.clone());
                            continue;
                        }
                        _ => return Err(anyhow::Error::from(e).context(file.display().to_string())),
                    },
                };
                if !info.is_file() && !info.is_symlink() {
                    continue;
                }
                if large {
                    let prefix = name
                        .ancestors()
                        .skip(1)
                        .find(|dir| root.join(dir).join(".git").exists())
                        .unwrap_or(Path::new(""));
                    let index = stage.0.join(format!("source-{}", repositories.len()));
                    let tracked = match repositories.entry(prefix) {
                        std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            let tracked = tracked(&root.join(prefix), &index);
                            entry.insert(if gaps.is_some() {
                                tracked.unwrap_or_default()
                            } else {
                                tracked?
                            })
                        }
                    };
                    if !tracked.contains(name.strip_prefix(prefix)?) {
                        skipped.push(name.to_string_lossy().into_owned());
                        continue;
                    }
                }
                if fresh && round == 0 && info.is_file() && info.len() <= SMALL {
                    small.push(name.clone());
                }
                chosen.push(name);
            }
            // Only a faster way to store the same objects. A failure must not keep
            // the space that staging needs.
            if small.len() >= PACK && self.pack(root, &small).is_err() {
                self.discard_partial_packs()?;
            }
            let mut input = Vec::new();
            for name in &chosen {
                append_path(&mut input, name);
            }
            let output = feed(
                self.work(root, false)
                    .env("GIT_INDEX_FILE", stage.index())
                    .args(["update-index", "--add"])
                    .args(compare.then_some("--remove"))
                    .args(["-z", "--stdin"]),
                &input,
            )?;
            let failed = !output.status.success();
            if failed {
                // Git stops at the first file it cannot read and stages nothing.
                // Look for such files only now, since opening every file would
                // slow each scan.
                let before = chosen.len();
                chosen.retain(|name| {
                    let file = root.join(name);
                    match readable(&file) {
                        Err(e) if missing(&e) => absent.push(name),
                        Err(e) if denied(&e) => match gaps.as_deref_mut() {
                            Some(gaps) => _ = gaps.insert((*name).clone()),
                            None => return true,
                        },
                        _ => return true,
                    }
                    false
                });
                // A missing file may have come back before this check, or
                // the file was being written.
                let raced = ["does not exist", "No such file", "short read"]
                    .iter()
                    .any(|text| String::from_utf8_lossy(&output.stderr).contains(text));
                if round == ROUNDS || (chosen.len() == before && !raced) {
                    checked(output)?;
                }
                compare = true;
                pending = chosen;
            } else {
                if compare {
                    let staged = run(self
                        .git()
                        .env("GIT_INDEX_FILE", stage.index())
                        .args(["ls-files", "-z"]))?;
                    let staged: HashSet<_> = records(&staged).map(path).collect();
                    absent.extend(chosen.into_iter().filter(|name| !staged.contains(*name)));
                }
                pending = Vec::new();
            }
            // Editors and Git replace a file by deleting and creating it. It must
            // not look deleted.
            absent.retain(|name| {
                let back = root.join(name).symlink_metadata().is_ok();
                if back {
                    pending.push(name);
                }
                !back
            });
            if pending.is_empty() && !failed {
                break;
            }
            if round == ROUNDS {
                let Some(gaps) = gaps.as_deref_mut() else {
                    bail!("Files keep changing: {}", pending[0].display());
                };
                gaps.extend(pending.into_iter().cloned());
                break;
            }
        }
        Ok((stage, skipped))
    }

    /// Write observed blobs directly, without consulting the live folder or index.
    pub(in crate::workspace) fn write_tree(
        &self,
        files: &BTreeMap<PathBuf, Entry>,
    ) -> Result<String> {
        let stage = Stage::new(&self.dir)?;
        let mut entries = Vec::new();
        for (path, entry) in files {
            write!(entries, "{:o} {}\t", entry.mode, entry.oid)?;
            append_path(&mut entries, path);
        }
        let mut cmd = self.git();
        cmd.env("GIT_INDEX_FILE", stage.index()).args([
            "-c",
            "core.ignoreCase=false",
            "update-index",
            "-z",
            "--index-info",
        ]);
        checked(feed(&mut cmd, &entries)?)?;
        line(
            self.git()
                .env("GIT_INDEX_FILE", stage.index())
                .arg("write-tree"),
        )
    }

    /// Fails if any source cannot be read.
    pub(in crate::workspace) fn capture(&self, root: &Path) -> Result<Capture> {
        self.image(root, false)
    }

    /// Lists unreadable paths as ignored, so that restoring this version
    /// leaves them in place.
    pub(in crate::workspace) fn capture_readable(&self, root: &Path) -> Result<Capture> {
        self.image(root, true)
    }

    fn image(&self, root: &Path, partial: bool) -> Result<Capture> {
        let head = git(root)
            .args(["rev-parse", "--verify", "--quiet", "HEAD"])
            .output()?;
        let head = head
            .status
            .success()
            .then(|| String::from_utf8_lossy(&head.stdout).trim().to_owned());
        let Scan {
            files,
            mut ignored,
            mut gaps,
        } = self.scan(root, true, partial)?;
        // Without saved snapshots, the repository has few of these objects.
        // One pack is enough even if no scan has succeeded yet.
        let fresh = !self.dir.join("refs/helix").exists()
            && !self.dir.join("packed-refs").exists()
            && !self.has_pack()?;
        let (stage, skipped_large_files) =
            self.stage(root, &files, fresh, partial.then_some(&mut gaps))?;
        let tree = line(
            self.git()
                .env("GIT_INDEX_FILE", stage.index())
                .arg("write-tree"),
        )?;
        ignored.extend(gaps.iter().map(|p| p.to_string_lossy().into_owned()));
        ignored.sort_unstable();
        ignored.dedup();
        Ok(Capture {
            gaps: partial.then_some(gaps),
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
            let known: Gaps = image.ignored.iter().map(PathBuf::from).collect();
            for name in records(&deleted) {
                // Git names an ignored folder without trying to open it.
                if covers(&known, Path::new(OsStr::from_bytes(name))) {
                    continue;
                }
                match image.root.join(OsStr::from_bytes(name)).symlink_metadata() {
                    Ok(meta) if !meta.is_file() && !meta.is_symlink() => {
                        omitted.push(String::from_utf8_lossy(name).into_owned());
                    }
                    Err(e) if !missing(&e) => return Err(e.into()),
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
        gaps: &mut Gaps,
    ) -> Result<BTreeMap<PathBuf, Entry>> {
        let (stage, _) = self.stage(root, paths, false, Some(gaps))?;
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
        None,
    )?;
    Ok(records(&bytes).map(path).collect())
}
