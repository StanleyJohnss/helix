//! Files from other producers. Set HELIX_OFFICE_FOREIGN to a folder of .docx
//! and .pptx files to check them all. On macOS a textutil file is checked too.
use helix_documents::{Change, compare, edit, open, read, search};
use std::path::{Path, PathBuf};

fn check(path: &Path, bytes: &[u8]) {
    let name = path.display();
    let opened = open(path, bytes).unwrap_or_else(|e| panic!("{name}: {e:#}"));
    let text = read(path, bytes, None, 1_000_000).unwrap().text;
    if std::env::var_os("HELIX_OFFICE_PRINT").is_some() {
        println!(
            "== {name}\n{text}{}",
            serde_json::to_string(&opened.model).unwrap()
        );
    }
    // Change one word of the first paragraph or shape that has one.
    let word = text
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| w.len() > 3 && !["slide", "shape", "Table", "Notes"].contains(w))
        .find(|w| search(path, bytes, w, 5).unwrap().len() == 1);
    let Some(word) = word else {
        return;
    };
    let change = Change {
        find: Some(word.to_owned()),
        replace: Some("Zebra".to_owned()),
        all: true,
        ..Change::default()
    };
    let edited = edit(path, bytes, &[change]).unwrap_or_else(|e| panic!("{name} {word}: {e:#}"));
    open(path, &edited).unwrap();
    assert!(
        !search(path, &edited, "Zebra", 5).unwrap().is_empty(),
        "{name}"
    );
    let differences = compare(path, bytes, &edited).unwrap();
    let reverts: Vec<_> = differences
        .iter()
        .filter_map(|d| d.revert.clone())
        .collect();
    assert!(!reverts.is_empty(), "{name}: {differences:#?}");
    let back = edit(path, &edited, &reverts).unwrap();
    assert_eq!(
        read(path, &back, None, 1_000_000).unwrap().text,
        text,
        "{name}"
    );
}

#[test]
fn foreign_files() {
    let Some(dir) = std::env::var_os("HELIX_OFFICE_FOREIGN") else {
        return;
    };
    for entry in std::fs::read_dir(PathBuf::from(dir)).unwrap() {
        let path = entry.unwrap().path();
        if matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("docx" | "pptx")
        ) {
            check(&path, &std::fs::read(&path).unwrap());
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn textutil_output() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("a.html");
    let target = dir.path().join("a.docx");
    std::fs::write(
        &source,
        "<meta charset=\"utf-8\"><h1>Heading words</h1><p>Some <b>bold</b> text.</p><ul><li>alpha</li></ul><table><tr><td>cell</td></tr></table>",
    )
    .unwrap();
    let converted = std::process::Command::new("textutil")
        .args(["-convert", "docx", "-output"])
        .arg(&target)
        .arg(&source)
        .status();
    if !converted.is_ok_and(|s| s.success()) {
        return;
    }
    check(&target, &std::fs::read(&target).unwrap());
}
