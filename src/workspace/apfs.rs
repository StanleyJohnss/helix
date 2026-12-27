//! APFS workspace copies. No byte-copy fallback, even for a separate Git directory.
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashMap,
    ffi::{CString, OsStr},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    mem::MaybeUninit,
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
    process::Command,
    time::UNIX_EPOCH,
};

fn directory(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)
        .open(path)?)
}

fn identity(dir: &File) -> Result<String> {
    let meta = dir.metadata()?;
    let born = meta.created()?.duration_since(UNIX_EPOCH)?.as_nanos();
    Ok(format!("{}:{}:{}", meta.dev(), meta.ino(), born))
}

fn apfs(dir: &File) -> Result<bool> {
    let mut buf = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the descriptor is open and fstatfs initializes the result on success.
    if unsafe { libc::fstatfs(dir.as_raw_fd(), buf.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: the successful fstatfs initialized buf, including the name array.
    let name = unsafe { buf.assume_init() }.f_fstypename;
    Ok(name.map(|v| v as u8).starts_with(b"apfs\0"))
}

fn cow(source: &Path, destination: &Path) -> Result<()> {
    let source = CString::new(source.as_os_str().as_bytes())?;
    let destination = CString::new(destination.as_os_str().as_bytes())?;
    const CLONE_NOFOLLOW: u32 = 1;
    const CLONE_NOFOLLOW_ANY: u32 = 8;
    // SAFETY: the two path buffers remain live. clonefile(2) creates the
    // entire directory atomically and never replaces an existing target.
    if unsafe {
        libc::clonefile(
            source.as_ptr(),
            destination.as_ptr(),
            CLONE_NOFOLLOW | CLONE_NOFOLLOW_ANY,
        )
    } != 0
    {
        let e = io::Error::last_os_error();
        anyhow::bail!(
            "APFS clonefile failed ({e}). Forks require the same APFS volume as Helix data."
        )
    }
    Ok(())
}

// Read Git's path files without assuming that the path is UTF-8.
fn pointer(raw: &[u8]) -> Result<&Path> {
    let path = raw.strip_suffix(b"\n").unwrap_or(raw);
    let path = path.strip_suffix(b"\r").unwrap_or(path);
    ensure!(!path.is_empty(), "Empty Git directory link");
    Ok(Path::new(OsStr::from_bytes(path)))
}

fn gitfile(path: &Path) -> Result<Option<PathBuf>> {
    // A placeholder named .git in a fixture may contain no link at all.
    fs::read(path)?
        .strip_prefix(b"gitdir: ")
        .map(|bytes| pointer(bytes).map(Path::to_owned))
        .transpose()
}

// Preserve per-worktree files such as info/sparse-checkout and refs/bisect.
fn clone_missing(source: &Path, destination: &Path) -> Result<()> {
    if !source.try_exists()? {
        return Ok(());
    }
    if !destination.try_exists()? {
        return cow(source, destination);
    }
    if source.symlink_metadata()?.is_dir() && destination.symlink_metadata()?.is_dir() {
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            clone_missing(&entry.path(), &destination.join(entry.file_name()))?;
        }
    }
    Ok(())
}

fn repoint(file: &Path, prefix: &[u8], path: &Path) -> Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .truncate(true)
        .custom_flags(libc::O_NOFOLLOW_ANY)
        .open(file)?;
    f.write_all(prefix)?;
    f.write_all(path.as_os_str().as_bytes())?;
    f.write_all(b"\n")?;
    Ok(())
}

// clonefile preserves links. A Git object store or index can itself be a
// link to shared state. Keep Git's write targets local to the copy.
fn private_links(original: &Path, cloned: &Path, names: &[&str]) -> Result<()> {
    for name in names {
        let path = cloned.join(name);
        if path.is_symlink() && !path.canonicalize().is_ok_and(|p| p.starts_with(cloned)) {
            let source = original.join(name).canonicalize()?;
            super::check_root(&source)?;
            ensure!(!path.starts_with(&source), "Invalid Git metadata link");
            fs::remove_file(&path)?;
            cow(&source, &path)?;
        }
    }
    Ok(())
}

