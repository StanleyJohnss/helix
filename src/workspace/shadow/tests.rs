use super::*;
use std::{
    os::unix::fs::{PermissionsExt, symlink},
    time::SystemTime,
};

fn files(root: &Path, count: usize) -> Result<()> {
    for i in 0..count {
        let dir = root.join(format!("d{}", i % 7));
        fs::create_dir_all(&dir)?;
        fs::write(dir.join(format!("f{i}.txt")), format!("file {i}\n"))?;
    }
    Ok(())
}

fn loose(shadow: &Shadow) -> Result<usize> {
    let counts = line(shadow.git().args(["count-objects", "-v"]))?;
    let count = counts.lines().find_map(|l| l.strip_prefix("count: "));
    Ok(count.context("Missing object count")?.parse()?)
}

#[test]
fn an_impossible_git_blob_length_is_a_read_error() -> Result<()> {
    // A truncated cat-file response can declare more bytes than a Vec can hold.
    let mut child = Command::new("/bin/sh")
        .args(["-c", r#"read -r oid && echo "$oid blob $1""#, "cat-file"])
        .arg(usize::MAX.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let out = BufReader::new(child.stdout.take().unwrap());
    let mut reader = Reader { child, out };
    assert!(reader.blob("a1").is_err());
    Ok(())
}

#[test]
fn a_large_first_scan_writes_one_pack() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let project = root.join("project");
    files(&project, 300)?;
    symlink("missing", project.join("link"))?;
    let shadow = Shadow::open(&root.join("shadow.git"))?;
    let tree = shadow.capture(&project)?.tree;
    // The trees and the link target remain separate objects.
    assert!(loose(&shadow)? < 20);
    let entries = shadow.entries(&tree)?;
    assert_eq!(entries.len(), 301);
    let mut reader = shadow.reader()?;
    for i in [0, 299] {
        let entry = &entries[&PathBuf::from(format!("d{}/f{i}.txt", i % 7))];
        assert_eq!(reader.blob(&entry.oid)?, format!("file {i}\n").as_bytes());
    }
    Ok(())
}

fn leftovers(shadow: &Shadow) -> Result<Vec<String>> {
    let mut found = vec![];
    for dir in ["objects/pack", ""] {
        for entry in fs::read_dir(shadow.dir.join(dir))? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if name.starts_with("tmp_") || name.starts_with("fast_import_crash_") {
                found.push(name);
            }
        }
    }
    Ok(found)
}

fn packs(shadow: &Shadow) -> Result<Vec<PathBuf>> {
    Ok(fs::read_dir(shadow.dir.join("objects/pack"))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .filter(|path| path.extension().is_some_and(|e| e == "pack"))
        .collect())
}

#[test]
fn unfinished_packs_never_stay() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let project = root.join("project");
    files(&project, 120)?;
    let first = Shadow::open(&root.join("first.git"))?;
    let tree = first.capture(&project)?.tree;
    let [pack] = &packs(&first)?[..] else {
        anyhow::bail!("Expected one pack")
    };

    // An earlier service was killed. Then the same import fails at its end,
    // because a folder blocks a file that it must create.
    let shadow = Shadow::open(&root.join("shadow.git"))?;
    let folder = shadow.dir.join("objects/pack");
    fs::write(folder.join("tmp_pack_old"), "partial")?;
    fs::write(shadow.dir.join("fast_import_crash_1"), "report")?;
    let keep = pack.with_extension("keep");
    fs::create_dir(folder.join(keep.file_name().unwrap()))?;
    let mut names: Vec<_> = (0..120)
        .map(|i| PathBuf::from(format!("d{}/f{i}.txt", i % 7)))
        .collect();
    // The scan's order, so that both imports end in the same pack.
    names.sort_by_key(|name| name.to_string_lossy().into_owned());
    assert!(shadow.pack(&project, &names).is_err());
    assert!(leftovers(&shadow)?.len() > 2);
    assert_eq!(shadow.capture(&project)?.tree, tree);
    assert_eq!(leftovers(&shadow)?, Vec::<String>::new());
    assert_eq!(packs(&shadow)?, Vec::<PathBuf>::new());
    Ok(())
}

