//! Regressions for edits and reverts that must not lose or damage content.
use helix_documents::{Change, compare, create, edit, open, read, search};
use serde_json::json;
use std::{
    io::{Cursor, Read, Write},
    path::Path,
};

fn docx() -> &'static Path {
    Path::new("a.docx")
}

fn no_images(_: &str) -> anyhow::Result<Vec<u8>> {
    anyhow::bail!("no images")
}

fn change(value: serde_json::Value) -> Change {
    serde_json::from_value(value).unwrap()
}

/// A package with some parts replaced or added.
fn with(bytes: &[u8], parts: &[(&str, &str)]) -> Vec<u8> {
    let mut source = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for i in 0..source.len() {
        let file = source.by_index_raw(i).unwrap();
        if parts.iter().all(|p| p.0 != file.name().unwrap()) {
            out.raw_copy_file(file).unwrap();
        }
    }
    for (name, content) in parts {
        out.start_file(*name, options).unwrap();
        out.write_all(content.as_bytes()).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = String::new();
    zip.by_name(name).unwrap().read_to_string(&mut out).unwrap();
    out
}

const W: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";

fn word(body: &str) -> Vec<u8> {
    let empty = create(docx(), &"x".into(), &no_images).unwrap();
    let document = format!("<w:document {W}><w:body>{body}</w:body></w:document>");
    with(&empty, &[("word/document.xml", &document)])
}

fn text(bytes: &[u8]) -> String {
    read(docx(), bytes, None, 100_000).unwrap().text
}

fn set(bytes: &[u8], at: &str, text: &str) -> Vec<u8> {
    edit(docx(), bytes, &[change(json!({"at": at, "text": text}))]).unwrap()
}

/// Applies every revert of `after` against `before` at once.
fn reverted(path: &Path, before: &[u8], after: &[u8]) -> Vec<u8> {
    let changes: Vec<Change> = compare(path, before, after)
        .unwrap()
        .into_iter()
        .filter_map(|d| d.revert)
        .collect();
    edit(path, after, &changes).unwrap()
}

/// Keep the chart and comment linked to the edited part. Comparing just the
/// ZIP entries would miss an edit that dropped the anchor from the document.
fn check_attached_parts(path: &Path, before: &[u8], body: &str, anchor: &str) {
    let mut package = zip::ZipArchive::new(Cursor::new(before)).unwrap();
    let replace = change(json!({"find":"Draft", "replace":"Final"}));
    let edited = edit(path, before, &[replace]).unwrap();
    let restored = reverted(path, before, &edited);
    for (bytes, expected) in [(&edited, "Final"), (&restored, "Draft")] {
        let shown = read(path, bytes, None, 10_000).unwrap();
        assert!(shown.text.contains(expected), "{}", shown.text);
        assert!(part(bytes, body).contains(anchor));
        for i in 0..package.len() {
            let entry = package.by_index_raw(i).unwrap();
            let name = entry.name().unwrap();
            if name != body {
                assert_eq!(part(bytes, &name), part(before, &name), "{name}");
            }
        }
    }
    assert!(compare(path, before, &restored).unwrap().is_empty());
}

const CHART: &str = concat!(
    r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart">"#,
    r#"<c:chart><c:plotArea><c:pieChart><c:ser><c:idx val="0"/><c:order val="0"/>"#,
    r#"<c:val><c:numLit><c:ptCount val="1"/><c:pt idx="0"><c:v>5</c:v></c:pt></c:numLit></c:val>"#,
    "</c:ser></c:pieChart></c:plotArea></c:chart></c:chartSpace>"
);

fn with_chart_and_comment(
    bytes: &[u8],
    body: (&str, &str),
    rels: &str,
    chart: &str,
    (comments, note): (&str, &str),
    kind: &str,
) -> Vec<u8> {
    let ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let links = part(bytes, rels).replace(
        "</Relationships>",
        &format!(
            r#"<Relationship Id="rChart" Type="{ns}/chart" Target="/{chart}"/><Relationship Id="rComments" Type="{ns}/comments" Target="/{comments}"/></Relationships>"#
        ),
    );
    let mime = "application/vnd.openxmlformats-officedocument";
    let types = part(bytes, "[Content_Types].xml").replace(
        "</Types>",
        &format!(
            r#"<Override PartName="/{chart}" ContentType="{mime}.drawingml.chart+xml"/><Override PartName="/{comments}" ContentType="{mime}.{kind}.comments+xml"/></Types>"#
        ),
    );
    with(
        bytes,
        &[
            body,
            (rels, &links),
            ("[Content_Types].xml", &types),
            (chart, CHART),
            (comments, note),
        ],
    )
}

#[test]
fn word_round_trip_preserves_chart_comment_and_styles() {
    let bytes = create(docx(), &json!("# Draft"), &no_images).unwrap();
    let body = "word/document.xml";
    let anchor = concat!(
        r#"<w:p><w:commentRangeStart w:id="4"/><w:r><w:rPr><w:b/></w:rPr><w:t>Totals</w:t></w:r>"#,
        r#"<w:commentRangeEnd w:id="4"/><w:r><w:commentReference w:id="4"/></w:r>"#,
        r#"<w:r><w:drawing><wp:inline><wp:extent cx="300000" cy="300000"/><wp:docPr id="7" name="Sales"/>"#,
        r#"<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart">"#,
        r#"<c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" r:id="rChart"/>"#,
        "</a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"
    );
    let document = part(&bytes, body).replace("<w:sectPr>", &format!("{anchor}<w:sectPr>"));
    let note = format!(
        r#"<w:comments {W}><w:comment w:id="4" w:author="Reviewer"><w:p><w:r><w:t>Check totals</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let before = with_chart_and_comment(
        &bytes,
        (body, &document),
        "word/_rels/document.xml.rels",
        "word/charts/chart1.xml",
        ("word/comments.xml", &note),
        "wordprocessingml",
    );
    check_attached_parts(docx(), &before, body, anchor);
}

#[test]
fn slide_round_trip_preserves_chart_comment_and_master() {
    let path = Path::new("a.pptx");
    let bytes = create(
        path,
        &json!({"slides":[{"title":"Draft","body":"**Totals**"}]}),
        &no_images,
    )
    .unwrap();
    let body = "ppt/slides/slide1.xml";
    let anchor = concat!(
        r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="7" name="Sales"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>"#,
        r#"<p:xfrm><a:off x="100" y="100"/><a:ext cx="300000" cy="300000"/></p:xfrm>"#,
        r#"<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart">"#,
        r#"<c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" r:id="rChart"/>"#,
        "</a:graphicData></a:graphic></p:graphicFrame>"
    );
    let slide = part(&bytes, body).replace("</p:spTree>", &format!("{anchor}</p:spTree>"));
    let note = r#"<p:cmLst xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cm authorId="0" idx="1"><p:pos x="10" y="10"/><p:text>Check totals</p:text></p:cm></p:cmLst>"#;
    let before = with_chart_and_comment(
        &bytes,
        (body, &slide),
        "ppt/slides/_rels/slide1.xml.rels",
        "ppt/charts/chart1.xml",
        ("ppt/comments/comment1.xml", note),
        "presentationml",
    );
    check_attached_parts(path, &before, body, anchor);
}

#[test]
fn byte_order_mark_does_not_shift_edits() {
    let bytes = word("<w:p><w:r><w:t>Alpha beta</w:t></w:r></w:p>");
    let marked = format!("\u{feff}{}", part(&bytes, "word/document.xml"));
    let bytes = with(&bytes, &[("word/document.xml", &marked)]);
    let out = set(&bytes, "p=1", "Alpha gamma");
    assert_eq!(text(&out), "[p=1] Alpha gamma\n");
}

#[test]
fn text_typed_between_tabs_and_breaks_stays_there() {
    let bytes = word(
        "<w:p><w:r><w:tab/><w:t>Hello</w:t></w:r></w:p><w:p><w:r><w:t>a</w:t><w:tab/><w:br/><w:t>b</w:t></w:r></w:p>",
    );
    assert_eq!(
        text(&set(&bytes, "p=1", "1.\tHello")),
        "[p=1] 1.\tHello\n[p=2] a\t\nb\n"
    );
    assert_eq!(
        text(&set(&bytes, "p=2", "a\tz\nb")),
        "[p=1] \tHello\n[p=2] a\tz\nb\n"
    );
}

#[test]
fn tabs_in_inserted_and_created_text_are_tab_elements() {
    let bytes = create(docx(), &"```\n\tindented\n```".into(), &no_images).unwrap();
    assert!(part(&bytes, "word/document.xml").contains("<w:tab/>"));
    let out = set(
        &word("<w:p><w:r><w:t>one</w:t></w:r></w:p><w:p><w:r><w:t>two</w:t></w:r></w:p>"),
        "p=1-2",
        "one\nnew\tcell\ntwo",
    );
    let xml = part(&out, "word/document.xml");
    assert!(xml.contains("<w:tab/>") && !xml.contains("&#9;"), "{xml}");
}

#[test]
fn literal_newlines_in_a_text_element_do_not_become_breaks() {
    let bytes = word("<w:p><w:r><w:t>first\nsecond third</w:t></w:r></w:p>");
    let out = edit(
        docx(),
        &bytes,
        &[change(json!({"find": "third", "replace": "3rd"}))],
    )
    .unwrap();
    assert!(!part(&out, "word/document.xml").contains("<w:br/>"));
}

#[test]
fn appending_after_a_link_or_field_leaves_it_alone() {
    let link = word(
        "<w:p><w:r><w:t xml:space=\"preserve\">See </w:t></w:r><w:hyperlink w:anchor=\"x\"><w:r><w:rPr><w:u w:val=\"single\"/></w:rPr><w:t>site</w:t></w:r></w:hyperlink></w:p>",
    );
    let xml = part(&set(&link, "p=1", "See site today"), "word/document.xml");
    assert!(
        xml.contains("<w:t>site</w:t></w:r></w:hyperlink><w:r>"),
        "{xml}"
    );
    let field = word(
        "<w:p><w:r><w:t xml:space=\"preserve\">Page </w:t></w:r><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText>PAGE</w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>7</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>",
    );
    let xml = part(&set(&field, "p=1", "Page 7 of many"), "word/document.xml");
    let end = xml.find("fldCharType=\"end\"").unwrap();
    assert!(xml.find("of many").unwrap() > end, "{xml}");
}

const PICTURE: &str = "<w:p><w:r><w:drawing><wp:inline xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\"><wp:docPr id=\"1\" name=\"Chart picture\"/></wp:inline></w:drawing></w:r></w:p>";

#[test]
fn undoing_an_added_empty_paragraph_keeps_the_picture_next_to_it() {
    let tail = "<w:p><w:r><w:t>end</w:t></w:r></w:p>";
    let before = word(&format!("{PICTURE}{tail}"));
    for after in [
        format!("<w:p/>{PICTURE}{tail}"),
        format!("{PICTURE}<w:p/>{tail}"),
    ] {
        let after = word(&after);
        let out = reverted(docx(), &before, &after);
        assert!(part(&out, "word/document.xml").contains("Chart picture"));
        assert_eq!(text(&out), text(&before));
    }
}

#[test]
fn undoing_a_deletion_restores_the_text_or_is_not_offered() {
    let run = |props: &str, text: &str| {
        format!("<w:r><w:rPr>{props}</w:rPr><w:t xml:space=\"preserve\">{text}</w:t></w:r>")
    };
    for body in [
        format!(
            "{}{}",
            run("<w:b/>", "Hel"),
            run("<w:b/><w:color w:val=\"FF0000\"/>", "lo")
        ),
        run("<w:b/><w:i/>", "both"),
        run("", "  padded  "),
        "<w:r><w:t>a</w:t><w:br/><w:t>b</w:t></w:r>".into(),
        "<w:r><w:tab/><w:t>tabbed</w:t></w:r>".into(),
        run("", "![x](y) &lt;tag&gt; &amp; ``` &amp;#32;"),
        format!(
            "{}<w:hyperlink w:anchor=\"spot\">{}</w:hyperlink>",
            run("", "See "),
            run("", "there")
        ),
        "<w:fldSimple w:instr=\"DATE\"><w:r><w:t>today</w:t></w:r></w:fldSimple>".into(),
    ] {
        let keep = "<w:p><w:r><w:t>keep</w:t></w:r></w:p>";
        let before = word(&format!("{keep}<w:p>{body}</w:p>{keep}"));
        let after = word(&format!("{keep}{keep}"));
        let differences = compare(docx(), &before, &after).unwrap();
        assert_eq!(differences.len(), 1, "{body}");
        // Only the field can't be written back.
        assert_eq!(
            differences[0].revert.is_none(),
            body.contains("fldSimple"),
            "{body}"
        );
        if let Some(revert) = differences[0].revert.clone() {
            let out = edit(docx(), &after, &[revert]).unwrap();
            assert_eq!(text(&out), text(&before), "{body}");
        }
    }
}

#[test]
fn a_cut_table_says_how_to_reach_the_rest() {
    let cell = "<w:tc><w:p><w:r><w:t>value</w:t></w:r></w:p></w:tc>";
    let bytes = word(&format!(
        "<w:tbl>{}</w:tbl>",
        format!("<w:tr>{cell}</w:tr>").repeat(40)
    ));
    let excerpt = read(docx(), &bytes, None, 200).unwrap();
    assert!(excerpt.text.contains("&cell="), "{}", excerpt.text);
    assert!(excerpt.text.contains("cut"), "{}", excerpt.text);
}

#[test]
fn links_can_be_inserted_without_a_declared_relationship_prefix() {
    let bytes = word("<w:p><w:r><w:t>x</w:t></w:r></w:p>");
    let bare = part(&bytes, "word/document.xml").replace(
        " xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"",
        "",
    );
    let bytes = with(&bytes, &[("word/document.xml", &bare)]);
    let out = edit(
        docx(),
        &bytes,
        &[change(
            json!({"at": "p=1", "insert": "after", "text": "[a](https://example.com)"}),
        )],
    )
    .unwrap();
    let xml = part(&out, "word/document.xml");
    assert!(!xml.contains("r:id=") || xml.contains("xmlns:r="), "{xml}");
}

#[test]
fn search_ignores_the_label_read_puts_before_a_table() {
    let path = Path::new("a.pptx");
    let deck = create(
        path,
        &json!({"slides": [{"title": "T", "table": [["a", "b"], ["c", "d"]]}]}),
        &no_images,
    )
    .unwrap();
    assert!(search(path, &deck, "table", 5).unwrap().is_empty());
}

#[test]
fn deleting_a_slide_drops_references_from_view_properties() {
    let path = Path::new("a.pptx");
    let deck = create(
        path,
        &json!({"slides": [{"title": "One"}, {"title": "Two"}]}),
        &no_images,
    )
    .unwrap();
    let rels = "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide\" Target=\"slides/slide1.xml\"/></Relationships>";
    let view = "<p:viewPr xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><p:outlineViewPr><p:sldLst><p:sld r:id=\"rId1\" collapse=\"1\"/></p:sldLst></p:outlineViewPr></p:viewPr>";
    let deck = with(
        &deck,
        &[
            ("ppt/viewProps.xml", view),
            ("ppt/_rels/viewProps.xml.rels", rels),
        ],
    );
    let out = edit(
        path,
        &deck,
        &[change(json!({"at": "slide=1", "delete": true}))],
    )
    .unwrap();
    assert!(!part(&out, "ppt/_rels/viewProps.xml.rels").contains("slide1.xml"));
    assert!(!part(&out, "ppt/viewProps.xml").contains("rId1"));
}

#[test]
fn the_viewers_cell_address_changes_exactly_that_cell() {
    let cell = |props: &str, text: &str| {
        format!("<w:tc><w:tcPr>{props}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>")
    };
    let span = "<w:gridSpan w:val=\"2\"/>";
    let start = "<w:vMerge w:val=\"restart\"/>";
    let next = "<w:vMerge/>";
    let body = format!(
        "<w:tbl><w:tr>{}{}{}</w:tr><w:tr>{}{}{}{}</w:tr><w:tr><w:trPr><w:gridBefore w:val=\"2\"/></w:trPr>{}{}</w:tr></w:tbl>",
        cell(span, "A"),
        cell(start, "B"),
        cell("", "C"),
        cell("", "D"),
        cell("", "E"),
        cell(next, ""),
        cell("", "F"),
        cell(next, ""),
        cell("", "G"),
    );
    let bytes = word(&body);
    let model = helix_documents::open(docx(), &bytes).unwrap().model;
    let mut seen = 0;
    for (r, row) in model["blocks"][0]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        for (index, shown) in row.as_array().unwrap().iter().enumerate() {
            let column = shown["col"].as_u64().unwrap_or(index as u64 + 1);
            let old = shown["blocks"][0]["runs"][0]["t"].as_str().unwrap();
            let at = format!("p=1&cell={},{column}", r + 1);
            let out = set(&bytes, &at, "new");
            let differences = compare(docx(), &bytes, &out).unwrap();
            assert_eq!(differences.len(), 1, "{at}");
            assert_eq!(differences[0].at, at);
            assert_eq!(differences[0].before.as_deref(), Some(old));
            assert!(text(&bytes).contains(&format!("[{at}] {old}\n")), "{at}");
            assert_eq!(search(docx(), &bytes, old, 5).unwrap()[0].at, at);
            seen += 1;
        }
    }
    assert_eq!(seen, 7);
}

