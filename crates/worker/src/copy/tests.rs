use super::{
    CONFLICT, Change, Layout, MAX_CONTENT,
    access::{names, open_at, open_root, open_subdir},
    apply, apply_scanned, changes, clean, create, discard, refresh,
    replace::{Content, Next, exchange},
    reset,
};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
};

fn layout() -> (tempfile::TempDir, Layout) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let original = root.join("original");
    fs::create_dir_all(original.join("src")).unwrap();
    fs::write(original.join("src/lib.rs"), "fn a() {}\n").unwrap();
    fs::write(original.join("README.md"), "hello\n").unwrap();
    let layout = Layout {
        original,
        base: root.join("store/base"),
        work: root.join("store/workspace"),
    };
    create(&layout).unwrap();
    (dir, layout)
}

fn entries(changes: &[Change]) -> Vec<(&str, &str)> {
    changes
        .iter()
        .map(|c| (c.path.as_str(), c.status))
        .collect()
}

fn reviewed(changes: &[Change]) -> Vec<(String, String)> {
    changes
        .iter()
        .map(|c| (c.path.clone(), c.digest.clone()))
        .collect()
}

/// Only APFS exchanges two files. FAT reports success and replaces one.
#[test]
fn apply_works_on_external_volumes() {
    struct Volume(PathBuf);
    impl Drop for Volume {
        fn drop(&mut self) {
            let _ = hdiutil(&["detach", "-quiet", "-force"], &self.0);
        }
    }
    fn hdiutil(args: &[&str], path: &Path) -> bool {
        std::process::Command::new("/usr/bin/hdiutil")
            .args(args)
            .arg(path)
            .status()
            .is_ok_and(|s| s.success())
    }
    for kind in ["MS-DOS", "ExFAT", "HFS+"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (image, disk) = (root.join("disk.dmg"), root.join("disk"));
        fs::create_dir(&disk).unwrap();
        let new = ["create", "-quiet", "-size", "20m", "-fs", kind];
        assert!(hdiutil(&new, &image), "{kind}");
        let mount = ["attach", "-quiet", "-nobrowse", "-mountpoint"];
        let mount = [&mount[..], &[disk.to_str().unwrap()]].concat();
        assert!(hdiutil(&mount, &image), "{kind}");
        let _volume = Volume(disk.clone());
        let layout = Layout {
            original: disk.join("original"),
            base: root.join("store/base"),
            work: root.join("store/workspace"),
        };
        fs::create_dir(&layout.original).unwrap();
        fs::write(layout.original.join("edited"), "first").unwrap();
        fs::write(layout.original.join("deleted"), "old").unwrap();
        create(&layout).unwrap();
        fs::remove_file(layout.work.join("deleted")).unwrap();
        // FAT and exFAT keep no executable bit, which must not look like
        // an edit by the owner when a file is applied again.
        for text in ["second", "third"] {
            for name in ["edited", "added"] {
                let path = layout.work.join(name);
                let _ = fs::remove_file(&path);
                fs::write(path, text).unwrap();
            }
            let files = reviewed(&changes(&layout).unwrap().0);
            let result = apply(&layout, &files).unwrap();
            assert!(result.skipped.is_empty(), "{kind}: {result:?}");
            for name in ["edited", "added"] {
                let path = layout.original.join(name);
                assert_eq!(fs::read_to_string(path).unwrap(), text, "{kind}");
            }
        }
        assert!(!layout.original.join("deleted").exists(), "{kind}");
    }
}

#[test]
fn discard_restores_one_reviewed_file_and_leaves_the_rest() {
    let (_dir, layout) = layout();
    fs::write(layout.work.join("README.md"), "changed\n").unwrap();
    fs::write(layout.work.join("src/lib.rs"), "fn b() {}\n").unwrap();
    fs::write(layout.work.join("new.txt"), "new\n").unwrap();
    let (list, _) = changes(&layout).unwrap();
    let pick = |name: &str| {
        let change = list.iter().find(|c| c.path == name).unwrap();
        (change.path.clone(), change.digest.clone())
    };
    let done = discard(&layout, &[pick("README.md"), pick("new.txt")]).unwrap();
    assert_eq!(done.applied, ["README.md", "new.txt"]);
    assert_eq!(
        fs::read_to_string(layout.work.join("README.md")).unwrap(),
        "hello\n"
    );
    assert!(!layout.work.join("new.txt").exists());
    assert_eq!(
        fs::read_to_string(layout.work.join("src/lib.rs")).unwrap(),
        "fn b() {}\n"
    );
    let stale = discard(&layout, &[("src/lib.rs".into(), "old".into())]).unwrap();
    assert!(stale.applied.is_empty() && stale.skipped.len() == 1);
}