#[test]
fn only_small_files_inside_the_project_are_packed_once() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let project = root.join("project");
    files(&project, 120)?;
    fs::write(project.join("large"), vec![b'x'; 100_000])?;
    let shadow = Shadow::open(&root.join("shadow.git"))?;
    shadow.capture(&project)?;
    let listed = packs(&shadow)?;
    assert_eq!(listed.len(), 1);
    let large = line(shadow.git().arg("hash-object").arg(project.join("large")))?;
    let index = line(shadow.git().arg("verify-pack").arg("-v").arg(&listed[0]))?;
    assert!(!index.contains(&large));
    // No snapshot was saved, and the files are new. They stay out of a pack.
    files(&project.join("more"), 120)?;
    shadow.capture(&project)?;
    assert_eq!(packs(&shadow)?, listed);

    // A parent folder that became a link must not lead outside.
    let other = Shadow::open(&root.join("other.git"))?;
    files(&root.join("outside"), 1)?;
    symlink(root.join("outside"), project.join("link"))?;
    other.pack(&project, &[PathBuf::from("link/d0/f0.txt")])?;
    assert_eq!(packs(&other)?, Vec::<PathBuf>::new());
    Ok(())
}

#[test]
fn raw_dirty_files_and_split_index_are_preserved() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let project = root.join("project");
    fs::create_dir(&project)?;
    run(git(&project).args(["init", "--template=", "-q"]))?;
    fs::create_dir(project.join("src"))?;
    let source = project.join("src/test.txt");
    fs::write(&source, b"original\n")?;
    run(git(&project).args(["add", "src/test.txt"]))?;
    run(git(&project).args([
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=test@example.org",
        "commit",
        "-qm",
        "Initial",
    ]))?;
    let head = line(git(&project).args(["rev-parse", "HEAD"]))?;
    for name in ["staged.bin", "unstaged.bin"] {
        fs::File::create(project.join(name))?.set_len(5 * 1024 * 1024 + 1)?;
    }
    run(git(&project).args(["add", "staged.bin"]))?;
    run(git(&project).args(["update-index", "--split-index"]))?;
    fs::write(&source, b"dirty\r\n$Id: no substitution$\r\n")?;
    fs::set_permissions(&source, fs::Permissions::from_mode(0o755))?;
    fs::write(
        project.join("src/.gitattributes"),
        b"*.txt text eol=lf ident working-tree-encoding=UTF-16 filter=test\n",
    )?;
    run(git(&project).args(["config", "filter.test.clean", "touch filter-ran"]))?;
    symlink("missing", project.join("link"))?;

    let admin = project.join(".git");
    let metadata = || -> Result<BTreeMap<PathBuf, (SystemTime, Vec<u8>)>> {
        let mut state = BTreeMap::new();
        let mut dirs = vec![admin.clone()];
        while let Some(dir) = dirs.pop() {
            for item in fs::read_dir(dir)? {
                let path = item?.path();
                if path.is_dir() {
                    dirs.push(path);
                } else {
                    state.insert(
                        path.clone(),
                        (path.metadata()?.modified()?, fs::read(path)?),
                    );
                }
            }
        }
        Ok(state)
    };
    let before = metadata()?;
    assert!(before.keys().any(|p| {
        p.file_name()
            .unwrap()
            .as_bytes()
            .starts_with(b"sharedindex.")
    }));
    let shadow = Shadow::open(&root.join("shadow.git"))?;
    let capture = shadow.capture(&project)?;
    assert_eq!(capture.head.as_ref(), Some(&head));
    assert_eq!(capture.skipped_large_files, ["unstaged.bin"]);
    let entries = shadow.entries(&capture.tree)?;
    assert!(entries.contains_key(Path::new("staged.bin")));
    assert!(!entries.contains_key(Path::new("unstaged.bin")));
    assert!(!project.join("filter-ran").exists());
    assert_eq!(metadata()?, before);

    let mut reader = shadow.reader()?;
    let text = &entries[Path::new("src/test.txt")];
    assert_eq!(text.mode, 0o100755);
    assert_eq!(reader.blob(&text.oid)?, fs::read(&source)?);
    let link = &entries[Path::new("link")];
    assert_eq!(link.mode, 0o120000);
    assert_eq!(reader.blob(&link.oid)?, b"missing");
    Ok(())
}