#[test]
fn an_unchanged_paragraph_keeps_its_line_break_when_lines_are_added() {
    let path = Path::new("a.pptx");
    let deck = create(
        path,
        &json!({"slides": [{"title": "T", "body": "x"}]}),
        &no_images,
    )
    .unwrap();
    let slide = part(&deck, "ppt/slides/slide1.xml").replace(
        "<a:t>x</a:t></a:r>",
        "<a:t>x</a:t></a:r><a:br/><a:r><a:t>y</a:t></a:r></a:p><a:p><a:r><a:t>z</a:t></a:r>",
    );
    let deck = with(&deck, &[("ppt/slides/slide1.xml", &slide)]);
    let out = edit(
        path,
        &deck,
        &[change(
            json!({"at": "slide=1&shape=3", "text": "x\ny\nz\nw"}),
        )],
    )
    .unwrap();
    assert!(part(&out, "ppt/slides/slide1.xml").contains("<a:br"));
}

/// A small seeded generator, so a failure can be replayed.
struct Seed(u64);

impl Seed {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 33) as usize % n
    }
    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

const WORDS: &[&str] = &[
    "alpha",
    "beta",
    "R&amp;D",
    "&lt;x&gt;",
    "\u{5d0}\u{5d1}\u{5d2}",
    "\u{1f468}\u{200d}\u{1f469}",
    "e\u{301}",
    "1.",
    "**",
    "_a_",
    "[b](c)",
    "#",
    "|",
    "\\",
    "&amp;#32;",
    "`",
];
const TYPED: &[&str] = &[
    "alpha",
    "gamma",
    "R&D",
    "<y>",
    "\u{5d3}",
    "\u{1f600}",
    "12",
    "#",
    "|",
    "*",
    "\t",
];

