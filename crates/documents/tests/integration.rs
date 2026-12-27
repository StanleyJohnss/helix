//! Regressions for edits and reverts that must not lose or damage content.
use helix_documents::{Change, cells, compare, create, edit, open, read};
use serde_json::json;
use std::{
    io::{Cursor, Read, Write},
    path::Path,
};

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
    let path = Path::new("a.docx");
    let bytes = create(path, &json!("# Draft"), &no_images).unwrap();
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
    check_attached_parts(path, &before, body, anchor);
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

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn rels(list: &[(&str, &str, &str)]) -> String {
    let inner: String = list
        .iter()
        .map(|(id, kind, target)| {
            format!("<Relationship Id=\"{id}\" Type=\"{REL}/{kind}\" Target=\"{target}\"/>")
        })
        .collect();
    format!("<Relationships xmlns=\"x\">{inner}</Relationships>")
}

#[test]
fn editing_a_merged_heading_and_undoing_it_preserves_attached_content() {
    let path = Path::new("budget.xlsx");
    let content = json!({"sheets":[{"name":"Budget","rows":[["Draft"],["Rent",100],["Food",50]]}]});
    let bytes = create(path, &content, &no_images).unwrap();
    let body = "xl/worksheets/sheet1.xml";
    let sheet = part(&bytes, body)
        .replace("<worksheet ", &format!(r#"<worksheet xmlns:r="{REL}" "#))
        .replace("</worksheet>", r#"<mergeCells count="1"><mergeCell ref="A1:C1"/></mergeCells><drawing r:id="rId1"/></worksheet>"#);
    let drawing = "<xdr:wsDr xmlns:xdr=\"x\" xmlns:a=\"a\" xmlns:c=\"c\" xmlns:r=\"r\"><xdr:twoCellAnchor><xdr:from><xdr:col>7</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>12700</xdr:rowOff></xdr:from><xdr:to><xdr:col>9</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>5</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:graphicFrame><a:graphic><a:graphicData><c:chart r:id=\"rId1\"/></a:graphicData></a:graphic></xdr:graphicFrame></xdr:twoCellAnchor></xdr:wsDr>";
    let chart = "<c:chartSpace xmlns:c=\"c\" xmlns:a=\"a\"><c:chart><c:title><c:tx><c:rich><a:p><a:r><a:t>Costs</a:t></a:r></a:p></c:rich></c:tx></c:title><c:plotArea><c:barChart><c:barDir val=\"bar\"/><c:ser><c:tx><c:v>Cost</c:v></c:tx><c:cat><c:strRef><c:f>Budget!$A$2:$A$3</c:f></c:strRef></c:cat><c:val><c:numRef><c:f>Budget!$B$2:$B$3</c:f><c:numCache><c:pt idx=\"0\"><c:v>1</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>";
    let comments = format!(
        r#"<comments xmlns="{MAIN}"><authors><author>Reviewer</author></authors><commentList><comment ref="A1" authorId="0"><text><t>Check totals</t></text></comment></commentList></comments>"#
    );
    let sheet_links = rels(&[
        ("rId1", "drawing", "../drawings/drawing1.xml"),
        ("rId2", "comments", "../comments1.xml"),
    ]);
    let chart_links = rels(&[("rId1", "chart", "../charts/chart1.xml")]);
    let attachments = [
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_links.as_str()),
        ("xl/comments1.xml", comments.as_str()),
        ("xl/drawings/drawing1.xml", drawing),
        ("xl/drawings/_rels/drawing1.xml.rels", chart_links.as_str()),
        ("xl/charts/chart1.xml", chart),
    ];
    let mut parts = attachments.to_vec();
    parts.push((body, &sheet));
    let before = with(&bytes, &parts);
    let original = open(path, &before).unwrap().model;
    let charts = &original["sheets"][0]["charts"];
    assert_eq!(charts.as_array().unwrap().len(), 1);
    let after = edit(
        path,
        &before,
        &[change(json!({"at":"cells=Budget!A1","value":"Updated"}))],
    )
    .unwrap();
    let restored = reverted(path, &before, &after);
    for (bytes, heading) in [(&after, "Updated"), (&restored, "Draft")] {
        let model = open(path, bytes).unwrap().model;
        let sheet = &model["sheets"][0];
        assert_eq!(sheet["cells"]["A1"]["text"], heading);
        assert_eq!(sheet["merges"], json!(["A1:C1"]));
        assert_eq!(&sheet["charts"], charts);
        assert_eq!(part(bytes, "xl/styles.xml"), part(&before, "xl/styles.xml"));
        for (name, data) in attachments {
            assert_eq!(part(bytes, name), data, "{name}");
        }
    }
    assert!(compare(path, &before, &restored).unwrap().is_empty());
}

#[test]
fn text_dates_and_serials_use_the_same_calendar_after_editing() {
    let path = Path::new("a.xlsx");
    let bytes = create(
        path,
        &json!({"sheets":[{"rows":[["'1904-01-02"]]}]}),
        &no_images,
    )
    .unwrap();
    for (date1904, jan_2_1904, day_sixty, last) in [
        (false, 1463, "1900-02-29", 2_958_465),
        (true, 1, "1904-03-01", 2_957_003),
    ] {
        let workbook = part(&bytes, "xl/workbook.xml").replace(
            "<bookViews>",
            &format!(r#"<workbookPr date1904="{date1904}"/><bookViews>"#),
        );
        let bytes = with(&bytes, &[("xl/workbook.xml", &workbook)]);
        let cases = [
            ("=DATE(1904,1,2)", json!(jan_2_1904)),
            ("=--A1", json!(jan_2_1904)),
            ("=SUM(\"1904-01-02\")", json!(jan_2_1904)),
            ("=COUNTIF(A1:A1,DATE(1904,1,2))", json!(1)),
            ("=TEXT(60,\"yyyy-mm-dd\")", json!(day_sixty)),
            ("=DATE(9999,12,31)", json!(last)),
            ("=YEAR(DATE(9999,12,31)+1)", json!("#NUM!")),
            ("=DATE(9999,12,32)", json!("#NUM!")),
            ("=DATE(10000,0,1)", json!("#NUM!")),
        ];
        let formulas: Vec<_> = cases.iter().map(|(f, _)| json!([f])).collect();
        let insert = change(json!({"at":"cells=B1","values":formulas}));
        let out = edit(path, &bytes, &[insert]).unwrap();
        let shown = cells(path, &out, "Sheet1", 1, cases.len()).unwrap();
        for (i, (formula, expected)) in cases.iter().enumerate() {
            assert_eq!(
                &shown["cells"][format!("B{}", i + 1)]["v"],
                expected,
                "{formula}, date1904={date1904}"
            );
        }
    }
}

#[test]
fn breaking_a_cross_sheet_cycle_refreshes_its_dependents() {
    let path = Path::new("a.xlsx");
    let bytes = create(
        path,
        &json!({"sheets":[
            {"name":"План","rows":[[3, "=Итого!A1*2", "=IF(FALSE,A1,9)"]]},
            {"name":"Итого","rows":[["=План!A1+1", "=SUM(A1:A2)"],[8]]}
        ]}),
        &no_images,
    )
    .unwrap();
    let looped = edit(
        path,
        &bytes,
        &[change(json!({"at":"cells=План!A1","formula":"=Итого!A1"}))],
    )
    .unwrap();
    let shown = open(path, &looped).unwrap().model;
    for sheet in shown["sheets"].as_array().unwrap() {
        for at in ["A1", "B1"] {
            assert_eq!(sheet["cells"][at]["stale"], true);
            assert!(sheet["cells"][at]["v"].is_null());
        }
    }
    assert_eq!(shown["sheets"][0]["cells"]["C1"]["v"], 9);
    let repaired = edit(
        path,
        &looped,
        &[change(json!({"at":"cells=План!A1","value":6}))],
    )
    .unwrap();
    let shown = open(path, &repaired).unwrap().model;
    assert_eq!(shown["sheets"][0]["cells"]["B1"]["v"], 14);
    assert_eq!(shown["sheets"][1]["cells"]["B1"]["v"], 15);
}

#[test]
fn csv_round_trip_keeps_quoting_and_line_endings() {
    let path = Path::new("Spend.csv");
    let content = json!({"sheets":[{"rows":[["item","cost"],["rent",1200],["food, drinks",45]]}]});
    let bytes = create(path, &content, &no_images).unwrap();
    let csv = String::from_utf8(bytes).unwrap().replace('\n', "\r\n");
    assert_eq!(csv, "item,cost\r\nrent,1200\r\n\"food, drinks\",45\r\n");
    let before = csv.as_bytes();
    let out = edit(
        path,
        before,
        &[change(json!({"at":"cells=Spend!B2", "value":1300}))],
    )
    .unwrap();
    assert_eq!(out, csv.replace("1200", "1300").as_bytes());
    let shown = open(path, &out).unwrap().model;
    assert_eq!(shown["sheets"][0]["cells"]["B2"]["v"], 1300);
    assert_eq!(reverted(path, before, &out), before);
}

fn changed(bytes: &[u8], changes: serde_json::Value) -> Vec<u8> {
    let changes: Vec<Change> = serde_json::from_value(changes).unwrap();
    edit(Path::new("a.txt"), bytes, &changes).unwrap()
}

#[test]
fn text_edits_keep_encoding_line_ends_and_the_missing_final_newline() {
    let second = json!([{"at":"line=2","text":"дом"}]);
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
    let emoji =
        serde_json::from_value::<Vec<Change>>(json!([{"at":"line=1","text":"🙂"}])).unwrap();
    assert!(edit(Path::new("a.txt"), &cp1251("привет"), &emoji).is_err());
}