// An absolute core.worktree would direct checkouts into the owner's files.
// A linked checkout of a bare repo also needs its own non-bare configuration.
fn local_config(
    original: &Path,
    cloned: &Path,
    name: &str,
    checkout: &Path,
    from_common: bool,
) -> Result<()> {
    let file = cloned.join(name);
    if !file.is_file() && !file.is_symlink() {
        return Ok(());
    }
    private_links(original, cloned, &[name])?;
    for key in std::iter::once("core.worktree").chain(from_common.then_some("core.bare")) {
        let config = || {
            let mut command = super::shadow::git(cloned);
            // Discovery must not chdir to a stale core.worktree before we can replace it.
            command
                .env("GIT_DIR", cloned)
                .env("GIT_WORK_TREE", checkout)
                .args(["config", "--file"])
                .arg(&file);
            command
        };
        // Avoid taking a config lock in an ordinary copy. A lock file
        // from a concurrent edit may still be present in the clone.
        let value = config().args(["--get", key]).output()?;
        if value.status.code() == Some(1) {
            continue;
        }
        ensure!(
            value.status.success(),
            "Cannot read the fork's Git configuration"
        );
        let edit = if key == "core.worktree" {
            let raw = value.stdout.strip_suffix(b"\n").unwrap_or(&value.stdout);
            if cloned
                .join(OsStr::from_bytes(raw))
                .canonicalize()
                .is_ok_and(|p| p == checkout)
            {
                continue;
            }
            config()
                .args(["--replace-all", key])
                .arg(checkout)
                .output()?
        } else {
            config().args(["--unset-all", key]).output()?
        };
        ensure!(
            edit.status.success(),
            "Cannot localize the fork's Git configuration"
        );
    }
    Ok(())
}

// Only rewrite a reciprocal pair. A stale registration must not redirect
// an edit to an unrelated file under the cloned project.
fn nested_checkout(root: &Path, old: &Path, registration: &Path) -> Option<PathBuf> {
    let path = old
        .join(pointer(&fs::read(registration).ok()?).ok()?)
        .canonicalize()
        .ok()?;
    let relative = path.strip_prefix(root).ok()?;
    if path.file_name()? != OsStr::new(".git") {
        return None;
    }
    let admin = path
        .parent()?
        .join(gitfile(&path).ok().flatten()?)
        .canonicalize()
        .ok()?;
    (admin == old).then(|| relative.to_owned())
}

// Copied worktree registrations can point at the owner's other checkouts.
// Reconnect those inside this copy. Keep the rest out of Git's active registry.
fn registrations(
    source: &Path,
    destination: &Path,
    original: &Path,
    git: &Path,
    modules: &mut HashMap<PathBuf, PathBuf>,
) -> Result<()> {
    let worktrees = git.join("worktrees");
    if !worktrees.try_exists()? {
        return Ok(());
    }
    let inactive = git.join(format!("helix-inactive-{}", uuid::Uuid::new_v4()));
    if worktrees.is_symlink() {
        return Ok(fs::rename(worktrees, inactive)?);
    }
    for entry in fs::read_dir(worktrees)? {
        let entry = entry?;
        let old = original.join("worktrees").join(entry.file_name());
        let registration = entry.path().join("gitdir");
        if entry.file_type()?.is_dir()
            && let Some(relative) = nested_checkout(source, &old, &registration)
        {
            let nested = destination.join(relative);
            repoint(&nested, b"gitdir: ", &entry.path())?;
            repoint(&registration, b"", &nested)?;
            repoint(&entry.path().join("commondir"), b"", Path::new("../.."))?;
            private_links(&old, &entry.path(), &["index", "logs", "refs", "modules"])?;
            local_config(
                &old,
                &entry.path(),
                "config.worktree",
                nested.parent().context("Missing linked checkout")?,
                false,
            )?;
            if let Ok(base) = old.join("modules").canonicalize() {
                modules.insert(base, entry.path().join("modules"));
            }
        } else {
            fs::create_dir_all(&inactive)?;
            fs::rename(entry.path(), inactive.join(entry.file_name()))?;
        }
    }
    Ok(())
}

