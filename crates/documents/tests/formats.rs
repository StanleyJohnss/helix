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