#[test]
fn reviewed_changes_reach_the_original_only_when_applied() {
    let (_dir, l) = layout();
    assert!(changes(&l).unwrap().0.is_empty());
    fs::write(l.work.join("src/lib.rs"), "fn b() {}\n").unwrap();
    fs::write(l.work.join("new.txt"), "new\n").unwrap();
    fs::remove_file(l.work.join("README.md")).unwrap();
    fs::create_dir_all(l.work.join("target/debug")).unwrap();
    fs::write(l.work.join("target/debug/out"), "x").unwrap();
    let (list, truncated) = changes(&l).unwrap();
    assert!(!truncated);
    assert_eq!(
        entries(&list),
        [
            ("README.md", "deleted"),
            ("new.txt", "added"),
            ("src/lib.rs", "modified")
        ]
    );
    assert!(list[2].diff.as_deref().unwrap().contains("+fn b() {}"));
    assert_eq!(
        fs::read_to_string(l.original.join("src/lib.rs")).unwrap(),
        "fn a() {}\n"
    );

    let files: Vec<(String, String)> = list
        .iter()
        .map(|c| (c.path.clone(), c.digest.clone()))
        .collect();
    let done = apply(&l, &files).unwrap();
    assert_eq!(done.applied.len(), 3, "{:?}", done.skipped);
    assert_eq!(
        fs::read_to_string(l.original.join("src/lib.rs")).unwrap(),
        "fn b() {}\n"
    );
    assert!(!l.original.join("README.md").exists());
    assert!(!l.original.join("target").exists());
    assert!(changes(&l).unwrap().0.is_empty());
}

#[test]
fn a_file_changed_after_review_is_not_applied() {
    let (_dir, l) = layout();
    fs::write(l.work.join("src/lib.rs"), "reviewed\n").unwrap();
    let digest = changes(&l).unwrap().0[0].digest.clone();
    fs::write(l.work.join("src/lib.rs"), "swapped\n").unwrap();
    let done = apply(&l, &[("src/lib.rs".into(), digest)]).unwrap();
    assert!(done.applied.is_empty());
    assert_eq!(
        fs::read_to_string(l.original.join("src/lib.rs")).unwrap(),
        "fn a() {}\n"
    );
}

#[test]
fn owner_edits_in_the_original_are_conflicts() {
    let (_dir, l) = layout();
    fs::write(l.work.join("README.md"), "agent\n").unwrap();
    fs::write(l.original.join("README.md"), "owner\n").unwrap();
    let list = changes(&l).unwrap().0;
    assert!(list[0].conflict && !list[0].applicable);
    let done = apply(&l, &[("README.md".into(), list[0].digest.clone())]).unwrap();
    assert!(done.applied.is_empty());
    assert_eq!(
        fs::read_to_string(l.original.join("README.md")).unwrap(),
        "owner\n"
    );
}

#[test]
fn owner_edits_saved_while_applying_are_kept() {
    let (_dir, l) = layout();
    fs::write(l.work.join("README.md"), "agent\n").unwrap();
    fs::write(l.work.join("new.txt"), "agent\n").unwrap();
    fs::remove_file(l.work.join("src/lib.rs")).unwrap();
    let list = changes(&l).unwrap().0;
    let files: Vec<(String, String)> = list
        .iter()
        .map(|c| (c.path.clone(), c.digest.clone()))
        .collect();
    // The owner saves after the scan and before the files are written.
    for name in ["README.md", "new.txt", "src/lib.rs"] {
        fs::write(l.original.join(name), "owner\n").unwrap();
    }
    let done = apply_scanned(&l, &list, &files).unwrap();
    for name in ["README.md", "new.txt", "src/lib.rs"] {
        assert_eq!(
            fs::read_to_string(l.original.join(name)).ok().as_deref(),
            Some("owner\n"),
            "{name}"
        );
    }
    assert!(done.applied.is_empty(), "{:?}", done.applied);
    assert!(done.skipped.iter().all(|(_, why)| why == CONFLICT));
    assert_eq!(fs::read_dir(&l.original).unwrap().count(), 3);
    assert!(changes(&l).unwrap().0.iter().all(|c| c.conflict));
}