fn private_git(
    source: &Path,
    destination: &Path,
    root: &Path,
    modules: &mut HashMap<PathBuf, PathBuf>,
) -> Result<()> {
    let mut git = destination.join(".git");
    let mut admin = source.join(".git");
    let metadata = match git.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    // Linked worktrees and separately stored gitdirs must become independent.
    if !metadata.is_dir() {
        if metadata.is_file() || admin.is_file() {
            let file = if metadata.is_file() { &git } else { &admin };
            let Some(target) = gitfile(file)? else {
                return Ok(());
            };
            if target.starts_with(root) && target.canonicalize()?.starts_with(root) {
                // An enclosing repository already relinked this checkout.
                return Ok(());
            }
            admin = source.join(target);
        }
        admin = match admin.canonicalize() {
            Ok(path) => path,
            // A nested worktree keeps naming the old place after its
            // repository moved. It has no Git data to separate, but the copy
            // must not reach the owner's data if that place returns.
            Err(e) if e.kind() == io::ErrorKind::NotFound && destination != root => {
                fs::remove_file(&git)?;
                fs::write(&git, "")?;
                return repoint(&git, b"gitdir: ", &root.join(".git/helix-missing"));
            }
            Err(e) => {
                return Err(e).context("Cannot resolve the project's Git directory");
            }
        };
        super::check_root(&admin)?;
        ensure!(
            admin.join("HEAD").is_file() && !destination.starts_with(&admin),
            "Invalid Git directory"
        );
        // Submodules already have private metadata under the enclosing
        // repo's modules/ directory. Keep using that copy, including when
        // the enclosing repo was itself a linked worktree.
        let module = admin.ancestors().find_map(|base| {
            let local = modules
                .get(base)?
                .join(admin.strip_prefix(base).ok()?)
                .canonicalize()
                .ok()?;
            (local.starts_with(root) && local.join("HEAD").is_file()).then_some(local)
        });
        if metadata.is_file()
            && let Some(local) = module
        {
            repoint(&git, b"gitdir: ", &local)?;
            git = local;
        } else {
            fs::remove_file(&git)?;
            cow(&admin, &git)?;
        }
    }
    private_links(&admin, &git, &["index", "logs", "modules"])?;
    if let Ok(base) = admin.join("modules").canonicalize() {
        modules.insert(base, git.join("modules"));
    }
    let mut common = admin.clone();
    if admin.join("commondir").try_exists()? {
        common = admin
            .join(pointer(&fs::read(admin.join("commondir"))?)?)
            .canonicalize()?;
        super::check_root(&common)?;
        ensure!(
            common.join("objects").is_dir() && !destination.starts_with(&common),
            "Invalid Git common directory"
        );
        // Flatten the shared parts of gitrepository-layout(5) into this
        // worktree's own admin directory, keeping its index, HEAD and reflog.
        fs::create_dir_all(git.join("logs"))?;
        for path in [
            "objects",
            "refs",
            "packed-refs",
            "config",
            "hooks",
            "info",
            "logs/refs",
            "branches",
            "remotes",
            "shallow",
            "common",
            "reftable",
            "rr-cache",
        ] {
            clone_missing(&common.join(path), &git.join(path))?;
        }
        fs::remove_file(git.join("commondir"))?;
        if git.join("gitdir").try_exists()? {
            fs::remove_file(git.join("gitdir"))?;
        }
    }
    private_links(&common, &git, &["objects", "refs", "packed-refs"])?;
    registrations(source, destination, &admin, &git, modules)?;
    local_config(&admin, &git, "config.worktree", destination, false)?;
    local_config(&common, &git, "config", destination, common != admin)?;
    Ok(())
}

// A nested checkout can belong to an unrelated repository. Walk only
// directory entries, even under ignored source trees. Never follow links
// or scan the contents of dependency trees and Git object stores.
fn localize(source: &Path, destination: &Path) -> Result<()> {
    let mut pending = vec![destination.to_owned()];
    let mut modules = HashMap::new();
    while let Some(dir) = pending.pop() {
        let mut checkout = false;
        for item in fs::read_dir(&dir)? {
            let item = item?;
            let name = item.file_name();
            if name.eq_ignore_ascii_case(".git") {
                checkout = true;
            } else if item.file_type()?.is_dir()
                && !super::BUILD_DIRS
                    .iter()
                    .any(|build| name.eq_ignore_ascii_case(build))
            {
                pending.push(item.path());
            }
        }
        if checkout {
            let original = source.join(dir.strip_prefix(destination)?);
            private_git(&original, &dir, destination, &mut modules)?;
        }
    }
    Ok(())
}

