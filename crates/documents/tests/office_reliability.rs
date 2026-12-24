//! Regressions for edits and reverts that must not lose or damage content.
use helix_documents::{Change, compare, create, edit, read, search};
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
        if parts.iter().all(|p| p.0 != file.name()) {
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
    let line = |t: &str| format!("<w:p><w:r><w:t>{t}</w:t></w:r></w:p>");
    let table = format!("<w:tbl><w:tr>{cell}</w:tr></w:tbl>");
    let before = word(&format!("{}{table}{}", line("one"), line("two")));
    let after = word(&format!("{}{}", line("one"), line("two")));
    assert_eq!(text(&reverted(docx(), &before, &after)), text(&before));
}