#[test]
fn an_edit_that_keeps_size_and_time_is_still_a_conflict() {
    let (_dir, l) = layout();
    fs::write(l.work.join("README.md"), "agent\n").unwrap();
    fs::remove_file(l.work.join("src/lib.rs")).unwrap();
    // Sync tools restore timestamps.
    for (name, text) in [("README.md", "owner\n"), ("src/lib.rs", "fn z() {}\n")] {
        let path = l.original.join(name);
        let time = fs::metadata(&path).unwrap().modified().unwrap();
        fs::write(&path, text).unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(time).unwrap();
    }
    let list = changes(&l).unwrap().0;
    let done = apply(&l, &reviewed(&list)).unwrap();
    assert!(done.applied.is_empty(), "{:?}", done.applied);
    assert_eq!(
        fs::read_to_string(l.original.join("README.md")).unwrap(),
        "owner\n"
    );
    assert!(l.original.join("src/lib.rs").exists());
}

#[test]
fn a_file_the_task_made_again_is_not_deleted() {
    let (_dir, l) = layout();
    fs::write(l.original.join("NOTES.md"), "notes\n").unwrap();
    reset(&l).unwrap();
    for name in ["NOTES.md", "README.md"] {
        fs::remove_file(l.work.join(name)).unwrap();
    }
    let list = changes(&l).unwrap().0;
    for name in ["NOTES.md", "README.md"] {
        fs::write(l.work.join(name), "again\n").unwrap();
    }
    let done = apply_scanned(&l, &list, &reviewed(&list)).unwrap();
    assert!(done.applied.is_empty(), "{:?}", done.applied);
    assert!(l.original.join("NOTES.md").exists());
    assert!(l.original.join("README.md").exists());
}

#[test]
fn a_skipped_file_leaves_no_folder_behind() {
    let (_dir, l) = layout();
    fs::write(l.work.join("src/lib.rs"), "agent\n").unwrap();
    let list = changes(&l).unwrap().0;
    fs::remove_dir_all(l.original.join("src")).unwrap();
    let done = apply_scanned(&l, &list, &reviewed(&list)).unwrap();
    assert!(done.applied.is_empty());
    assert!(!l.original.join("src").exists());
}

#[test]
fn a_folder_that_cannot_be_read_is_not_a_deletion() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, l) = layout();
    let lock = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    lock(&l.work.join("src"), 0);
    let list = changes(&l).unwrap().0;
    lock(&l.work.join("src"), 0o755);
    assert_eq!(entries(&list), [("src", "binary")]);
    assert!(!list[0].applicable);

    lock(&l.original.join("src"), 0);
    refresh(&l).unwrap();
    lock(&l.original.join("src"), 0o755);
    assert!(l.work.join("src/lib.rs").exists());
    assert!(l.base.join("src/lib.rs").exists());
}

#[test]
fn a_folder_can_replace_a_file() {
    let (_dir, l) = layout();
    fs::remove_file(l.work.join("README.md")).unwrap();
    fs::create_dir(l.work.join("README.md")).unwrap();
    fs::write(l.work.join("README.md/part"), "x\n").unwrap();
    // The new path is free only once the file is gone.
    for _ in 0..2 {
        let list = changes(&l).unwrap().0;
        apply(&l, &reviewed(&list)).unwrap();
    }
    assert!(l.original.join("README.md/part").exists());
    assert!(changes(&l).unwrap().0.is_empty());
}

#[test]
fn a_rename_that_changes_only_case_is_applied() {
    let (_dir, l) = layout();
    fs::rename(l.work.join("README.md"), l.work.join("readme.md")).unwrap();
    for _ in 0..2 {
        let list = changes(&l).unwrap().0;
        apply(&l, &reviewed(&list)).unwrap();
    }
    let names = names(&open_root(&l.original).unwrap()).unwrap();
    assert!(names.iter().any(|n| n == "readme.md"), "{names:?}");
    assert!(changes(&l).unwrap().0.is_empty());
}

#[test]
fn a_locked_folder_in_the_original_keeps_the_rest_reviewable() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, l) = layout();
    fs::write(l.work.join("README.md"), "agent\n").unwrap();
    fs::write(l.work.join("src/lib.rs"), "agent\n").unwrap();
    let src = l.original.join("src");
    fs::set_permissions(&src, fs::Permissions::from_mode(0o000)).unwrap();
    let list = changes(&l);
    fs::set_permissions(&src, fs::Permissions::from_mode(0o755)).unwrap();
    let list = list.unwrap().0;
    assert!(list[0].applicable && !list[0].conflict);
    assert!(list[1].conflict && !list[1].applicable);
}