pub(super) fn clone(source: &Path, destination: &Path) -> Result<String> {
    super::check_root(source)?;
    ensure!(
        !destination.starts_with(source),
        "Cannot clone a project into itself"
    );
    let original = directory(source)?;
    let parent = directory(destination.parent().context("Missing fork parent")?)?;
    ensure!(
        apfs(&original)? && original.metadata()?.dev() == parent.metadata()?.dev(),
        "Forks require the project and Helix data to be on the same APFS volume."
    );
    cow(source, destination)?;
    let id = identify(destination)?;
    if let Err(e) = localize(source, destination) {
        remove(destination, &id)
            .with_context(|| format!("Cannot remove incomplete fork after {e}"))?;
        return Err(e);
    }
    Ok(id)
}

pub(super) fn identify(path: &Path) -> Result<String> {
    identity(&directory(path)?)
}

pub(super) fn verify(path: &Path, expected: &str) -> Result<()> {
    ensure!(identify(path)? == expected, "Fork folder has changed");
    Ok(())
}

pub(super) fn remove(path: &Path, expected: &str) -> Result<()> {
    let dir = directory(path)?;
    ensure!(identity(&dir)? == expected, "Fork folder has changed");
    crate::scratch::clear_directory(&dir)?;
    verify(path, expected)?;
    Ok(fs::remove_dir(path)?)
}

