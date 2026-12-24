use helix_documents::{Change, compare, edit, open, read, search};
use std::path::Path;

fn change(json: serde_json::Value) -> Change {
    serde_json::from_value(json).unwrap()
}

fn run(source: &[u8], changes: &[serde_json::Value]) -> anyhow::Result<Vec<u8>> {
    let changes: Vec<_> = changes.iter().cloned().map(change).collect();
    edit(Path::new("a.txt"), source, &changes)
}

#[test]
fn keeps_line_endings_and_encoding() {
    let source = b"\xef\xbb\xbfone\r\ntwo\r\nthree";
    let out = run(
        source,
        &[serde_json::json!({"at": "line=2", "text": "2\nzwei"})],
    )
    .unwrap();
    assert_eq!(out, b"\xef\xbb\xbfone\r\n2\r\nzwei\r\nthree");
    let out = run(
        source,
        &[serde_json::json!({"at": "line=3", "insert": "after", "text": "four"})],
    )
    .unwrap();
    assert_eq!(out, b"\xef\xbb\xbfone\r\ntwo\r\nthree\r\nfour");
    let out = run(
        source,
        &[serde_json::json!({"at": "line=3", "delete": true})],
    )
    .unwrap();
    assert_eq!(out, b"\xef\xbb\xbfone\r\ntwo");
    let out = run(
        source,
        &[serde_json::json!({"find": "two\nthree", "replace": "x"})],
    )
    .unwrap();
    assert_eq!(out, b"\xef\xbb\xbfone\r\nx");

    let utf16: Vec<u8> = "\u{feff}a\nб\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let out = run(&utf16, &[serde_json::json!({"find": "б", "replace": "в"})]).unwrap();
    let expected: Vec<u8> = "\u{feff}a\nв\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert_eq!(out, expected);

    // Windows-1251 "Привет мир".
    let cyrillic = b"\xcf\xf0\xe8\xe2\xe5\xf2 \xec\xe8\xf0\n";
    let hits = search(Path::new("a.txt"), cyrillic, "МИР", 3).unwrap();
    assert_eq!(hits[0].at, "line=1");
    let out = run(
        cyrillic,
        &[serde_json::json!({"find": "мир", "replace": "Мир"})],
    )
    .unwrap();
    assert_eq!(out, b"\xcf\xf0\xe8\xe2\xe5\xf2 \xcc\xe8\xf0\n");
    assert!(
        run(
            cyrillic,
            &[serde_json::json!({"at": "line=1", "text": "日"})]
        )
        .is_err()
    );
    assert!(
        helix_documents::kind(Path::new("a.txt"), b"\x01\x02\xff\xfe\x80\x81")
            == helix_documents::Kind::Other
    );
}

#[test]
fn reads_and_describes() {
    let path = Path::new("x/run");
    let source = b"#!/usr/bin/env python3\nprint(1)\n";
    let model = open(path, source).unwrap().model;
    assert_eq!(model["language"], "python");
    assert_eq!(model["lines"], 2);
    let big = "0123456789\n".repeat(300_000);
    let model = open(Path::new("a.md"), big.as_bytes()).unwrap().model;
    assert_eq!(model["truncated"], true);
    assert_eq!(model["markdown"], true);
    assert_eq!(model["lines"], 300_000);
    let excerpt = read(Path::new("a.md"), big.as_bytes(), None, 50).unwrap();
    assert_eq!(excerpt.next.as_deref(), Some("line=3"));
}

#[test]
fn reverting_differences_restores_the_file() {
    let path = Path::new("a.txt");
    for (old, new) in [
        ("a\nb\nc\n", "a\nB\nc\nd\n"),
        ("a\n\nb\nc", "a\nb\nc"),
        ("a\nb\n\n", "a\n"),
        ("x\ny\n", "new\nx\n"),
    ] {
        let differences = compare(path, old.as_bytes(), new.as_bytes()).unwrap();
        assert!(!differences.is_empty());
        let changes: Vec<_> = differences
            .iter()
            .map(|d| d.revert.clone().unwrap())
            .collect();
        let back = edit(path, new.as_bytes(), &changes).unwrap();
        assert_eq!(String::from_utf8(back).unwrap(), old, "{differences:#?}");
    }
}
