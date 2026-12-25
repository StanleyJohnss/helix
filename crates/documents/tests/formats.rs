use helix_documents::{Kind, edit, kind, read};
use std::path::Path;

#[test]
fn a_broken_office_file_is_never_treated_as_text() {
    for name in ["empty.docx", "empty.xlsx", "empty.pptx", "empty.pdf"] {
        assert_eq!(kind(Path::new(name), b""), Kind::Other, "{name}");
        assert_eq!(kind(Path::new(name), b"plain words"), Kind::Other, "{name}");
    }
    let change = serde_json::from_value(
        serde_json::json!([{"at":"line=1","insert":"after","text":"typed"}]),
    )
    .unwrap();
    let change: Vec<helix_documents::Change> = change;
    assert!(edit(Path::new("empty.docx"), b"", &change).is_err());
    assert_eq!(kind(Path::new("empty.txt"), b""), Kind::Text);
    assert_eq!(kind(Path::new("scan.pdf"), b"\n\n%PDF-1.7\n"), Kind::Pdf);
}

#[test]
fn a_cut_line_says_so() {
    let text = format!("{} needle\nnext", "x".repeat(100_000));
    let excerpt = read(Path::new("one.txt"), text.as_bytes(), None, 24 * 1024).unwrap();
    assert!(
        excerpt
            .text
            .contains("more bytes of this line are not shown")
    );
    assert_eq!(excerpt.next.as_deref(), Some("line=2"));
}

fn changed(bytes: &[u8], changes: serde_json::Value) -> Vec<u8> {
    let changes: Vec<helix_documents::Change> = serde_json::from_value(changes).unwrap();
    edit(Path::new("a.txt"), bytes, &changes).unwrap()
}

#[test]
fn text_edits_keep_encoding_line_ends_and_the_missing_final_newline() {
    let second = serde_json::json!([{"at":"line=2","text":"дом"}]);
    assert_eq!(
        changed("раз\r\nдва\r\nтри".as_bytes(), second.clone()),
        "раз\r\nдом\r\nтри".as_bytes()
    );
    let utf16 = |text: &str| -> Vec<u8> {
        std::iter::once(0xfeffu16)
            .chain(text.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect()
    };
    assert_eq!(
        changed(&utf16("раз\r\nдва\r\n"), second.clone()),
        utf16("раз\r\nдом\r\n")
    );
    let cp1251 = |text: &str| encoding_rs::WINDOWS_1251.encode(text).0.into_owned();
    assert_eq!(
        changed(&cp1251("раз\nдва\n\n"), second),
        cp1251("раз\nдом\n\n")
    );
    let emoji = serde_json::from_value::<Vec<helix_documents::Change>>(
        serde_json::json!([{"at":"line=1","text":"🙂"}]),
    )
    .unwrap();
    assert!(edit(Path::new("a.txt"), &cp1251("привет"), &emoji).is_err());
}

#[test]
fn a_large_file_is_shown_in_part_and_edited_whole() {
    let line = format!("{}\n", "x".repeat(1023));
    let text = line.repeat(3000);
    let path = Path::new("big.txt");
    let model = helix_documents::open(path, text.as_bytes()).unwrap().model;
    assert_eq!(model["truncated"], true);
    assert_eq!(model["lines"], 3000);
    assert!(model["text"].as_str().unwrap().len() <= 2 * 1024 * 1024);
    let out = changed(
        text.as_bytes(),
        serde_json::json!([{"at":"line=1","text":"first"}]),
    );
    assert_eq!(out, format!("first\n{}", line.repeat(2999)).into_bytes());
}

#[test]
fn delimited_files_the_sheet_reader_understands_open_and_binary_ones_do_not() {
    let utf16 = |text: &str, big: bool| -> Vec<u8> {
        let order = if big {
            u16::to_be_bytes
        } else {
            u16::to_le_bytes
        };
        text.encode_utf16().flat_map(order).collect()
    };
    let cp1251 = |text: &str| encoding_rs::WINDOWS_1251.encode(text).0.into_owned();
    let cp1252 = |text: &str| encoding_rs::WINDOWS_1252.encode(text).0.into_owned();
    let table = "name,n\r\nda,1\r\n";
    for (name, bytes) in [
        ("le.csv", utf16(table, false)),
        ("be.tsv", utf16("a\tb\n1\t2\n", true)),
        ("short.csv", cp1251("1;я\r\n2;5\r\n")),
        ("marks.csv", cp1252("é;ü;1\r\n")),
        ("symbols.csv", cp1251("№;1\r\n")),
    ] {
        let path = Path::new(name);
        assert_eq!(kind(path, &bytes), Kind::Csv, "{name}");
        helix_documents::open(path, &bytes).unwrap();
    }
    for bytes in [
        b"a,b\0c,d\n".to_vec(),
        b"\x01\x02\x03\x04\xff\xfe\x00\x05".to_vec(),
        (0..=255).cycle().take(4096).collect(),
        [0u8; 64].to_vec(),
        // Zero bytes on one side, but not text on the other.
        [1u8, 0].repeat(64),
    ] {
        assert_eq!(kind(Path::new("data.csv"), &bytes), Kind::Other);
    }
    // Other names keep the stricter rule.
    assert_eq!(kind(Path::new("le.txt"), &utf16(table, false)), Kind::Other);
}
