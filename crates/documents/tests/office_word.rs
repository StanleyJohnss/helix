use helix_documents::{Change, compare, create, edit, open, read, search};
use std::{
    io::{Cursor, Read, Write},
    path::Path,
};

const DOCX: &str = "a.docx";

fn path() -> &'static Path {
    Path::new(DOCX)
}

fn no_images(_: &str) -> anyhow::Result<Vec<u8>> {
    anyhow::bail!("no images")
}

fn text(bytes: &[u8]) -> String {
    read(path(), bytes, None, 100_000).unwrap().text
}

fn change(json: serde_json::Value) -> Change {
    serde_json::from_value(json).unwrap()
}

const SAMPLE: &str = "# Quarterly plan\n\nRevenue grew **strongly** in [the north](https://example.com/a).\n\n- first\n- second\n  1. nested one\n  2. nested two\n\n| Region | Total |\n|---|---|\n| North | 5 |\n| South | 7 |\n\n> quoted\n\n```\ncode line\n```\n\n\\pagebreak\n\nThe end.";

fn sample() -> Vec<u8> {
    create(path(), &SAMPLE.into(), &no_images).unwrap()
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = String::new();
    zip.by_name(name).unwrap().read_to_string(&mut out).unwrap();
    out
}

#[test]
fn creates_reads_and_searches() {
    let bytes = sample();
    let read = text(&bytes);
    for line in [
        "[p=1] # Quarterly plan",
        "[p=2] Revenue grew strongly in the north.",
        "[p=3] - first",
        "[p=5]   a. nested one",
        "[p=6]   b. nested two",
        "[p=7] Table 3x2",
        "[p=7&cell=2,1] North",
        "[p=9] code line",
        "[p=11] The end.",
    ] {
        assert!(read.contains(line), "{line}\n{read}");
    }
    let model = open(path(), &bytes).unwrap().model;
    assert_eq!(model["blocks"][0]["type"], "h");
    assert_eq!(model["blocks"][1]["runs"][1]["b"], true);
    assert_eq!(
        model["blocks"][1]["runs"][3]["link"],
        "https://example.com/a"
    );
    assert_eq!(
        model["blocks"][6]["rows"][1][0]["blocks"][0]["runs"][0]["t"],
        "North"
    );
    assert!(
        model["blocks"][6]["rows"][1][0]["blocks"][0]
            .get("i")
            .is_none()
    );
    assert_eq!(model["blocks"][9]["type"], "break");
    let hits = search(path(), &bytes, "SOUTH", 5).unwrap();
    assert_eq!(hits[0].at, "p=7&cell=3,1");
    let excerpt = helix_documents::read(path(), &bytes, None, 60).unwrap();
    assert_eq!(excerpt.next.as_deref(), Some("p=2"));
    assert_eq!(excerpt.total, 11);
}

#[test]
fn changing_a_word_keeps_bold_and_link() {
    let bytes = sample();
    let new = "Revenue fell strongly in the north.";
    let edited = edit(
        path(),
        &bytes,
        &[change(serde_json::json!({"at": "p=2", "text": new}))],
    )
    .unwrap();
    let model = open(path(), &edited).unwrap().model;
    let runs = model["blocks"][1]["runs"].as_array().unwrap();
    assert_eq!(runs[0]["t"], "Revenue fell ");
    assert_eq!(
        (runs[1]["t"].as_str(), runs[1]["b"].as_bool()),
        (Some("strongly"), Some(true))
    );
    assert_eq!(runs[3]["link"], "https://example.com/a");
    // Other parts are copied without recompression.
    for name in [
        "word/styles.xml",
        "[Content_Types].xml",
        "word/numbering.xml",
    ] {
        assert_eq!(part(&bytes, name), part(&edited, name));
    }
}

#[test]
fn replacing_across_runs_takes_common_formatting() {
    let bytes = create(path(), &"**one** two".into(), &no_images).unwrap();
    let edited = edit(
        path(),
        &bytes,
        &[change(
            serde_json::json!({"find": "one two", "replace": "three"}),
        )],
    )
    .unwrap();
    let model = open(path(), &edited).unwrap().model;
    assert_eq!(model["blocks"][0]["runs"][0]["t"], "three");
    assert!(model["blocks"][0]["runs"][0].get("b").is_none());
}

