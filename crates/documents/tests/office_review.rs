//! Regressions found in review: repeated shape IDs, memory and time bounds.
use helix_documents::{Change, compare, edit, open, read, search};
use std::{
    io::{Cursor, Write},
    path::Path,
    time::Instant,
};

const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";

fn change(json: serde_json::Value) -> Change {
    serde_json::from_value(json).unwrap()
}

fn pack(parts: &[(String, String)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in parts {
        zip.start_file(name.as_str(), zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn rels(list: &[(String, &str, String)]) -> String {
    let entries: String = list
        .iter()
        .map(|(id, kind, target)| {
            format!("<Relationship Id=\"{id}\" Type=\"{R}/{kind}\" Target=\"{target}\"/>")
        })
        .collect();
    format!("<Relationships>{entries}</Relationships>")
}

/// A presentation with one slide for each shape tree.
fn deck(slides: &[String]) -> Vec<u8> {
    let list: String = (1..=slides.len())
        .map(|i| format!("<p:sldId id=\"{}\" r:id=\"rId{i}\"/>", 255 + i))
        .collect();
    let links: Vec<_> = (1..=slides.len())
        .map(|i| (format!("rId{i}"), "slide", format!("slides/slide{i}.xml")))
        .collect();
    let main = (
        "rId1".to_owned(),
        "officeDocument",
        "ppt/presentation.xml".to_owned(),
    );
    let mut parts = vec![
        ("_rels/.rels".to_owned(), rels(&[main])),
        (
            "ppt/presentation.xml".to_owned(),
            format!("<p:presentation {NS}><p:sldIdLst>{list}</p:sldIdLst></p:presentation>"),
        ),
        ("ppt/_rels/presentation.xml.rels".to_owned(), rels(&links)),
    ];
    for (i, tree) in slides.iter().enumerate() {
        parts.push((
            format!("ppt/slides/slide{}.xml", i + 1),
            format!("<p:sld {NS}><p:cSld><p:spTree>{tree}</p:spTree></p:cSld></p:sld>"),
        ));
    }
    pack(&parts)
}

fn shape(id: u32, text: &str) -> String {
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"t\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"
    )
}

#[test]
fn repeated_shape_ids_get_their_own_address() {
    let path = Path::new("a.pptx");
    let bytes = deck(&[shape(4, "First") + &shape(4, "Second")]);
    let text = read(path, &bytes, None, 9999).unwrap().text;
    let hits = search(path, &bytes, "Second", 5).unwrap();
    assert_ne!(hits[0].at, "slide=1&shape=4", "{text}");
    let model = open(path, &bytes).unwrap().model;
    let second = model["slides"][0]["shapes"][1]["id"].as_u64().unwrap();
    assert_eq!(hits[0].at, format!("slide=1&shape={second}"));
    let edited = edit(
        path,
        &bytes,
        &[change(
            serde_json::json!({"at": hits[0].at, "text": "Changed"}),
        )],
    )
    .unwrap();
    let after = read(path, &edited, None, 9999).unwrap().text;
    assert!(
        after.contains("shape=4] First") && after.contains("] Changed"),
        "{after}"
    );
    let differences = compare(path, &bytes, &edited).unwrap();
    assert_eq!(differences.len(), 1);
    assert_eq!(differences[0].at, hits[0].at);
    let back = edit(path, &edited, &[differences[0].revert.clone().unwrap()]).unwrap();
    assert_eq!(read(path, &back, None, 9999).unwrap().text, text);
    // Once one of the pair is gone, the numbers can't be matched safely.
    let removed = edit(
        path,
        &bytes,
        &[change(
            serde_json::json!({"at": "slide=1&shape=4", "delete": true}),
        )],
    )
    .unwrap();
    assert!(
        compare(path, &bytes, &removed)
            .unwrap()
            .iter()
            .all(|d| d.revert.is_none())
    );
}

#[test]
fn many_heavy_parts_share_one_budget() {
    let heavy = "<a/>".repeat(1_600_000) + &shape(2, "hi");
    let bytes = deck(&vec![heavy; 3]);
    let changes = [change(
        serde_json::json!({"find": "hi", "replace": "yo", "all": true}),
    )];
    let error = edit(Path::new("a.pptx"), &bytes, &changes).unwrap_err();
    assert!(format!("{error:#}").contains("too large"), "{error:#}");
}

#[test]
fn unrelated_long_files_compare_quickly_and_revert() {
    let path = Path::new("a.txt");
    let lines = |k: &str| {
        (0..60_000)
            .map(|i| format!("{k} {i}\n"))
            .collect::<String>()
    };
    let (old, new) = (lines("a"), lines("b"));
    let started = Instant::now();
    let differences = compare(path, old.as_bytes(), new.as_bytes()).unwrap();
    assert!(started.elapsed().as_secs() < 6, "{:?}", started.elapsed());
    let reverts: Vec<_> = differences
        .iter()
        .filter_map(|d| d.revert.clone())
        .collect();
    assert_eq!(
        edit(path, new.as_bytes(), &reverts).unwrap(),
        old.as_bytes()
    );
}

#[test]
fn unrelated_long_paragraphs_are_replaced_quickly() {
    let path = Path::new("a.docx");
    let words = |k: &str| (0..40_000).map(|i| format!("{k}{i} ")).collect::<String>();
    let none = |_: &str| anyhow::bail!("no images");
    let bytes = helix_documents::create(path, &words("a").into(), &none).unwrap();
    let started = Instant::now();
    let edited = edit(
        path,
        &bytes,
        &[change(serde_json::json!({"at": "p=1", "text": words("b")}))],
    )
    .unwrap();
    assert!(started.elapsed().as_secs() < 6, "{:?}", started.elapsed());
    let differences = compare(path, &bytes, &edited).unwrap();
    let revert = differences[0].revert.clone().unwrap();
    let back = edit(path, &edited, &[revert]).unwrap();
    assert!(compare(path, &bytes, &back).unwrap().is_empty());
}

#[test]
fn absurd_list_ids_dont_overflow() {
    let path = Path::new("a.docx");
    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let main = (
        "rId1".to_owned(),
        "officeDocument",
        "word/document.xml".to_owned(),
    );
    let link = ("rId1".to_owned(), "numbering", "numbering.xml".to_owned());
    let bytes = pack(&[
        ("[Content_Types].xml".into(), "<Types/>".into()),
        ("_rels/.rels".into(), rels(&[main])),
        ("word/_rels/document.xml.rels".into(), rels(&[link])),
        (
            "word/document.xml".into(),
            format!(
                "<w:document xmlns:w=\"{w}\"><w:body><w:p><w:r><w:t>x</w:t></w:r></w:p></w:body></w:document>"
            ),
        ),
        (
            "word/numbering.xml".into(),
            format!(
                "<w:numbering xmlns:w=\"{w}\"><w:abstractNum w:abstractNumId=\"{max}\"/><w:num w:numId=\"{max}\"><w:abstractNumId w:val=\"{max}\"/></w:num></w:numbering>",
                max = usize::MAX
            ),
        ),
    ]);
    let insert = change(serde_json::json!({"at": "p=1", "insert": "after", "text": "1. a\n- b"}));
    edit(path, &bytes, &[insert]).unwrap();
}