/// Allocated bytes, including blocks still shared with other APFS copies.
pub(super) fn size(path: &Path) -> Result<u64> {
    let result = Command::new("/usr/bin/du")
        .env("BLOCKSIZE", "512")
        .arg("-sxP")
        .arg(path)
        .output()?;
    ensure!(result.status.success(), "Cannot measure fork size");
    let blocks = std::str::from_utf8(&result.stdout)?
        .split_ascii_whitespace()
        .next()
        .context("Missing fork size")?
        .parse::<u64>()?;
    Ok(blocks * 512)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn git(dir: &Path, args: &[&str]) -> Result<String> {
        let output = super::super::shadow::git(dir)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=helix@example.org",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()?;
        ensure!(
            output.status.success(),
            "Git fixture failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?.trim_end().to_owned())
    }

    fn initialize(dir: &Path) -> Result<()> {
        fs::create_dir(dir)?;
        git(dir, &["init", "-b", "main"])?;
        git(dir, &["commit", "--allow-empty", "-m", "base"])?;
        Ok(())
    }

    #[test]
    fn cloned_linked_worktree_can_stage_and_commit_without_touching_the_owner() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let main = root.join("main");
        let linked = root.join("linked");
        let fork = root.join("fork");
        fs::create_dir(&main)?;
        git(&main, &["init", "--bare", "-b", "main"])?;
        git(
            &main,
            &["worktree", "add", "--orphan", "-b", "topic", "../linked"],
        )?;
        git(&linked, &["commit", "--allow-empty", "-m", "seed"])?;
        let old = git(&linked, &["rev-parse", "HEAD"])?;
        fs::write(linked.join("source"), "owner")?;
        git(&linked, &["add", "source"])?;
        let original = main.join("worktrees/linked/index");
        let index = fs::read(&original)?;
        let config = fs::read(main.join("config"))?;
        let objects = root.join("objects");
        fs::rename(main.join("objects"), &objects)?;
        symlink(&objects, main.join("objects"))?;
        let id = clone(&linked, &fork)?;
        assert!(fork.join(".git/objects").canonicalize()?.starts_with(&fork));
        assert!(Path::new(&git(&fork, &["rev-parse", "--absolute-git-dir"])?).starts_with(&fork));
        assert_eq!(git(&fork, &["show", ":source"])?, "owner");
        fs::write(fork.join("source"), "experiment")?;
        git(&fork, &["commit", "-am", "private edit"])?;
        assert_eq!(git(&fork, &["show", "HEAD:source"])?, "experiment");
        assert_eq!(fs::read(&original)?, index);
        assert_eq!(fs::read(main.join("config"))?, config);
        assert_eq!(git(&linked, &["rev-parse", "HEAD"])?, old);
        remove(&fork, &id)
    }

    #[test]
    fn a_fork_with_read_only_folders_and_locked_files_is_removed() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let (main, fork, outside) = (root.join("main"), root.join("fork"), root.join("keep"));
        initialize(&main)?;
        fs::write(&outside, "owner")?;
        let id = clone(&main, &fork)?;
        let cache = fork.join("cache/module");
        fs::create_dir_all(&cache)?;
        fs::write(cache.join("source"), "package")?;
        symlink(&outside, cache.join("link"))?;
        for dir in [&cache, &fork.join("cache")] {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o555))?;
        }
        fs::write(fork.join("locked"), "locked")?;
        // A locked file may have another name that the owner keeps.
        let shared = root.join("shared");
        fs::write(&shared, "owner")?;
        fs::hard_link(&shared, fork.join("shared"))?;
        let flags = |flag: &str, path: &Path| -> Result<()> {
            let mut command = Command::new("/usr/bin/chflags");
            ensure!(
                command.arg(flag).arg(path).status()?.success(),
                "chflags failed"
            );
            Ok(())
        };
        flags("uchg", &fork.join("locked"))?;
        flags("uchg", &shared)?;
        remove(&fork, &id)?;
        assert!(!fork.exists());
        assert_eq!(fs::read_to_string(outside)?, "owner");
        assert!(fs::write(&shared, "changed").is_err());
        flags("nouchg", &shared)?;
        assert_eq!(fs::metadata(main)?.permissions().mode() & 0o700, 0o700);
        Ok(())
    }

    #[test]
    fn a_volume_mounted_in_a_fork_keeps_its_files() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let (main, fork, image) = (root.join("main"), root.join("fork"), root.join("v.dmg"));
        initialize(&main)?;
        let id = clone(&main, &fork)?;
        // A read-only folder makes the ordinary deletion stop.
        let (mount, cache) = (fork.join("mount"), fork.join("cache"));
        fs::create_dir(&mount)?;
        fs::create_dir(&cache)?;
        fs::write(cache.join("source"), "package")?;
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o555))?;
        let hdiutil = |args: &[&str], path: &Path| -> Result<()> {
            let output = Command::new("/usr/bin/hdiutil")
                .args(args)
                .arg(path)
                .output()?;
            ensure!(output.status.success(), "hdiutil failed");
            Ok(())
        };
        hdiutil(&["create", "-size", "4m", "-fs", "HFS+"], &image)?;
        let point = mount.to_str().context("Test path")?;
        hdiutil(&["attach", "-nobrowse", "-mountpoint", point], &image)?;
        let kept = (|| {
            fs::write(mount.join("photo"), "owner")?;
            let refused = remove(&fork, &id).is_err();
            Ok::<_, anyhow::Error>((refused, fs::read_to_string(mount.join("photo"))?))
        })();
        hdiutil(&["detach", "-force"], &mount)?;
        assert_eq!(kept?, (true, "owner".to_owned()));
        remove(&fork, &id)
    }

    #[test]
    fn a_nested_worktree_of_a_moved_repository_does_not_stop_a_fork() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let (old, main, fork) = (root.join("old"), root.join("main"), root.join("fork"));
        initialize(&old)?;
        git(&old, &["worktree", "add", "-b", "nested", "nested"])?;
        fs::write(old.join("nested/source"), "nested")?;
        fs::rename(&old, &main)?;
        let id = clone(&main, &fork)?;
        assert_eq!(fs::read_to_string(fork.join("nested/source"))?, "nested");
        // The old place may come back. The fork must not write to it.
        let pointer = fs::read_to_string(fork.join("nested/.git"))?;
        assert!(pointer.starts_with(&format!("gitdir: {}/", fork.display())));
        let second = root.join("second");
        let copy = clone(&fork, &second)?;
        let pointer = fs::read_to_string(second.join("nested/.git"))?;
        assert!(pointer.starts_with(&format!("gitdir: {}/", second.display())));
        remove(&second, &copy)?;
        assert_eq!(
            git(&fork, &["rev-parse", "HEAD"])?,
            git(&main, &["rev-parse", "HEAD"])?
        );
        // The project's own Git directory must still resolve.
        assert!(clone(&main.join("nested"), &root.join("other")).is_err());
        assert!(!root.join("other").exists());
        remove(&fork, &id)
    }

    #[test]
    fn registrations_inside_a_fork_only_point_to_its_own_worktrees() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let main = root.join("main");
        let fork = root.join("fork");
        initialize(&main)?;
        git(&main, &["worktree", "add", "-b", "sibling", "../sibling"])?;
        git(&main, &["worktree", "add", "-b", "nested", "nested"])?;
        git(&main, &["config", "extensions.worktreeConfig", "true"])?;
        for cwd in [&main, &main.join("nested")] {
            git(
                cwd,
                &[
                    "config",
                    "--worktree",
                    "core.worktree",
                    cwd.to_str().unwrap(),
                ],
            )?;
        }
        fs::write(main.join(".git/config.lock"), "pending")?;
        let id = clone(&main, &fork)?;
        let registered = git(&fork, &["worktree", "list", "--porcelain"])?;
        assert!(!registered.contains("sibling"));
        for cwd in [&fork, &fork.join("nested")] {
            assert!(registered.contains(&format!("worktree {}", cwd.display())));
            assert_eq!(
                git(cwd, &["rev-parse", "--show-toplevel"])?,
                cwd.to_string_lossy()
            );
            assert!(Path::new(&git(cwd, &["rev-parse", "--absolute-git-dir"])?).starts_with(&fork));
        }
        remove(&fork, &id)
    }

    #[test]
    fn nested_worktree_of_another_repo_never_stages_into_the_owners_index() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let repo = root.join("repo");
        let project = root.join("project");
        let fork = root.join("fork");
        initialize(&repo)?;
        fs::create_dir(&project)?;
        fs::write(project.join(".gitignore"), "nested/\n")?;
        fs::create_dir(project.join("fixture"))?;
        fs::write(project.join("fixture/.git"), "placeholder")?;
        git(
            &repo,
            &["worktree", "add", "-b", "nested", "../project/nested"],
        )?;
        let index = repo.join(".git/worktrees/nested/index");
        let before = fs::read(&index)?;
        let id = clone(&project, &fork)?;
        let nested = fork.join("nested");
        assert_eq!(
            fs::read_to_string(fork.join("fixture/.git"))?,
            "placeholder"
        );
        fs::write(nested.join("file"), "private")?;
        git(&nested, &["add", "file"])?;
        assert!(fs::read(index)? == before, "the owner's index changed");
        assert_eq!(git(&nested, &["show", ":file"])?, "private");
        assert!(Path::new(&git(&nested, &["rev-parse", "--absolute-git-dir"])?).starts_with(&fork));
        remove(&fork, &id)
    }

    #[test]
    fn a_submodule_of_a_linked_checkout_moves_with_each_fork() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let repo = root.join("repo");
        let main = root.join("main");
        let project = root.join("project");
        let fork = root.join("fork");
        let second = root.join("second");
        initialize(&repo)?;
        initialize(&main)?;
        git(&main, &["worktree", "add", "-b", "topic", "../project"])?;
        git(
            &project,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "../repo",
                "vendor/library",
            ],
        )?;
        git(&project, &["commit", "-am", "Add library"])?;
        let module = project.join("vendor/library");
        let admin = PathBuf::from(git(&module, &["rev-parse", "--absolute-git-dir"])?);
        repoint(&module.join(".git"), b"gitdir: ", &admin)?;
        let before = fs::read(admin.join("index"))?;
        let id = clone(&project, &fork)?;
        let id2 = clone(&fork, &second)?;
        remove(&fork, &id)?;
        let nested = second.join("vendor/library");
        assert_eq!(
            git(&nested, &["rev-parse", "--show-toplevel"])?,
            nested.to_string_lossy()
        );
        assert_eq!(
            git(&nested, &["rev-parse", "--absolute-git-dir"])?,
            second.join(".git/modules/vendor/library").to_string_lossy()
        );
        assert!(git(&second, &["submodule", "status"])?.contains("vendor/library"));
        fs::write(nested.join("file"), "private")?;
        git(&nested, &["add", "file"])?;
        assert!(fs::read(admin.join("index"))? == before);
        assert_eq!(git(&nested, &["show", ":file"])?, "private");
        remove(&second, &id2)
    }

    #[test]
    fn discard_only_removes_the_original_copy_and_never_follows_links() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let project = root.join("project");
        let fork = root.join("fork");
        fs::create_dir(&project)?;
        fs::write(project.join("source"), "keep")?;
        symlink(&project, project.join("link"))?;
        let id = clone(&project, &fork)?;
        assert!(size(&fork)? > 0);
        assert!(clone(&project, &fork).is_err());
        let moved = root.join("saved");
        fs::rename(&fork, &moved)?;
        symlink(&project, &fork)?;
        assert!(remove(&fork, &id).is_err());
        fs::remove_file(&fork)?;
        fs::create_dir(&fork)?;
        assert!(remove(&fork, &id).is_err());
        assert!(fork.is_dir());
        remove(&moved, &id)?;
        assert!(!moved.exists());
        assert_eq!(fs::read_to_string(project.join("source"))?, "keep");
        Ok(())
    }
}