#[test]
fn inserts_deletes_and_is_atomic() {
    let bytes = sample();
    let edited = edit(
        path(),
        &bytes,
        &[
            change(serde_json::json!({"at": "p=4", "insert": "after", "text": "- third"})),
            change(serde_json::json!({"at": "p=2", "insert": "after", "text": "## Sub\n\nPlain *line*\n1. a\n2. b"})),
            change(serde_json::json!({"at": "p=11", "delete": true})),
            change(serde_json::json!({"at": "p=7&cell=2,2", "text": "9"})),
        ],
    )
    .unwrap();
    let read = text(&edited);
    for line in [
        "## Sub",
        "Plain line",
        "1. a",
        "2. b",
        "- third",
        "cell=2,2] 9",
    ] {
        assert!(read.contains(line), "{line}\n{read}");
    }
    assert!(!read.contains("The end."));
    assert!(read.find("- second").unwrap() < read.find("- third").unwrap());
    for bad in [
        serde_json::json!({"find": "nowhere", "replace": "x"}),
        serde_json::json!({"find": "nested", "replace": "x"}),
        serde_json::json!({"at": "p=99", "delete": true}),
        serde_json::json!({"at": "p=7", "text": "x"}),
    ] {
        let changes = [
            change(serde_json::json!({"at": "p=1", "text": "New"})),
            change(bad.clone()),
        ];
        assert!(edit(path(), &bytes, &changes).is_err(), "{bad}");
    }
}

#[test]
fn reverting_differences_restores_the_text() {
    let old = sample();
    let new = edit(
        path(),
        &old,
        &[
            change(serde_json::json!({"at": "p=1", "text": "Annual plan"})),
            change(serde_json::json!({"at": "p=3", "delete": true})),
            change(serde_json::json!({"at": "p=8", "insert": "after", "text": "Added paragraph"})),
            change(serde_json::json!({"at": "p=7&cell=3,2", "text": "8\nnine"})),
            change(serde_json::json!({"at": "p=11", "delete": true})),
        ],
    )
    .unwrap();
    let differences = compare(path(), &old, &new).unwrap();
    assert_eq!(differences.len(), 5, "{differences:#?}");
    // Each alone, then all together.
    for difference in &differences {
        let one = [difference.revert.clone().unwrap()];
        let partly = edit(path(), &new, &one).unwrap();
        assert_eq!(
            compare(path(), &old, &partly).unwrap().len(),
            differences.len() - 1,
            "{difference:#?}"
        );
    }
    let all: Vec<_> = differences
        .iter()
        .map(|d| d.revert.clone().unwrap())
        .collect();
    let back = edit(path(), &new, &all).unwrap();
    assert_eq!(text(&back), text(&old));
}

