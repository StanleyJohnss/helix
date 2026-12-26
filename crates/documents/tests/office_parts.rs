//! Headers, footers, footnotes and endnotes of Word documents.
use helix_documents::{Change, Location, compare, create, edit, open, read, search};
use std::{
    io::{Cursor, Write},
    path::Path,
};

fn path() -> &'static Path {
    Path::new("a.docx")
}

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn run(text: &str) -> String {
    format!(r#"<w:r><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

fn p(content: &str) -> String {
    format!("<w:p>{content}</w:p>")
}

fn note(tag: &str, id: u32, text: &str) -> String {
    let reference = format!(r#"<w:r><w:{tag}Ref/></w:r>{}"#, run(&format!(" {text}")));
    format!(r#"<w:{tag} w:id="{id}">{}</w:{tag}>"#, p(&reference))
}

/// A header with a field and a table, a first page header, a footer, two
/// footnotes and an endnote.
fn sample(head: &str, second_note: &str, extra_note: bool) -> Vec<u8> {
    let part = |root: &str, body: String| format!(r#"<w:{root} xmlns:w="{W}">{body}</w:{root}>"#);
    let field = format!(
        r#"{}<w:fldSimple w:instr=" PAGE ">{}</w:fldSimple>"#,
        run("Sheet "),
        run("7")
    );
    let header = part(
        "hdr",
        format!(
            "{}{}<w:tbl><w:tr><w:tc>{}</w:tc><w:tc>{}</w:tc></w:tr></w:tbl>",
            p(&run(head)),
            p(&field),
            p(&run("Owner")),
            p(&run("Nina Orlova"))
        ),
    );
    let first = part("hdr", p(&run("Cover draft")));
    let footer = part("ftr", p(&run("Confidential footer")));
    let extra = if extra_note {
        note("footnote", 9, "Inserted earlier")
    } else {
        String::new()
    };
    let footnotes = part(
        "footnotes",
        format!(
            r#"<w:footnote w:type="separator" w:id="0">{}</w:footnote>{extra}{}{}"#,
            p("<w:r><w:separator/></w:r>"),
            note("footnote", 1, "Audited by Smith"),
            note("footnote", 2, second_note)
        ),
    );
    let endnotes = part("endnotes", note("endnote", 1, "Closing remark"));
    let mark = |kind: &str, id: u32| format!(r#"<w:r><w:{kind}Reference w:id="{id}"/></w:r>"#);
    let extra = if extra_note {
        mark("footnote", 9)
    } else {
        String::new()
    };
    let body = format!(
        r#"{}{}<w:sectPr><w:headerReference w:type="default" r:id="h1"/><w:headerReference w:type="first" r:id="h2"/><w:footerReference w:type="default" r:id="f1"/><w:titlePg/></w:sectPr>"#,
        p(&format!("{}{extra}{}", run("Revenue"), mark("footnote", 1))),
        p(&format!(
            "{}{}{}",
            run("Costs"),
            mark("footnote", 2),
            mark("endnote", 1)
        )),
    );
    let document =
        format!(r#"<w:document xmlns:w="{W}" xmlns:r="{R}"><w:body>{body}</w:body></w:document>"#);
    let relation = |id: &str, kind: &str, target: &str| {
        format!(r#"<Relationship Id="{id}" Type="{R}/{kind}" Target="{target}"/>"#)
    };
    let relations = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{}{}{}{}{}</Relationships>"#,
        relation("h1", "header", "header1.xml"),
        relation("h2", "header", "header2.xml"),
        relation("f1", "footer", "footer1.xml"),
        relation("n1", "footnotes", "footnotes.xml"),
        relation("n2", "endnotes", "endnotes.xml"),
    );
    let types = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let root = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{}</Relationships>"#,
        relation("r1", "officeDocument", "word/document.xml")
    );
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in [
        ("[Content_Types].xml", types.to_owned()),
        ("_rels/.rels", root),
        ("word/document.xml", document),
        ("word/_rels/document.xml.rels", relations),
        ("word/header1.xml", header),
        ("word/header2.xml", first),
        ("word/footer1.xml", footer),
        ("word/footnotes.xml", footnotes),
        ("word/endnotes.xml", endnotes),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn plain() -> Vec<u8> {
    sample("Annual report", "Restated in May", false)
}

fn found(bytes: &[u8], query: &str) -> Vec<String> {
    search(path(), bytes, query, 20)
        .unwrap()
        .into_iter()
        .map(|m| m.at)
        .collect()
}

fn shown(bytes: &[u8], at: &str) -> String {
    let at = Location::parse(at).unwrap();
    read(path(), bytes, Some(&at), 10_000).unwrap().text
}

fn change(json: serde_json::Value) -> Change {
    serde_json::from_value(json).unwrap()
}

#[test]
fn search_reaches_headers_footers_and_notes() {
    let bytes = plain();
    for (query, at) in [
        ("annual", "header=1&p=1"),
        ("nina", "header=1&p=3&cell=1,2"),
        ("cover", "header=2&p=1"),
        ("confidential", "footer=1&p=1"),
        ("smith", "note=1&p=1"),
        ("restated", "note=2&p=1"),
        ("closing", "note=3&p=1"),
    ] {
        assert_eq!(found(&bytes, query), [at], "{query}");
        // Every place can be read back, and its link survives.
        assert!(shown(&bytes, at).to_lowercase().contains(query), "{at}");
        assert_eq!(Location::parse(at).unwrap().to_string(), at);
    }
    // The number is the one the body shows.
    assert!(
        read(path(), &bytes, None, 10_000)
            .unwrap()
            .text
            .contains("Costs[^2][^3]")
    );
    assert_eq!(found(&bytes, "costs"), ["p=2"]);
    let whole = shown(&bytes, "header=1");
    assert!(
        whole.contains("[header=1&p=2] Sheet 7") && whole.contains("Nina"),
        "{whole}"
    );
    assert!(
        read(
            path(),
            &bytes,
            Some(&Location::parse("header=3").unwrap()),
            100
        )
        .is_err()
    );

    let model = open(path(), &bytes).unwrap().model;
    assert_eq!(model["headerPart"], 1);
    assert_eq!(model["header"][0]["i"], 1);
    assert_eq!(model["footerPart"], 1);
}

#[test]
fn compare_reports_changes_outside_the_body() {
    let before = plain();
    let after = sample("Annual accounts", "Restated in June", false);
    let differences = compare(path(), &before, &after).unwrap();
    let seen: Vec<_> = differences
        .iter()
        .map(|d| (d.at.as_str(), d.change, d.label.as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            ("header=1&p=1", "changed", "Header 1"),
            ("note=2&p=1", "changed", "Note 2"),
        ]
    );
    // Each undoes alone.
    let reverts: Vec<_> = differences
        .iter()
        .map(|d| d.revert.clone().unwrap())
        .collect();
    let undone = edit(path(), &after, &reverts).unwrap();
    assert!(compare(path(), &before, &undone).unwrap().is_empty());

    // A note added earlier renumbers the others without changing them.
    let more = sample("Annual report", "Restated in May", true);
    let differences = compare(path(), &before, &more).unwrap();
    let outside: Vec<_> = differences
        .iter()
        .filter(|d| d.at.starts_with("note"))
        .collect();
    assert_eq!(outside.len(), 1, "{differences:?}");
    assert_eq!(
        (outside[0].at.as_str(), outside[0].change),
        ("note=1&p=1", "added")
    );
}

#[test]
fn text_outside_the_body_can_be_replaced_and_the_rest_stays() {
    let bytes = plain();
    let edited = edit(
        path(),
        &bytes,
        &[
            change(serde_json::json!({"at":"header=1&p=2","text":"Page 7"})),
            change(serde_json::json!({"at":"header=1&p=3&cell=1,2","text":"Ivan Petrov"})),
            change(serde_json::json!({"at":"note=1","text":"Audited by Jones"})),
            change(serde_json::json!({"at":"p=1","text":"Income"})),
        ],
    )
    .unwrap();
    assert!(shown(&edited, "header=1").contains("[header=1&p=2] Page 7"));
    assert_eq!(found(&edited, "petrov"), ["header=1&p=3&cell=1,2"]);
    assert_eq!(found(&edited, "jones"), ["note=1&p=1"]);
    assert_eq!(found(&edited, "income"), ["p=1"]);
    let part = |bytes: &[u8], name: &str| {
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
        std::io::read_to_string(zip.by_name(name).unwrap()).unwrap()
    };
    assert!(part(&edited, "word/header1.xml").contains("w:fldSimple w:instr=\" PAGE \""));
    let notes = part(&edited, "word/footnotes.xml");
    assert!(
        notes.contains("<w:footnoteRef/>") && notes.contains("> Audited by Jones<"),
        "{notes}"
    );
    for name in ["word/header2.xml", "word/footer1.xml", "word/endnotes.xml"] {
        assert_eq!(part(&edited, name), part(&bytes, name));
    }
}

#[test]
fn other_changes_outside_the_body_are_refused_with_a_way_out() {
    let bytes = plain();
    for (request, says) in [
        (
            serde_json::json!({"at":"header=1&p=1","delete":true}),
            "only",
        ),
        (
            serde_json::json!({"at":"footer=1&p=1","insert":"after","text":"x"}),
            "only",
        ),
        (serde_json::json!({"at":"header=1&p=3","text":"x"}), "cell"),
        (
            serde_json::json!({"at":"header=1","text":"x"}),
            "header=1&p=1",
        ),
        (
            serde_json::json!({"at":"header=9&p=1","text":"x"}),
            "2 headers",
        ),
        (
            serde_json::json!({"find":"Smith","replace":"Jones"}),
            "note=1&p=1",
        ),
    ] {
        let error = edit(path(), &bytes, &[change(request.clone())])
            .unwrap_err()
            .to_string();
        assert!(error.contains(says), "{request}: {error}");
    }
    // A document with none of these says so.
    let bare = create(path(), &"Hello".into(), &|_| anyhow::bail!("none")).unwrap();
    let error = edit(
        path(),
        &bare,
        &[change(serde_json::json!({"at":"note=1","text":"x"}))],
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("0 notes"), "{error}");
}

fn with_part(bytes: &[u8], name: &str, change: impl Fn(String) -> String) -> Vec<u8> {
    let mut old = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut new = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..old.len() {
        let file = old.by_index(i).unwrap();
        let path = file.name().unwrap().into_owned();
        let mut content = std::io::read_to_string(file).unwrap();
        if path == name {
            content = change(content);
        }
        new.start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        new.write_all(content.as_bytes()).unwrap();
    }
    new.finish().unwrap().into_inner()
}

#[test]
fn a_restyled_header_is_a_change() {
    let before = plain();
    let after = with_part(&before, "word/footer1.xml", |xml| {
        xml.replace("<w:r>", "<w:r><w:rPr><w:b/></w:rPr>")
    });
    let differences = compare(path(), &before, &after).unwrap();
    assert_eq!(differences.len(), 1, "{differences:?}");
    assert_eq!(differences[0].at, "footer=1&p=1");
    assert_eq!(differences[0].label, "Footer 1 · formatting");
}

#[test]
fn a_damaged_footer_leaves_the_rest_searchable() {
    let bytes = with_part(&plain(), "word/footer1.xml", |_| "<w:ftr".into());
    assert_eq!(found(&bytes, "revenue"), ["p=1"]);
    assert_eq!(found(&bytes, "smith"), ["note=1&p=1"]);
    assert!(
        edit(
            path(),
            &bytes,
            &[change(serde_json::json!({"at":"footer=1&p=1","text":"x"}))]
        )
        .is_err()
    );
}

#[test]
fn a_cell_needs_its_table_and_has_to_exist() {
    assert!(Location::parse("header=1&cell=1,2").is_err());
    let bytes = plain();
    for at in ["header=1&p=3&cell=9,9", "header=1&p=1&cell=1,1"] {
        let at = Location::parse(at).unwrap();
        assert!(read(path(), &bytes, Some(&at), 1000).is_err(), "{at}");
    }
    assert!(shown(&bytes, "header=1&p=3&cell=1,2").contains("Nina"));
}

#[test]
fn damaged_relationships_of_a_header_do_not_stop_a_comparison() {
    let broken = |bytes: Vec<u8>| {
        let mut zip = zip::ZipWriter::new_append(Cursor::new(bytes)).unwrap();
        zip.start_file(
            "word/_rels/header1.xml.rels",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(b"<Relationships").unwrap();
        zip.finish().unwrap().into_inner()
    };
    let before = broken(plain());
    let after = broken(sample("Annual accounts", "Restated in May", false));
    let differences = compare(path(), &before, &after).unwrap();
    let at: Vec<_> = differences.iter().map(|d| d.at.as_str()).collect();
    assert_eq!(at, ["header=1&p=1"]);
}

#[test]
fn many_notes_are_searched_and_compared_in_linear_time() {
    const NOTES: u32 = 40_000;
    let many = |last: &str| {
        let notes: String = (1..=NOTES)
            .map(|id| note("footnote", id, if id == NOTES { last } else { "n" }))
            .collect();
        let marks: String = (1..=NOTES)
            .map(|id| format!(r#"<w:r><w:footnoteReference w:id="{id}"/></w:r>"#))
            .collect();
        let bytes = with_part(&plain(), "word/footnotes.xml", |_| {
            format!(r#"<w:footnotes xmlns:w="{W}">{notes}</w:footnotes>"#)
        });
        with_part(&bytes, "word/document.xml", |xml| {
            xml.replacen("<w:body>", &format!("<w:body><w:p>{marks}</w:p>"), 1)
        })
    };
    let (before, after) = (many("needle"), many("thread"));
    let started = std::time::Instant::now();
    assert_eq!(found(&before, "needle"), [format!("note={NOTES}&p=1")]);
    let searched = started.elapsed();
    assert_eq!(compare(path(), &before, &after).unwrap().len(), 1);
    eprintln!("searched in {searched:?}, both in {:?}", started.elapsed());
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
}