fn run_xml(seed: &mut Seed) -> String {
    let props = seed.pick(&[
        "",
        "<w:b/>",
        "<w:i/>",
        "<w:b/><w:i/>",
        "<w:color w:val=\"FF0000\"/>",
    ]);
    let gap = seed.pick(&[" ", "", " "]);
    let text = format!("{}{gap}{}{gap}", seed.pick(WORDS), seed.pick(WORDS));
    format!("<w:r><w:rPr>{props}</w:rPr><w:t xml:space=\"preserve\">{text}</w:t></w:r>")
}

fn paragraph(seed: &mut Seed) -> String {
    let style = seed.pick(&[
        "",
        "",
        "<w:pStyle w:val=\"Heading1\"/>",
        "<w:jc w:val=\"right\"/>",
    ]);
    let mut body = String::new();
    for _ in 0..seed.below(4) {
        match seed.below(10) {
            0 => body.push_str("<w:r><w:tab/></w:r>"),
            1 => body.push_str("<w:r><w:br/></w:r>"),
            2 => body.push_str(&format!(
                "<w:hyperlink w:anchor=\"a\">{}</w:hyperlink>",
                run_xml(seed)
            )),
            3 => body.push_str("<w:r><w:footnoteReference w:id=\"2\"/></w:r>"),
            4 => body.push_str(&format!(
                "<w:ins w:id=\"1\" w:author=\"a\">{}</w:ins>",
                run_xml(seed)
            )),
            5 => body.push_str(&format!(
                "<w:sdt><w:sdtContent>{}</w:sdtContent></w:sdt>",
                run_xml(seed)
            )),
            6 => body
                .push_str("<w:bookmarkStart w:id=\"3\" w:name=\"m\"/><w:bookmarkEnd w:id=\"3\"/>"),
            _ => body.push_str(&run_xml(seed)),
        }
    }
    format!("<w:p><w:pPr>{style}</w:pPr>{body}</w:p>")
}

fn table(seed: &mut Seed) -> String {
    let columns = 1 + seed.below(3);
    let rows: String = (0..1 + seed.below(3))
        .map(|_| {
            let cells: String = (0..columns)
                .map(|_| format!("<w:tc>{}</w:tc>", paragraph(seed)))
                .collect();
            format!("<w:tr>{cells}</w:tr>")
        })
        .collect();
    format!("<w:tbl>{rows}</w:tbl>")
}

fn document(seed: &mut Seed) -> Vec<String> {
    let mut blocks: Vec<String> = Vec::new();
    for _ in 0..1 + seed.below(5) {
        // Word merges tables that touch, so it never writes two in a row.
        if seed.below(6) == 0 && blocks.last().is_none_or(|b| !b.starts_with("<w:tbl")) {
            blocks.push(table(seed));
        } else {
            blocks.push(paragraph(seed));
        }
    }
    // Nor does a body end with a table.
    if blocks.last().is_some_and(|b| b.starts_with("<w:tbl")) {
        blocks.push("<w:p/>".into());
    }
    blocks
}

/// Read output without block numbers, which inserts and deletes move.
fn plain(bytes: &[u8]) -> String {
    text(bytes)
        .lines()
        .map(|line| match line.strip_prefix('[') {
            Some(rest) => match rest.split_once(']') {
                Some((at, text)) => {
                    let cell = at.split_once('&').map_or("", |c| c.1);
                    format!("{cell}{text}\n")
                }
                None => format!("{line}\n"),
            },
            None => format!("{line}\n"),
        })
        .collect()
}

fn marks(xml: &str) -> [usize; 4] {
    [
        "<w:footnoteReference",
        "<w:bookmarkStart",
        "<w:hyperlink",
        "<w:sdtContent>",
    ]
    .map(|tag| xml.matches(tag).count())
}