#[test]
fn nested_ignores_literal_paths_and_retained_trees_survive_gc() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let project = root.join("plain");
    let nested = project.join("nested");
    fs::create_dir_all(&nested)?;
    run(git(&nested).args(["init", "--template=", "-q"]))?;
    fs::write(project.join(".gitignore"), "*.log\n!keep.log\n!target/\n")?;
    fs::write(nested.join(".gitignore"), "secret\n")?;
    for name in [
        "nested/rebuild.log",
        "nested/secret",
        "nested/keep.log",
        "nested/target/cache",
        "node_modules/cache",
    ] {
        let file = project.join(name);
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, "initial\n")?;
    }
    let literal = ":file[1]\t\n";
    fs::write(project.join(literal), "start\n")?;
    let shadow = Shadow::open(&root.join("shadow.git"))?;
    let base = shadow.capture(&project)?;
    let files = shadow.entries(&base.tree)?;
    assert_eq!(files.len(), 4, "{files:?}");
    assert!(files.contains_key(Path::new("nested/keep.log")));
    assert!(files.contains_key(Path::new(literal)));
    assert_eq!(
        shadow.diff(None, &base.tree, &[], false)?["changed_files"],
        4
    );
    shadow.keep("base", &base.tree)?;

    fs::write(project.join(literal), "end\nnew\n")?;
    fs::remove_file(nested.join("keep.log"))?;
    let recorded = shadow.record(&project, &[literal.into()], &mut Gaps::new())?;
    let next = shadow.capture(&project)?;
    assert_eq!(
        recorded[Path::new(literal)],
        shadow.entries(&next.tree)?[Path::new(literal)]
    );
    let diff = shadow.diff(Some(&base.tree), &next.tree, &[literal.into()], true)?;
    assert_eq!(diff["files"], json!([literal]));
    assert_eq!(diff["insertions"], 2);
    assert_eq!(diff["deletions"], 1);
    assert!(
        diff["patch"]
            .as_str()
            .unwrap()
            .contains("-start\n+end\n+new")
    );
    shadow.keep("next", &next.tree)?;
    shadow.forget("next")?;
    shadow.keep("orphan", &next.tree)?;
    shadow.reconcile(&BTreeSet::from(["base".into()]))?;
    assert_eq!(
        line(shadow.git().args(["for-each-ref", "--format=%(refname)"]))?,
        "refs/helix/base"
    );
    shadow.gc()?;
    assert_eq!(shadow.entries(&base.tree)?, files);
    Ok(())
}

#[test]
fn self_ignoring_rules_retain_only_omitted_names_and_pruned_prefixes() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let project = root.join("plain");
    for name in [
        "target/data",
        "node_modules/private",
        "private/nested/secret",
        "keep.rs",
        "source/hidden.log",
        "source/build/target/cache",
        "source/public.rs",
    ] {
        let file = project.join(name);
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, name)?;
    }
    fs::write(
        project.join(".gitignore"),
        "*\n!keep.rs\n!source/\n!source/build/\n!source/public.rs\n",
    )?;
    let shadow = Shadow::open(&root.join("shadow.git"))?;
    let capture = shadow.capture(&project)?;
    assert_eq!(
        capture.ignored,
        [".gitignore", "private/", "source/hidden.log"]
    );
    let files = shadow.entries(&capture.tree)?;
    assert_eq!(files.len(), 2);
    assert!(files.contains_key(Path::new("keep.rs")));
    assert!(files.contains_key(Path::new("source/public.rs")));

    // An unignored directory containing only ignored files is not a rule:
    // a future restore must still be able to delete a different file in it.
    fs::create_dir(project.join("assets"))?;
    fs::write(project.join("assets/test.png"), "hidden")?;
    fs::write(project.join(".gitignore"), "*.png\n")?;
    assert_eq!(shadow.capture(&project)?.ignored, ["assets/test.png"]);
    fs::write(project.join(".gitignore"), "assets/\n")?;
    assert_eq!(shadow.capture(&project)?.ignored, ["assets/"]);
    Ok(())
}