fn package(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in parts {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Strict namespaces, content controls, tracked changes, a footnote, a merged
/// table and elements Helix doesn't know.
fn handwritten(body: &str) -> Vec<u8> {
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
    package(&[
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            &format!(
                r#"<Relationships><Relationship Id="rId1" Type="{rel}officeDocument" Target="word/document.xml"/></Relationships>"#
            ),
        ),
        (
            "word/_rels/document.xml.rels",
            &format!(
                r#"<Relationships><Relationship Id="rId1" Type="{rel}footnotes" Target="footnotes.xml"/></Relationships>"#
            ),
        ),
        (
            "word/footnotes.xml",
            r#"<w:footnotes xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main"><w:footnote w:id="2"><w:p><w:r><w:t>A source</w:t></w:r></w:p></w:footnote></w:footnotes>"#,
        ),
        (
            "word/document.xml",
            &format!(
                r#"<?xml version="1.0"?><w:document xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main" xmlns:x="urn:unknown"><w:body>{body}</w:body></w:document>"#
            ),
        ),
    ])
}

const BODY: &str = r#"<w:sdt><w:sdtContent><w:p x:keep="yes"><w:r><w:t xml:space="preserve">Sales &amp; </w:t></w:r><w:ins><w:r><w:t>marketing</w:t></w:r></w:ins><w:del><w:r><w:delText>old</w:delText></w:r></w:del><w:r><w:footnoteReference w:id="2"/></w:r><x:thing a="1"/></w:p></w:sdtContent></w:sdt><w:tbl><w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>tall</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>b1</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl>"#;

#[test]
fn keeps_unknown_content_and_objects() {
    let bytes = handwritten(BODY);
    assert!(
        text(&bytes).contains("[p=1] Sales & marketing[^1]\n"),
        "{}",
        text(&bytes)
    );
    let model = open(path(), &bytes).unwrap().model;
    assert_eq!(model["blocks"][1]["rows"][0][0]["rowspan"], 2);
    assert_eq!(model["notes"][0]["runs"][0]["t"], "A source");
    let edited = edit(
        path(),
        &bytes,
        &[
            change(serde_json::json!({"at": "p=1", "text": "Sales & growth[^1]"})),
            change(serde_json::json!({"at": "p=2&cell=2,2", "text": "filled"})),
        ],
    )
    .unwrap();
    let xml = part(&edited, "word/document.xml");
    for kept in [
        r#"x:keep="yes""#,
        r#"<x:thing a="1"/>"#,
        "<w:delText>old</w:delText>",
        r#"<w:footnoteReference w:id="2"/>"#,
    ] {
        assert!(xml.contains(kept), "{kept}\n{xml}");
    }
    assert!(
        text(&edited).contains("Sales & growth[^1]"),
        "{}",
        text(&edited)
    );
    assert!(text(&edited).contains("cell=2,2] filled"));
}

#[test]
fn rejects_hostile_packages() {
    assert!(open(path(), b"PK\x03\x04garbage").is_err());
    let deep = format!("{}{}", "<w:p>".repeat(5000), "</w:p>".repeat(5000));
    assert!(open(path(), &handwritten(&deep)).is_err());
    assert!(open(path(), &handwritten("<w:p><w:r>")).is_err());
    assert!(
        open(
            path(),
            &handwritten("<w:p><w:r><w:t>&custom;</w:t></w:r></w:p>")
        )
        .is_err()
    );
    assert!(open(path(), &package(&[("../evil", "x")])).is_err());
}

#[test]
fn writes_samples_for_outside_checks() {
    let Some(dir) = std::env::var_os("HELIX_OFFICE_SAMPLES") else {
        return;
    };
    std::fs::write(Path::new(&dir).join("sample.docx"), sample()).unwrap();
    let edited = edit(
        path(),
        &sample(),
        &[change(serde_json::json!({"at": "p=2", "insert": "after", "text": "## Added\n- new item\n| a | b |\n|---|---|\n| 1 | 2 |"}))],
    )
    .unwrap();
    std::fs::write(Path::new(&dir).join("edited.docx"), edited).unwrap();
}

#[test]
fn survives_damage_and_deep_nesting() {
    let mut nested = String::from("<w:p/>");
    for _ in 0..55 {
        nested = format!("<w:tbl><w:tr><w:tc>{nested}<w:p/></w:tc></w:tr></w:tbl>");
    }
    let bytes = handwritten(&nested);
    open(path(), &bytes).unwrap();
    search(path(), &bytes, "x", 5).unwrap();

    // Cut and scramble the XML in many places. Errors are fine, panics aren't.
    let body =
        format!("{BODY}<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>end &amp; more</w:t></w:r></w:p>");
    let step = (body.len() / 150).max(1);
    for at in (0..body.len()).step_by(step) {
        for insert in ["", "<", "&", "</w:p>", "<w:tc>", "\"", "é"] {
            let mut damaged = body.clone();
            let mut at = at;
            while !damaged.is_char_boundary(at) {
                at -= 1;
            }
            if insert.is_empty() {
                damaged.truncate(at);
            } else {
                damaged.insert_str(at, insert);
            }
            let bytes = handwritten(&damaged);
            let _ = open(path(), &bytes);
            let _ = text_of(&bytes);
            let _ = edit(
                path(),
                &bytes,
                &[change(serde_json::json!({"at": "p=1", "text": "x"}))],
            );
            let _ = compare(path(), &bytes, &bytes);
        }
    }
    let package = sample();
    for at in (0..package.len()).step_by(97) {
        let mut damaged = package.clone();
        damaged[at] ^= 0x5a;
        let _ = open(path(), &damaged);
        let _ = edit(
            path(),
            &damaged,
            &[change(serde_json::json!({"at": "p=1", "text": "x"}))],
        );
    }
}

fn text_of(bytes: &[u8]) -> anyhow::Result<String> {
    Ok(read(path(), bytes, None, 10_000)?.text)
}

#[test]
fn stays_quick_on_long_documents() {
    let source: String = (0..4000)
        .map(|i| format!("Paragraph number {i} with **some** text.\n\n"))
        .collect();
    let started = std::time::Instant::now();
    let bytes = create(path(), &source.into(), &no_images).unwrap();
    open(path(), &bytes).unwrap();
    let edited = edit(
        path(),
        &bytes,
        &[change(
            serde_json::json!({"find": "number 3999 ", "replace": "last "}),
        )],
    )
    .unwrap();
    assert_eq!(compare(path(), &bytes, &edited).unwrap().len(), 1);
    assert!(started.elapsed().as_secs() < 30);
}

#[test]
fn typing_back_what_the_viewer_shows_changes_nothing_else() {
    let bytes = handwritten(BODY);
    let model = open(path(), &bytes).unwrap().model;
    let shown: String = model["blocks"][0]["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["t"].as_str().unwrap())
        .collect();
    assert_eq!(shown, "Sales & marketing1");
    for (typed, expected) in [
        (shown.clone(), "Sales & marketing[^1]"),
        (
            "Sales & marketing1 today".into(),
            "Sales & marketing[^1] today",
        ),
        ("Sales & growth1".into(), "Sales & growth[^1]"),
        ("Sales, marketing".into(), "Sales, marketing[^1]"),
    ] {
        let edited = edit(
            path(),
            &bytes,
            &[change(serde_json::json!({"at": "p=1", "text": typed}))],
        )
        .unwrap();
        assert!(
            text(&edited).contains(&format!("[p=1] {expected}\n")),
            "{typed}: {}",
            text(&edited)
        );
    }
}