#[test]
fn deep_folders_are_compared_and_deleted() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, l) = layout();
    // Deeper than the descriptor limit and longer than PATH_MAX.
    let mut dir = open_root(&l.work).unwrap();
    for _ in 0..280 {
        let name = OsStr::new("deep");
        // SAFETY: dir remains open and the component is a static C string.
        unsafe { libc::mkdirat(dir.as_raw_fd(), c"deep".as_ptr(), 0o755) };
        dir = open_subdir(&dir, name).unwrap();
    }
    let flags = libc::O_WRONLY | libc::O_CREAT;
    open_at(&dir, OsStr::new("file"), flags, 0o600).unwrap();
    assert_eq!(changes(&l).unwrap().0.len(), 1);
    fs::set_permissions(&l.work, fs::Permissions::from_mode(0o000)).unwrap();
    reset(&l).unwrap();
    assert_eq!(fs::read_dir(l.work.parent().unwrap()).unwrap().count(), 2);
}

/// The service runs with 256 descriptors. Run the tests under
/// `ulimit -n 256` to check that limit here.
#[test]
fn many_folders_are_compared_and_deleted() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, l) = layout();
    for n in 0..600 {
        let dir = l.original.join(format!("packages/{n}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("index"), "x").unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    }
    reset(&l).unwrap();
    for n in 0..600 {
        fs::write(l.work.join(format!("packages/{n}/index")), "agent").unwrap();
    }
    assert_eq!(changes(&l).unwrap().0.len(), 600);
    reset(&l).unwrap();
    assert_eq!(fs::read_dir(l.work.parent().unwrap()).unwrap().count(), 2);
    for n in 0..600 {
        let dir = l.original.join(format!("packages/{n}"));
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn a_project_locked_in_finder_gets_a_copy() {
    let (_dir, l) = layout();
    let flags = |path: &Path, value: &str| {
        let done = std::process::Command::new("/usr/bin/chflags")
            .arg(value)
            .arg(path)
            .status();
        assert!(done.unwrap().success());
    };
    let locked = [l.original.join("README.md"), l.original.join("src")];
    for path in locked.iter().chain([&l.original]) {
        flags(path, "uchg");
    }
    let first = reset(&l);
    let second = reset(&l);
    let left = fs::read_dir(l.work.parent().unwrap()).unwrap().count();
    let kept = fs::write(l.original.join("README.md"), "x").is_err();
    for path in [&l.original].into_iter().chain(&locked) {
        flags(path, "nouchg");
    }
    assert!(first.is_ok() && second.is_ok(), "{first:?} {second:?}");
    assert_eq!(left, 2);
    assert!(kept, "The original stays locked");
    assert!(changes(&l).unwrap().0.is_empty());
}

#[test]
fn a_save_at_the_moment_of_the_exchange_is_put_back() {
    let dir = tempfile::tempdir().unwrap();
    let root = open_root(dir.path()).unwrap();
    let file = dir.path().join("file");
    let name = OsStr::new("file");
    let old = Content {
        size: 4,
        exec: false,
        hash: Sha256::digest("base").into(),
    };
    let cases: [(Option<&Content>, Next); 3] = [
        (Some(&old), Some((b"next", false))),
        (Some(&old), None),
        (None, Some((b"next", false))),
    ];
    for (old, next) in cases {
        fs::write(&file, "save").unwrap();
        let error = exchange(&root, name, old, next).unwrap_err();
        assert_eq!(error.to_string(), CONFLICT);
        assert_eq!(fs::read_to_string(&file).unwrap(), "save");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    fs::write(&file, "base").unwrap();
    exchange(&root, name, Some(&old), Some((b"next", false))).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "next");
    fs::write(&file, "base").unwrap();
    exchange(&root, name, Some(&old), None).unwrap();
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn an_interrupted_copy_is_made_again() {
    let (_dir, l) = layout();
    // Stopped between the two clones, or between the two removals.
    fs::remove_dir_all(&l.work).unwrap();
    fs::write(l.base.join("README.md"), "older state\n").unwrap();
    create(&l).unwrap();
    assert!(changes(&l).unwrap().0.is_empty());
    assert_eq!(
        fs::read_to_string(l.work.join("README.md")).unwrap(),
        "hello\n"
    );
}

#[test]
fn a_reset_never_leaves_part_of_the_copy_in_use() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, l) = layout();
    // Tools such as Go keep read-only folders, which cannot be emptied.
    let locked = l.work.join("cache");
    fs::create_dir(&locked).unwrap();
    fs::write(locked.join("module"), "x").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    fs::write(l.work.join("README.md"), "agent\n").unwrap();
    let result = reset(&l);
    assert!(result.is_ok(), "{result:?}");
    assert!(!l.work.join("cache").exists());
    assert!(changes(&l).unwrap().0.is_empty());
    assert_eq!(fs::read_dir(l.work.parent().unwrap()).unwrap().count(), 2);
}

#[test]
fn links_are_shown_but_never_followed_or_applied() {
    let (dir, l) = layout();
    let secret = dir.path().join("secret");
    fs::write(&secret, "private").unwrap();
    // A job replaces a folder with a link to a secret location.
    fs::remove_dir_all(l.work.join("src")).unwrap();
    std::os::unix::fs::symlink(dir.path(), l.work.join("src")).unwrap();
    std::os::unix::fs::symlink(&secret, l.work.join("key")).unwrap();
    let list = changes(&l).unwrap().0;
    assert!(
        list.iter()
            .all(|c| c.diff.as_deref().is_none_or(|d| !d.contains("private")))
    );
    let link = list.iter().find(|c| c.path == "key").unwrap();
    assert_eq!(link.status, "symlink");
    let files: Vec<(String, String)> = list
        .iter()
        .map(|c| (c.path.clone(), c.digest.clone()))
        .collect();
    let done = apply(&l, &files).unwrap();
    assert!(!done.applied.iter().any(|p| p == "key" || p == "src"));
    assert!(!l.original.join("key").exists());
}

#[test]
fn hooks_and_build_scripts_are_flagged_and_git_is_ignored() {
    let (_dir, l) = layout();
    fs::create_dir_all(l.work.join(".git/hooks")).unwrap();
    fs::write(l.work.join(".git/hooks/pre-commit"), "evil").unwrap();
    fs::write(l.work.join("build.rs"), "fn main() {}\n").unwrap();
    let list = changes(&l).unwrap().0;
    assert_eq!(entries(&list), [("build.rs", "added")]);
    assert!(list[0].runs_code);
    assert!(
        apply(&l, &[(".git/hooks/pre-commit".into(), "x".into())])
            .unwrap()
            .applied
            .is_empty()
    );
}

#[test]
fn case_and_invisible_variants_of_git_are_ignored() {
    let (_dir, l) = layout();
    fs::create_dir_all(l.work.join(".Git/hooks")).unwrap();
    fs::write(l.work.join(".Git/config"), "[core]\nfsmonitor = evil\n").unwrap();
    fs::create_dir_all(l.work.join("TARGET")).unwrap();
    fs::write(l.work.join("TARGET/out"), "x").unwrap();
    assert!(changes(&l).unwrap().0.is_empty());
    assert!(clean(".GIT/config").is_err());
    assert!(clean(".g\u{200c}it/config").is_err());
}

#[test]
fn large_and_binary_files_are_listed_but_not_applicable() {
    let (_dir, l) = layout();
    fs::write(l.work.join("blob.bin"), [0u8, 159, 146, 150]).unwrap();
    let big = fs::File::create(l.work.join("huge")).unwrap();
    big.set_len(MAX_CONTENT + 1).unwrap();
    let list = changes(&l).unwrap().0;
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|c| !c.applicable && c.diff.is_none()));
}

#[test]
fn refresh_follows_the_original_and_keeps_the_copy_history() {
    let (_dir, l) = layout();
    fs::create_dir_all(l.work.join(".git")).unwrap();
    fs::write(l.work.join(".git/HEAD"), "ref: refs/heads/agent\n").unwrap();
    fs::write(l.original.join("README.md"), "owner edit\n").unwrap();
    fs::write(l.original.join("added.txt"), "new\n").unwrap();
    fs::remove_file(l.original.join("src/lib.rs")).unwrap();
    refresh(&l).unwrap();
    assert_eq!(
        fs::read_to_string(l.work.join("README.md")).unwrap(),
        "owner edit\n"
    );
    assert!(l.work.join("added.txt").exists() && !l.work.join("src/lib.rs").exists());
    assert!(l.work.join(".git/HEAD").exists());
    assert!(changes(&l).unwrap().0.is_empty());
}

#[test]
fn mode_changes_keep_the_owner_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, l) = layout();
    fs::set_permissions(l.work.join("README.md"), fs::Permissions::from_mode(0o755)).unwrap();
    let list = changes(&l).unwrap().0;
    assert_eq!(entries(&list), [("README.md", "mode")]);
    assert!(list[0].runs_code);
    apply(&l, &[("README.md".into(), list[0].digest.clone())]).unwrap();
    let mode = fs::metadata(l.original.join("README.md"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111 & (mode & 0o444) >> 2);
}
