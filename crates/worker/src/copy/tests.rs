use super::{CONFLICT, Change, Layout, apply, apply_scanned, changes, create, discard};
use std::fs;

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

    let files = reviewed(&list);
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
    let files = reviewed(&list);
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