#[test]
fn unreadable_directories_never_look_like_deletions() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let project = root.join("plain");
    let src = project.join("src");
    fs::create_dir_all(&src)?;
    fs::write(src.join("original.rs"), "keep")?;
    let shadow = Shadow::open(&root.join("shadow.git"))?;
    fs::set_permissions(&src, fs::Permissions::from_mode(0o000))?;
    let result = shadow.capture(&project);
    fs::set_permissions(&src, fs::Permissions::from_mode(0o700))?;
    assert!(result.is_err_and(|err| err.to_string().contains("src")));

    let rule = project.join(".gitignore");
    fs::write(&rule, "*.rs")?;
    fs::set_permissions(&rule, fs::Permissions::from_mode(0o000))?;
    let ignored = shadow.ignored(&project, &["src/original.rs".into()]);
    fs::set_permissions(&rule, fs::Permissions::from_mode(0o600))?;
    assert!(ignored.is_err_and(|err| err.to_string().contains(".gitignore")));

    // Git deliberately skips a symlinked ignore file when walking. The
    // link and ordinary files in the working tree are still valid sources.
    fs::rename(&rule, project.join("rules"))?;
    symlink("rules", &rule)?;
    let capture = shadow.capture(&project)?;
    let entries = shadow.entries(&capture.tree)?;
    assert_eq!(entries[Path::new(".gitignore")].mode, 0o120000);
    assert!(entries.contains_key(Path::new("src/original.rs")));
    Ok(())
}

#[test]
fn a_file_that_vanishes_during_a_scan_is_skipped() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    fs::write(root.join("here"), "text")?;
    let shadow = Shadow::open(&root.join("shadow.git"))?;
    let entries = shadow.record(
        &root,
        &["here".into(), "gone".into(), "here/gone".into()],
        &mut Gaps::new(),
    )?;
    assert_eq!(entries.keys().collect::<Vec<_>>(), [Path::new("here")]);
    Ok(())
}

#[test]
fn a_file_that_is_replaced_during_a_scan_never_looks_deleted() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let project = root.join("project");
    files(&project, 2000)?;
    let mut names: Vec<_> = (0..2000)
        .map(|i| PathBuf::from(format!("d{}/f{i}.txt", i % 7)))
        .collect();
    names.push("z".into());
    let file = project.join("z");
    let shadow = Shadow::open(&root.join("shadow.git"))?;
    // Git takes this lock after the scan has found the file missing.
    let lock = shadow.dir.join("staging/index.lock");
    for _ in 0..20 {
        let _ = fs::remove_file(&file);
        let entries = std::thread::scope(|scope| {
            let scan = scope.spawn(|| shadow.record(&project, &names, &mut Gaps::new()));
            while !scan.is_finished() && !lock.exists() {
                std::thread::yield_now();
            }
            fs::write(&file, "owner")?;
            scan.join().unwrap()
        })?;
        // On a busy Mac the file can come back too late for this scan.
        if entries.contains_key(Path::new("z")) {
            return Ok(());
        }
    }
    anyhow::bail!("The file that came back was never staged")
}

#[test]
fn files_deleted_one_after_another_never_stop_a_scan() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let project = root.join("project");
    files(&project, 3000)?;
    let shadow = Shadow::open(&root.join("shadow.git"))?;
    std::thread::scope(|scope| {
        let cleanup = scope.spawn(|| {
            for i in 0..3000 {
                fs::remove_file(project.join(format!("d{}/f{i}.txt", i % 7))).unwrap();
                std::thread::sleep(std::time::Duration::from_micros(300));
            }
        });
        while !cleanup.is_finished() {
            shadow.capture(&project)?;
        }
        Ok(())
    })
}