/// Seeds that once failed. `HELIX_OFFICE_SEEDS=60000` runs that many from 0.
const FOUND: &[u64] = &[369, 606, 690, 2870, 3525, 9537, 13021];

#[test]
fn seeded_edits_touch_only_their_block_and_revert() {
    let count: u64 = std::env::var("HELIX_OFFICE_SEEDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(500);
    let (mut edited, mut undone) = (0, 0);
    for start in (0..count).chain(FOUND.iter().copied()) {
        let mut seed = Seed(start);
        let blocks = document(&mut seed);
        let bytes = word(&blocks.concat());
        let shown = text(&bytes);
        let at = seed.below(blocks.len()) + 1;
        let typed: String = (0..seed.below(5))
            .map(|_| seed.pick(TYPED))
            .collect::<Vec<_>>()
            .join(" ");
        let is_table = blocks[at - 1].starts_with("<w:tbl");
        let target = if is_table {
            format!("p={at}&cell=1,1")
        } else {
            format!("p={at}")
        };
        let one = match seed.below(5) {
            0 => json!({"at": format!("p={at}"), "delete": true}),
            1 => {
                json!({"at": format!("p={at}"), "insert": seed.pick(&["before", "after"]), "text": "new line"})
            }
            // Keep part of what is there and type into the middle of it.
            _ => {
                let old = shown
                    .split(&format!("[{target}] "))
                    .nth(1)
                    .map(|rest| rest.split("\n[p=").next().unwrap().trim_end_matches('\n'))
                    .unwrap_or_default()
                    .trim_start_matches('#')
                    .trim_start()
                    .to_owned();
                let chars: Vec<char> = old.chars().collect();
                let a = seed.below(chars.len() + 1);
                let b = a + seed.below(chars.len() - a + 1);
                let mut new: String = chars[..a].iter().collect();
                new.push_str(&typed);
                new.extend(&chars[b..]);
                json!({"at": target, "text": new})
            }
        };
        let context = || format!("seed {start}: {one}\n{}", blocks.concat());
        let Ok(out) = edit(docx(), &bytes, &[change(one.clone())]) else {
            continue;
        };
        edited += 1;
        let xml = part(&out, "word/document.xml");
        let original = part(&bytes, "word/document.xml");
        for (i, block) in blocks.iter().enumerate() {
            assert!(
                i + 1 == at || xml.contains(block.as_str()),
                "{}\n{xml}",
                context()
            );
        }
        read(docx(), &out, None, 100_000).unwrap();
        // Retyping a paragraph keeps its notes, bookmarks and controls.
        if let Some(new) = one["text"].as_str().filter(|_| one["insert"].is_null()) {
            assert_eq!(marks(&xml), marks(&original), "{}\n{xml}", context());
            let note = |s: &str| s.matches("[^1]").count();
            if note(&shown) == 0 && !is_table {
                let line = format!("] {new}\n");
                assert!(
                    text(&out).contains(&line) || text(&out).contains(&format!(" {new}\n")),
                    "{}\n{}\n{xml}",
                    context(),
                    text(&out)
                );
            }
        }
        let differences = compare(docx(), &bytes, &out).unwrap();
        let changes: Vec<Change> = differences
            .iter()
            .filter_map(|d| d.revert.clone())
            .collect();
        if changes.len() == differences.len() {
            let back =
                edit(docx(), &out, &changes).unwrap_or_else(|e| panic!("{e}\n{}", context()));
            assert_eq!(plain(&back), plain(&bytes), "{}\n{changes:?}", context());
            undone += 1;
        }
    }
    let count = count as usize;
    assert!(
        edited > count * 2 / 3 && undone > count / 2,
        "{edited} {undone}"
    );
}

/// The library's ranges for this pair overlap.
#[test]
fn a_tangled_difference_still_edits() {
    let bytes = word(
        "<w:p><w:r><w:t xml:space=\"preserve\">[b](c12 \u{5d3} R&amp;D* _a_R&amp;D</w:t></w:r></w:p>",
    );
    let new = "[b](c) ** _a_R&D";
    assert_eq!(text(&set(&bytes, "p=1", new)), format!("[p=1] {new}\n"));
}

#[test]
fn text_that_begins_like_a_note_number_is_not_swallowed() {
    let before = word(
        "<w:p><w:r><w:footnoteReference w:id=\"2\"/></w:r><w:r><w:t>1. first</w:t></w:r></w:p>",
    );
    let after = set(&before, "p=1", "[^1]changed");
    assert_eq!(
        text(&reverted(docx(), &before, &after)),
        "[p=1] [^1]1. first\n"
    );
    assert_eq!(
        text(&set(&before, "p=1", "[^1]11 items")),
        "[p=1] [^1]11 items\n"
    );
}

#[test]
fn restoring_a_table_before_a_paragraph_adds_no_blank_one() {
    let cell = "<w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc>";
    let line = "<w:p><w:r><w:t>two</w:t></w:r></w:p>";
    let bytes = word(&format!("<w:tbl><w:tr>{cell}</w:tr></w:tbl>{line}"));
    let restore = json!({"at": "p=1", "insert": "after", "text": "| b |\n|---|\n"});
    let out = edit(docx(), &bytes, &[change(restore)]).unwrap();
    // One paragraph between the tables, and only the one that was there after.
    assert_eq!(part(&out, "word/document.xml").matches("<w:p/>").count(), 1);
}

const NOTE: &str = "<w:r><w:footnoteReference w:id=\"2\"/></w:r>";
const SECOND: &str = "<w:r><w:footnoteReference w:id=\"3\"/></w:r>";
const MATH: &str = "<m:oMath xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\"><m:r><m:t>x=1</m:t></m:r></m:oMath>";
const SHAPE: &str = "<w:r><w:pict/></w:r>";

fn picture(id: &str) -> String {
    format!(
        "<w:drawing><wp:inline xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><wp:docPr id=\"1\" name=\"Logo\"/><a:blip r:embed=\"{id}\"/></wp:inline></w:drawing>"
    )
}

fn run(text: &str) -> String {
    format!("<w:r><w:t xml:space=\"preserve\">{text}</w:t></w:r>")
}

fn line(body: &str) -> Vec<u8> {
    word(&format!("<w:p>{body}</w:p>"))
}

/// What read shows of the first paragraph.
fn first(bytes: &[u8]) -> String {
    let all = text(bytes);
    let line = all.strip_prefix("[p=1] ").unwrap();
    line.strip_suffix('\n').unwrap().to_owned()
}

fn retyped(body: &str, new: &str) -> String {
    first(&set(&line(body), "p=1", new))
}

/// The text of the text elements alone.
fn own(bytes: &[u8]) -> String {
    let xml = part(bytes, "word/document.xml");
    xml.split("<w:t")
        .skip(1)
        .filter(|rest| rest.starts_with(['>', ' ']))
        .map(|rest| {
            let rest = rest.split_once('>').unwrap().1;
            rest.split_once("</w:t>").unwrap().0
        })
        .collect()
}

#[test]
fn typed_characters_are_never_taken_for_part_of_an_object() {
    let sales = format!("{}{NOTE}", run("Sales in 2020"));
    assert_eq!(retyped(&sales, "Sales in 2021"), "Sales in 2021[^1]");
    assert_eq!(retyped(&sales, "Sales in 20211"), "Sales in 20211[^1]");
    assert_eq!(retyped(&sales, "Sales in 20201"), "Sales in 2020[^1]");
    let see = format!("{}{SHAPE}{}{NOTE}", run("See "), run(" ok"));
    assert_eq!(
        retyped(&see, "See [drawing] fine1"),
        "See [drawing] fine[^1]"
    );
    let chart = format!("{}{SHAPE}", run("Our results "));
    assert_eq!(
        retyped(&chart, "Our winning results"),
        "Our winning results[drawing]"
    );
}

#[test]
fn a_private_use_character_is_ordinary_text() {
    let mac = format!("{}{NOTE}", run("Buy a Mac"));
    for new in [
        "Buy a Mac[^1] by \u{f8ff} now",
        "Buy a \u{f8ff} Mac today[^1]",
    ] {
        assert_eq!(retyped(&mac, new), new);
    }
}

#[test]
fn a_marker_typed_as_text_is_not_the_note() {
    let body = format!("{}{NOTE}", run("Use [^1] syntax"));
    let out = set(&line(&body), "p=1", "Use [^1] syntax!1");
    assert_eq!(own(&out), "Use [^1] syntax!1");
    let body = format!("{}{NOTE}{}", run("Use [^1]"), run(" here"));
    assert_eq!(retyped(&body, "Use [^1] here"), "Use [^1][^1] here");
}

#[test]
fn text_typed_beside_an_object_goes_where_it_was_typed() {
    let shared = "<w:r><w:t>abc</w:t><w:footnoteReference w:id=\"2\"/><w:t>def</w:t></w:r>";
    assert_eq!(retyped(shared, "abc[^1]Xdef"), "abc[^1]Xdef");
    let ahead = format!("<w:r><w:tab/>{}<w:t>def</w:t></w:r>", picture("p"));
    assert_eq!(
        retyped(&ahead, "\tX[image: Logo]def"),
        "\tX[image: Logo]def"
    );
    let math = format!("{}{MATH}", run("Let "));
    assert_eq!(
        retyped(&math, "Let [equation: x=1] hold"),
        "Let [equation: x=1] hold"
    );
    assert_eq!(retyped(&math, "Let x=1 hold"), "Let [equation: x=1] hold");
}

#[test]
fn a_note_does_not_cut_a_word_in_half_formatting() {
    let bold = "<w:r><w:rPr><w:b/></w:rPr><w:t>red</w:t></w:r>";
    let body = format!("{}{bold}{}{NOTE}", run("The "), run(" car"));
    let out = set(&line(&body), "p=1", "The hired car[^1]");
    let xml = part(&out, "word/document.xml");
    assert!(xml.contains(">hired</w:t>"), "{xml}");
}

#[test]
fn a_slide_number_field_does_not_take_the_text_typed_after_it() {
    let path = Path::new("a.pptx");
    let deck = create(
        path,
        &json!({"slides": [{"title": "T", "body": "b"}]}),
        &no_images,
    )
    .unwrap();
    let slide = part(&deck, "ppt/slides/slide1.xml").replace(
        "<a:t>b</a:t></a:r>",
        "<a:t>Page </a:t></a:r><a:fld id=\"{B6F15528-21DE-4FAA-801E-634DDDAF4B2B}\" type=\"slidenum\"><a:t>3</a:t></a:fld>",
    );
    let deck = with(&deck, &[("ppt/slides/slide1.xml", &slide)]);
    let typed = json!({"at": "slide=1&shape=3", "text": "Page 3 of 10"});
    let out = edit(path, &deck, &[change(typed)]).unwrap();
    let slide = part(&out, "ppt/slides/slide1.xml");
    assert!(slide.contains("<a:t>3</a:t></a:fld>"), "{slide}");
}

/// Every revert offered for `after` brings `before` back.
fn honest(before: &[u8], after: &[u8]) -> usize {
    let differences = compare(docx(), before, after).unwrap();
    assert!(!differences.is_empty(), "{}", text(before));
    let changes: Vec<Change> = differences
        .iter()
        .filter_map(|d| d.revert.clone())
        .collect();
    let offered = changes.len();
    if offered > 0 {
        let back = edit(docx(), after, &changes).unwrap();
        assert!(compare(docx(), before, &back).unwrap().is_empty());
    }
    offered
}

#[test]
fn an_undo_is_offered_only_if_it_brings_the_content_back() {
    let claim = run("Claim");
    let pictured = format!("<w:r>{}</w:r>{claim}", picture("p"));
    let cell =
        |body: &str| format!("<w:tbl><w:tr><w:tc><w:p>{body}</w:p></w:tc></w:tr></w:tbl><w:p/>");
    let other = MATH.replace("x=1", "x=2");
    for (before, after) in [
        (line(&format!("{claim}{NOTE}")), line(&claim)),
        (line(&pictured), line(&run("Claims now"))),
        (word(&cell(&pictured)), word(&cell(&claim))),
        (
            line(&format!("{claim}{MATH}")),
            line(&format!("{claim}{other}")),
        ),
    ] {
        assert_eq!(honest(&before, &after), 0);
    }
    let noted = format!("{claim}{NOTE}");
    let changed = format!("{}{NOTE}", run("Claims"));
    assert_eq!(honest(&line(&noted), &line(&changed)), 1);
}

#[test]
fn compare_sees_what_pictures_and_links_point_at() {
    // Two pictures with one name and different contents.
    let kind = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let relate = |bytes: &[u8]| {
        let rels = part(bytes, "word/_rels/document.xml.rels").replace(
            "</Relationships>",
            &format!("<Relationship Id=\"p1\" Type=\"{kind}/image\" Target=\"media/one.png\"/><Relationship Id=\"p2\" Type=\"{kind}/image\" Target=\"media/two.png\"/><Relationship Id=\"l1\" Type=\"{kind}/hyperlink\" Target=\"http://a.example/\" TargetMode=\"External\"/><Relationship Id=\"l2\" Type=\"{kind}/hyperlink\" Target=\"http://b.example/\" TargetMode=\"External\"/></Relationships>"),
        );
        with(
            bytes,
            &[
                ("word/_rels/document.xml.rels", &rels),
                ("word/media/one.png", "one"),
                ("word/media/two.png", "two"),
            ],
        )
    };
    let shown = |id: &str| relate(&line(&format!("<w:r>{}</w:r>", picture(id))));
    let link = |id: &str| {
        relate(&line(&format!(
            "<w:hyperlink r:id=\"{id}\">{}</w:hyperlink>",
            run("s")
        )))
    };
    let plain = relate(&line(&run("s")));
    for (before, after) in [
        (shown("p1"), shown("p2")),
        (link("l1"), link("l2")),
        (link("l1"), plain),
    ] {
        assert_eq!(honest(&before, &after), 0);
    }
}

#[test]
fn a_renumbered_note_is_not_a_change() {
    let notes = |bytes: &[u8], id: u32| {
        let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        let footnotes = format!(
            "<w:footnotes xmlns:w=\"{w}\"><w:footnote w:id=\"{id}\"><w:p><w:r><w:t>Source.</w:t></w:r></w:p></w:footnote></w:footnotes>"
        );
        let rels = part(bytes, "word/_rels/document.xml.rels").replace(
            "</Relationships>",
            "<Relationship Id=\"fn\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes\" Target=\"footnotes.xml\"/></Relationships>",
        );
        with(
            bytes,
            &[
                ("word/_rels/document.xml.rels", &rels),
                ("word/footnotes.xml", &footnotes),
            ],
        )
    };
    let body = |id: u32| {
        format!(
            "{}<w:r><w:footnoteReference w:id=\"{id}\"/></w:r>",
            run("A")
        )
    };
    let before = notes(&line(&body(2)), 2);
    let after = notes(&line(&body(7)), 7);
    assert!(compare(docx(), &before, &after).unwrap().is_empty());
}

#[test]
fn a_deleted_table_is_not_restored_with_an_extra_column() {
    let kind = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let keep = format!("<w:p>{}</w:p>", run("keep"));
    let cell = format!(
        "<w:tc><w:p><w:hyperlink r:id=\"l\">{}</w:hyperlink></w:p></w:tc>",
        run("L")
    );
    let relate = |bytes: &[u8]| {
        let rels = part(bytes, "word/_rels/document.xml.rels").replace(
            "</Relationships>",
            &format!("<Relationship Id=\"l\" Type=\"{kind}/hyperlink\" Target=\"http://a.example/?q=a|b\" TargetMode=\"External\"/></Relationships>"),
        );
        with(bytes, &[("word/_rels/document.xml.rels", &rels)])
    };
    let before = relate(&word(&format!(
        "{keep}<w:tbl><w:tr>{cell}</w:tr></w:tbl>{keep}"
    )));
    let after = relate(&word(&format!("{keep}{keep}")));
    assert_eq!(honest(&before, &after), 0);
}

#[test]
fn a_rewritten_part_keeps_its_byte_order_mark() {
    let bytes = line(&run("Alpha"));
    let marked = format!("\u{feff}{}", part(&bytes, "word/document.xml"));
    let bytes = with(&bytes, &[("word/document.xml", &marked)]);
    let out = set(&bytes, "p=1", "Beta");
    assert!(part(&out, "word/document.xml").starts_with("\u{feff}<"));
}

#[test]
fn the_viewer_learns_the_marker_of_every_object_run() {
    let body = format!("{}{NOTE}{SECOND}{MATH}{MATH}{SHAPE}{SHAPE}", run("A"));
    let model = helix_documents::open(docx(), &line(&body)).unwrap().model;
    let runs = model["blocks"][0]["runs"].as_array().unwrap();
    let marks: Vec<&str> = runs.iter().filter_map(|r| r["mark"].as_str()).collect();
    assert_eq!(
        marks,
        [
            "[^1]",
            "[^2]",
            "[equation: x=1]",
            "[equation: x=1]",
            "[drawing]",
            "[drawing]"
        ]
    );
}

fn slides(count: usize) -> Vec<u8> {
    let slides: Vec<_> = (0..count)
        .map(|i| json!({"title": i.to_string(), "body": "b", "notes": "n"}))
        .collect();
    create(Path::new("a.pptx"), &json!({"slides": slides}), &no_images).unwrap()
}

#[test]
fn adjacent_slides_share_layout_but_keep_their_own_color_mapping() {
    let deck = slides(3);
    let second = "ppt/slides/slide2.xml";
    let third = "ppt/slides/slide3.xml";
    let background = |name| {
        part(&deck, name).replace(
            "<p:cSld>",
            r#"<p:cSld><p:bg><p:bgPr><a:solidFill><a:schemeClr val="bg1"/></a:solidFill></p:bgPr></p:bg>"#,
        )
    };
    let blue = background(second).replace(
        "<a:masterClrMapping/>",
        r#"<a:overrideClrMapping bg1="accent1"/>"#,
    );
    let edited = with(&deck, &[(second, &blue), (third, &background(third))]);
    let model = open(Path::new("a.pptx"), &edited).unwrap().model;
    assert_eq!(model["slides"][1]["fill"], "#2563eb");
    assert_eq!(model["slides"][2]["fill"], "#ffffff");
}

fn relationship(bytes: &[u8], rels: &str) -> String {
    part(bytes, rels).replace(
        "</Relationships>",
        "<Relationship Id=\"rId99\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide\" Target=\"../slides/slide1.xml\"/></Relationships>",
    )
}

fn without_first(deck: &[u8]) -> anyhow::Result<Vec<u8>> {
    let gone = change(json!({"at": "slide=1", "delete": true}));
    edit(Path::new("a.pptx"), deck, &[gone])
}

#[test]
fn deleting_a_slide_leaves_no_dangling_link() {
    let deck = slides(2);
    let master = "ppt/slideMasters/slideMaster1.xml";
    let rels = "ppt/slideMasters/_rels/slideMaster1.xml.rels";
    let shape = "<p:sp><p:nvSpPr><p:cNvPr id=\"77\" name=\"Home\"><a:hlinkClick r:id=\"rId99\"/></p:cNvPr><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/></p:sp></p:spTree>";
    let linked = with(
        &deck,
        &[
            (rels, &relationship(&deck, rels)),
            (master, &part(&deck, master).replace("</p:spTree>", shape)),
        ],
    );
    assert!(without_first(&linked).is_err());

    // A relationship nothing uses goes with the slide it pointed at.
    let mut zip = zip::ZipArchive::new(Cursor::new(&deck[..])).unwrap();
    let notes = (0..zip.len())
        .map(|i| zip.by_index(i).unwrap().name().unwrap().into_owned())
        .filter(|n| n.starts_with("ppt/notesSlides/_rels/"))
        .find(|n| part(&deck, n).contains("slide2.xml"))
        .unwrap();
    let linked = with(&deck, &[(&notes, &relationship(&deck, &notes))]);
    let out = without_first(&linked).unwrap();
    assert!(!part(&out, &notes).contains("slide1.xml"));
}

#[test]
fn a_new_slide_id_is_above_the_ids_sections_list() {
    let deck = slides(1);
    let section = "<p:extLst><p:ext uri=\"{521415D9-36F7-43E2-AB2F-B90AF26B5E84}\"><p14:sectionLst xmlns:p14=\"http://schemas.microsoft.com/office/powerpoint/2010/main\"><p14:section name=\"A\" id=\"{6A1B3C1E-0000-4000-8000-000000000001}\"><p14:sldIdLst><p14:sldId id=\"256\"/><p14:sldId id=\"900\"/></p14:sldIdLst></p14:section></p14:sectionLst></p:ext></p:extLst></p:presentation>";
    let presentation = part(&deck, "ppt/presentation.xml").replace("</p:presentation>", section);
    let deck = with(&deck, &[("ppt/presentation.xml", &presentation)]);
    let added = json!({"at": "slide=1", "insert": "after", "text": "X"});
    let out = edit(Path::new("a.pptx"), &deck, &[change(added)]).unwrap();
    let presentation = part(&out, "ppt/presentation.xml");
    assert!(
        presentation.contains("<p:sldId id=\"901\""),
        "{presentation}"
    );
}

#[test]
fn an_equation_is_not_found_inside_a_word() {
    for (letter, old, new) in [
        ("x", "Let ", "Let the maximum be"),
        ("a", "The rate ", "The value is fixed"),
    ] {
        let equation = MATH.replace("x=1", letter);
        let rest = if letter == "x" { " be" } else { " is fixed" };
        let body = format!("{}{equation}{}", run(old), run(rest));
        let out = set(&line(&body), "p=1", new);
        assert_eq!(own(&out), new, "{}", first(&out));
    }
}

const BOLD_PAGE: &str = "<w:r><w:rPr><w:b/></w:rPr><w:t xml:space=\"preserve\">Page </w:t></w:r>";

#[test]
fn replacing_text_across_a_field_or_link_writes_outside_it() {
    for (tag, open) in [
        ("w:fldSimple", "<w:fldSimple w:instr=\"PAGE\">"),
        ("w:hyperlink", "<w:hyperlink w:anchor=\"a\">"),
    ] {
        let body = format!("{BOLD_PAGE}{open}{}</{tag}>", run("7"));
        let out = set(&line(&body), "p=1", "None");
        assert_eq!(own(&out), "None");
        let xml = part(&out, "word/document.xml");
        let inside = xml.split_once(&format!("<{tag}")).unwrap().1;
        let inside = inside.split_once(&format!("</{tag}>")).unwrap().0;
        assert!(!inside.contains("None"), "{xml}");
    }

    // As many words as before must not share themselves out over a field, which
    // Word calculates again.
    let mark = |kind: &str| format!("<w:r><w:fldChar w:fldCharType=\"{kind}\"/></w:r>");
    let code = "<w:r><w:instrText> PAGE </w:instrText></w:r>";
    let simple = format!("<w:fldSimple w:instr=\"PAGE\">{}</w:fldSimple>", run("7"));
    let (begin, separate, end) = (mark("begin"), mark("separate"), mark("end"));
    let complex = format!("{begin}{code}{separate}{}{end}", run("7"));
    for field in [simple, complex] {
        let out = set(&line(&format!("{BOLD_PAGE}{field}")), "p=1", "See below");
        assert_eq!(own(&out), "See below");
        let xml = part(&out, "word/document.xml");
        assert!(xml.contains(">See below</w:t>"), "{xml}");
        assert!(xml.find("See below") < xml.find("PAGE"), "{xml}");
    }

    let path = Path::new("a.pptx");
    let deck = create(
        path,
        &json!({"slides": [{"title": "T", "body": "b"}]}),
        &no_images,
    )
    .unwrap();
    let slide = part(&deck, "ppt/slides/slide1.xml").replace(
        "<a:r><a:rPr lang=\"en-US\"></a:rPr><a:t>b</a:t></a:r>",
        "<a:r><a:rPr b=\"1\"/><a:t>Page </a:t></a:r><a:fld id=\"{B6F15528-21DE-4FAA-801E-634DDDAF4B2B}\" type=\"slidenum\"><a:t>7</a:t></a:fld>",
    );
    assert!(slide.contains("slidenum"), "{slide}");
    let deck = with(&deck, &[("ppt/slides/slide1.xml", &slide)]);
    for text in ["None", "See below"] {
        let typed = json!({"at": "slide=1&shape=3", "text": text});
        let out = edit(path, &deck, &[change(typed)]).unwrap();
        let slide = part(&out, "ppt/slides/slide1.xml");
        let (outside, field) = slide.split_once("<a:fld").unwrap();
        let field = field.split_once("</a:fld>").unwrap().0;
        assert!(
            !field.contains("None") && !field.contains("below"),
            "{slide}"
        );
        assert!(outside.contains(&format!(">{text}</a:t>")), "{slide}");
    }
}

#[test]
fn an_undo_does_not_leave_a_link_without_its_text() {
    let link = format!("<w:hyperlink w:anchor=\"a\">{}</w:hyperlink>", run("site"));
    let before = line(&format!("{}{link}{}", run("See "), run(" now")));
    let after = set(&before, "p=1", "See  now");
    assert_eq!(honest(&before, &after), 0);
    // Other words inside the link can be undone.
    let after = set(&before, "p=1", "See page now");
    assert_eq!(honest(&before, &after), 1);
}

#[test]
fn compare_sees_text_that_moves_between_cells_or_across_a_page_break() {
    let p = |t: &str| format!("<w:p>{}</w:p>", run(t));
    let cell = |body: String| format!("<w:tc>{body}</w:tc>");
    let table = |rows: &[String]| {
        let rows: String = rows.iter().map(|r| format!("<w:tr>{r}</w:tr>")).collect();
        word(&format!("<w:tbl>{rows}</w:tbl><w:p/>"))
    };
    let split = |a: String, b: String| table(&[cell(a) + &cell(b)]);
    // One cell loses its second paragraph to the other. Undo joins text into a
    // cell of one paragraph with a line break, so only the other cell offers it.
    let before = split(p("a"), p("b") + &p("c"));
    let after = split(p("a") + &p("b"), p("c"));
    let differences = compare(docx(), &before, &after).unwrap();
    let offered: Vec<bool> = differences.iter().map(|d| d.revert.is_some()).collect();
    assert_eq!(offered, [true, false]);
    let back = reverted(docx(), &before, &after);
    assert_eq!(compare(docx(), &before, &back).unwrap().len(), 1);
    let down = table(&[cell(p("a")), cell(p("b"))]);
    assert_eq!(honest(&split(p("a"), p("b")), &down), 0);

    let broken = |a: &str, b: &str| {
        line(&format!(
            "<w:r><w:t>{a}</w:t><w:br w:type=\"page\"/><w:t>{b}</w:t></w:r>"
        ))
    };
    assert_eq!(honest(&broken("a", "b"), &broken("ab", "")), 0);
    assert_eq!(honest(&broken("one ", "two"), &broken("one ", "six")), 1);
}

/// A paragraph of text with objects in it, some sharing a run with text.
fn around(objects: &[usize], text: &[String], shared: &[bool]) -> Vec<u8> {
    let drawing = picture("p");
    let inner = [
        "<w:footnoteReference w:id=\"2\"/>",
        "<w:footnoteReference w:id=\"3\"/>",
        "<w:pict/>",
        drawing.as_str(),
    ];
    let mut body = String::new();
    let mut open = String::new();
    for (i, stretch) in text.iter().enumerate() {
        open += &format!("<w:t xml:space=\"preserve\">{stretch}</w:t>");
        let Some(&object) = objects.get(i) else { break };
        match inner.get(object) {
            Some(object) if shared[i] => open += object,
            Some(object) => {
                body += &format!("<w:r>{open}</w:r><w:r>{object}</w:r>");
                open.clear();
            }
            None => {
                let letters = ["x=1", "a", "x"][object - inner.len()];
                let equation = MATH.replace("x=1", letters);
                body += &format!("<w:r>{open}</w:r>{equation}");
                open.clear();
            }
        }
    }
    line(&format!("{body}<w:r>{open}</w:r>"))
}

/// The objects of the first paragraph, in order.
fn order(bytes: &[u8]) -> Vec<String> {
    let xml = part(bytes, "word/document.xml");
    let mut found: Vec<(usize, &str)> = [
        "footnoteReference w:id=\"2\"",
        "footnoteReference w:id=\"3\"",
        "<w:pict",
        "<w:drawing",
        "<m:oMath ",
    ]
    .iter()
    .flat_map(|o| xml.match_indices(o))
    .collect();
    found.sort_unstable();
    found.into_iter().map(|f| f.1.to_owned()).collect()
}

/// What the viewer showed before it sent markers.
fn viewed(bytes: &[u8]) -> String {
    let model = helix_documents::open(docx(), bytes).unwrap().model;
    let runs = model["blocks"][0]["runs"].as_array().unwrap();
    runs.iter()
        .filter(|r| r["img"].is_null())
        .map(|r| r["t"].as_str().unwrap_or_default())
        .collect()
}

/// Typed words. None is a bare note number or a literal marker, which text
/// alone can't tell apart from the note.
const AROUND: &[&str] = &[
    "Sales ",
    "in ",
    "2020 ",
    "rose ",
    "10",
    "drawing ",
    "\u{f8ff} ",
    "profit",
    ".",
    "maximum ",
];

#[test]
fn seeded_text_around_objects_is_kept_in_all_three_forms() {
    let count: u64 = std::env::var("HELIX_OFFICE_SEEDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(400);
    for start in 0..count {
        let mut seed = Seed(start);
        let mut objects = Vec::new();
        for _ in 0..1 + seed.below(3) {
            let object = seed.below(7);
            if !objects.contains(&object) {
                objects.push(object);
            }
        }
        let shared: Vec<bool> = objects.iter().map(|_| seed.below(2) == 0).collect();
        let words = |seed: &mut Seed| -> String {
            (0..1 + seed.below(3)).map(|_| seed.pick(AROUND)).collect()
        };
        let old: Vec<String> = (0..=objects.len()).map(|_| words(&mut seed)).collect();
        let before = around(&objects, &old, &shared);
        for form in ["markers", "none", "viewer"] {
            let mut new = old.clone();
            // The old viewer's text names a note only beside an unchanged
            // neighbour, so change one stretch there.
            let only = seed.below(new.len());
            for (i, stretch) in new.iter_mut().enumerate() {
                if i == only || form != "viewer" && seed.below(2) == 0 {
                    *stretch = words(&mut seed);
                    // Digits typed against a note number would read as one
                    // longer number in the old viewer's text.
                    if form == "viewer" {
                        *stretch = stretch.replace("2020", "year").replace("10", "ten");
                        // An equation is only found apart from new words.
                        let beside = |n: usize| objects.get(n).is_some_and(|&o| o >= 4);
                        if i > 0 && beside(i - 1) {
                            stretch.insert(0, ' ');
                        }
                        if beside(i) {
                            stretch.push(' ');
                        }
                    }
                }
            }
            let want = around(&objects, &new, &shared);
            let typed = match form {
                "markers" => first(&want),
                "none" => new.concat(),
                _ => viewed(&want),
            };
            let out = set(&before, "p=1", &typed);
            let context = || format!("seed {start} {form}: {} -> {typed:?}", first(&before));
            assert_eq!(own(&out), new.concat(), "{}: {}", context(), first(&out));
            assert_eq!(order(&out), order(&before), "{}", context());
            if form == "markers" {
                assert_eq!(first(&out), first(&want), "{}", context());
            }
        }
    }
}

#[test]
fn many_undos_that_need_trying_out_take_one_copy() {
    let many = |word_: &str| {
        let body: String = (0..3000)
            .map(|i| {
                format!("<w:p><w:r><w:t>{word_} {i}</w:t><w:br/><w:t>rest {i}</w:t></w:r></w:p>")
            })
            .collect();
        word(&body)
    };
    let start = std::time::Instant::now();
    assert_eq!(honest(&many("old"), &many("new")), 3000);
    // One copy for each would take minutes.
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

#[test]
fn an_undo_does_not_leave_a_field_without_its_result() {
    let mark = |kind: &str| format!("<w:r><w:fldChar w:fldCharType=\"{kind}\"/></w:r>");
    let field = [
        mark("begin"),
        "<w:r><w:instrText> PAGE </w:instrText></w:r>".into(),
        mark("separate"),
        run("7"),
        mark("end"),
    ]
    .concat();
    let before = line(&format!("{}{field}{}", run("Page "), run(" of nine")));
    let after = set(&before, "p=1", "Page  of nine");
    assert_eq!(honest(&before, &after), 0);
}

#[test]
fn changing_a_links_word_with_the_next_one_keeps_both_places() {
    let link = |text: &str| format!("<w:hyperlink w:anchor=\"a\">{}</w:hyperlink>", run(text));
    let before = line(&format!("{}{}{}", run("See "), link("site"), run(" now")));
    let out = set(&before, "p=1", "See page later");
    assert_eq!(own(&out), "See page later");
    let xml = part(&out, "word/document.xml");
    let inside = xml.split_once("<w:hyperlink").unwrap().1;
    let inside = inside.split_once("</w:hyperlink>").unwrap().0;
    assert!(
        inside.contains(">page<") && !inside.contains("later"),
        "{xml}"
    );
    assert_eq!(honest(&before, &out), 1);
}

#[test]
fn compare_sees_text_that_only_leaves_a_field() {
    let field = |text: &str| format!("<w:fldSimple w:instr=\"PAGE\">{text}</w:fldSimple>");
    let mark = |kind: &str| format!("<w:r><w:fldChar w:fldCharType=\"{kind}\"/></w:r>");
    let complex = |text: &str, after: &str| {
        let (begin, separate, end) = (mark("begin"), mark("separate"), mark("end"));
        line(&format!(
            "{}{begin}{separate}{text}{end}{after}",
            run("Page ")
        ))
    };
    let simple = |text: &str, after: &str| line(&format!("{}{}{after}", run("Page "), field(text)));
    assert_eq!(honest(&simple(&run("7"), ""), &simple("", &run("7"))), 0);
    assert_eq!(honest(&complex(&run("7"), ""), &complex("", &run("7"))), 0);
}

#[test]
fn fewer_paragraphs_keep_a_comment() {
    let start = "<w:commentRangeStart w:id=\"4\"/>";
    let end = "<w:commentRangeEnd w:id=\"4\"/>";
    let reference = "<w:r><w:commentReference w:id=\"4\"/></w:r>";
    let open = "<w:bookmarkStart w:id=\"9\" w:name=\"b\"/>";
    let close = "<w:bookmarkEnd w:id=\"9\"/>";
    let t = |text: &str| format!("<w:r><w:t>{text}</w:t></w:r>");
    let p = |inner: String| format!("<w:p><w:pPr><w:jc w:val=\"left\"/></w:pPr>{inner}</w:p>");
    let kept = p(t("A"));
    // A comment and a bookmark that span both deleted paragraphs.
    let first = p(format!("{open}{start}{}", t("B")));
    let last = p(format!("{}{end}{reference}{close}", t("C")));
    // A comment that begins in the paragraph that stays.
    let begun = p(format!("{start}{}", t("A")));
    let ended = p(format!("{}{end}{reference}", t("C")));
    for (body, expected) in [
        (
            format!("{kept}{first}{last}"),
            p(t("A") + reference) + open + close,
        ),
        (
            format!("{first}{last}{kept}"),
            format!("{open}{close}{}", p(reference.to_owned() + &t("A"))),
        ),
        (
            format!("{begun}{}{ended}", p(t("B"))),
            p(format!("{start}{}{end}{reference}", t("A"))),
        ),
    ] {
        let xml = part(&set(&word(&body), "p=1-3", "A"), "word/document.xml");
        assert!(
            xml.contains(&format!("<w:body>{expected}</w:body>")),
            "{xml}"
        );
    }
}

#[test]
fn an_added_section_break_has_no_undo() {
    let p = |text: &str, inner: &str| format!("<w:p>{inner}<w:r><w:t>{text}</w:t></w:r></w:p>");
    let before = word(&format!("{}{}", p("first", ""), p("last", "")));
    let section = "<w:pPr><w:sectPr/></w:pPr>";
    let after = word(&format!(
        "{}{}{}{}",
        p("first", ""),
        p("plain", ""),
        p("break", section),
        p("last", "")
    ));
    let undo: Vec<_> = compare(docx(), &before, &after)
        .unwrap()
        .into_iter()
        .map(|d| (d.after, d.revert.is_some()))
        .collect();
    assert_eq!(
        undo,
        [
            (Some("plain".to_owned()), true),
            (Some("break".to_owned()), false)
        ]
    );
}

#[test]
fn a_slide_listed_repeatedly_counts_once() {
    let deck = slides(2);
    let name = "ppt/presentation.xml";
    let list = part(&deck, name);
    let start = list.find("<p:sldId ").unwrap();
    let end = start + list[start..].find("/>").unwrap() + 2;
    let mut repeated = list.clone();
    repeated.insert_str(end, &list[start..end].repeat(2000));
    let damaged = with(&deck, &[(name, &repeated)]);
    let model = open(Path::new("a.pptx"), &damaged).unwrap().model;
    assert_eq!(model["slides"].as_array().unwrap().len(), 2);
}

#[test]
fn slides_that_share_an_id_all_show() {
    let deck = slides(3);
    let name = "ppt/presentation.xml";
    let list = part(&deck, name).replace("<p:sldId id=\"257\"", "<p:sldId id=\"256\"");
    let shared = with(&deck, &[(name, &list)]);
    let path = Path::new("a.pptx");
    let titles = |bytes: &[u8]| {
        let text = read(path, bytes, None, 100_000).unwrap().text;
        ["] 0", "] 1", "] 2"].map(|title| text.contains(title))
    };
    assert_eq!(titles(&shared), [true, true, true]);
    let gone = change(json!({"at": "slide=2", "delete": true}));
    let left = edit(path, &shared, &[gone]).unwrap();
    assert_eq!(titles(&left), [true, false, true]);
}
