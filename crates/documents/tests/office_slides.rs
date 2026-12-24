use helix_documents::{Change, compare, create, edit, open, read, search};
use std::{
    io::{Cursor, Read},
    path::Path,
};

fn path() -> &'static Path {
    Path::new("a.pptx")
}

/// A 2x1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52, 0, 0, 0,
    2, 0, 0, 0, 1, 8, 2, 0, 0, 0, 0x7b, 0x40, 0xe8, 0xdd, 0, 0, 0, 15, 0x49, 0x44, 0x41, 0x54,
    0x78, 0xda, 0x63, 0xf8, 0xcf, 0xc0, 0xf0, 0x9f, 0x81, 0x01, 0, 0x0b, 0x02, 0x01, 0xff, 0x45,
    0x66, 0x1d, 0x6e, 0, 0, 0, 0, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

fn images(_: &str) -> anyhow::Result<Vec<u8>> {
    Ok(PNG.to_vec())
}

fn change(json: serde_json::Value) -> Change {
    serde_json::from_value(json).unwrap()
}

fn sample() -> Vec<u8> {
    let content = serde_json::json!({"slides": [
        {"title": "Annual review", "body": "Prepared for the board", "notes": "Open warmly"},
        {"title": "Highlights", "body": "- Revenue **up** strongly, see [report](https://example.com)\n- Costs flat\n  - Rent fell\n1. first step\n2. second step", "notes": "Pause here"},
        {"title": "Numbers", "table": [["Region", "Total"], ["North", 5], ["South", 7]]},
        {"title": "Picture", "body": "- A chart of growth", "image": "x.png"},
    ]});
    create(path(), &content, &images).unwrap()
}

fn text(bytes: &[u8]) -> String {
    read(path(), bytes, None, 100_000).unwrap().text
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = String::new();
    zip.by_name(name).unwrap().read_to_string(&mut out).unwrap();
    out
}

#[test]
fn creates_and_reads() {
    let bytes = sample();
    let read = text(&bytes);
    for line in [
        "[slide=1] Annual review",
        "[slide=1] Notes: Open warmly",
        "[slide=2&shape=3] Revenue up strongly, see report\nCosts flat\nRent fell",
        "Region | Total\nNorth | 5",
    ] {
        assert!(read.contains(line), "{line}\n{read}");
    }
    let opened = open(path(), &bytes).unwrap();
    let model = opened.model;
    assert_eq!(model["w"], 960.0);
    let slide = &model["slides"][1];
    assert_eq!(slide["title"], "Highlights");
    let shapes = slide["shapes"].as_array().unwrap();
    assert_eq!(shapes[0]["inherited"], true);
    let title = &shapes[1];
    // Position and style come from the layout and master.
    assert_eq!(title["x"], 66.0);
    assert_eq!(title["paragraphs"][0]["runs"][0]["size"], 32.0);
    let body = &shapes[2]["paragraphs"];
    assert_eq!(body[0]["marker"], "•");
    assert_eq!(body[0]["runs"][1]["b"], true);
    assert_eq!(body[2]["level"], 1);
    assert_eq!(body[4]["marker"], "2.");
    assert_eq!(model["slides"][2]["shapes"][2]["type"], "table");
    assert_eq!(model["slides"][3]["shapes"][3]["type"], "image");
    assert_eq!(opened.media.len(), 1);
    assert_eq!(
        search(path(), &bytes, "rent", 5).unwrap()[0].at,
        "slide=2&shape=3"
    );
}

#[test]
fn changing_a_word_keeps_the_rest() {
    let bytes = sample();
    let new = "Revenue up sharply, see report\nCosts flat\nRent fell\nfirst step\nsecond step";
    let edited = edit(
        path(),
        &bytes,
        &[change(
            serde_json::json!({"at": "slide=2&shape=3", "text": new}),
        )],
    )
    .unwrap();
    let model = open(path(), &edited).unwrap().model;
    let runs = model["slides"][1]["shapes"][2]["paragraphs"][0]["runs"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        runs.iter().any(|r| r["t"] == "up" && r["b"] == true),
        "{runs:?}"
    );
    assert!(
        runs.iter().any(|r| r["link"] == "https://example.com"),
        "{runs:?}"
    );
    assert!(text(&edited).contains("sharply"));
    for name in ["ppt/slides/slide1.xml", "ppt/slideMasters/slideMaster1.xml"] {
        assert_eq!(part(&bytes, name), part(&edited, name));
    }
}

#[test]
fn edits_and_reverts() {
    let old = sample();
    let new = edit(
        path(),
        &old,
        &[
            change(serde_json::json!({"at": "slide=2&shape=3", "text": "Only line"})),
            change(serde_json::json!({"find": "North", "replace": "West"})),
            change(serde_json::json!({"at": "slide=4&shape=3", "insert": "after", "text": "- **more**"})),
            change(serde_json::json!({"at": "slide=4", "insert": "after", "text": "# Next\n- do it"})),
            change(serde_json::json!({"at": "slide=1", "delete": true})),
        ],
    )
    .unwrap();
    let read = text(&new);
    for line in [
        "[slide=1] Highlights",
        "Only line",
        "West | 5",
        "[slide=4] Next",
        "do it",
        "more",
    ] {
        assert!(read.contains(line), "{line}\n{read}");
    }
    assert!(!read.contains("Annual review"));
    let differences = compare(path(), &old, &new).unwrap();
    let reverts: Vec<_> = differences
        .iter()
        .filter_map(|d| d.revert.clone())
        .collect();
    assert_eq!(reverts.len(), 3, "{differences:#?}");
    let back = edit(path(), &new, &reverts).unwrap();
    let back = text(&back);
    assert!(
        back.contains(
            "Revenue up strongly, see report\nCosts flat\nRent fell\nfirst step\nsecond step"
        ),
        "{back}"
    );
    assert!(
        back.contains("- A chart of growth") || back.contains("] A chart of growth\n"),
        "{back}"
    );
    assert!(!back.contains("Next"), "{back}");
    for bad in [
        serde_json::json!({"at": "slide=9", "delete": true}),
        serde_json::json!({"at": "slide=1&shape=99", "text": "x"}),
        serde_json::json!({"at": "slide=3&shape=3", "text": "x"}),
    ] {
        assert!(edit(path(), &old, &[change(bad.clone())]).is_err(), "{bad}");
    }
}

#[test]
fn writes_samples_for_outside_checks() {
    let Some(dir) = std::env::var_os("HELIX_OFFICE_SAMPLES") else {
        return;
    };
    let dir = Path::new(&dir);
    std::fs::write(dir.join("deck.pptx"), sample()).unwrap();
    let edited = edit(
        path(),
        &sample(),
        &[
            change(serde_json::json!({"at": "slide=1", "insert": "before", "text": "# Inserted\n- point"})),
            change(serde_json::json!({"at": "slide=4", "delete": true})),
        ],
    )
    .unwrap();
    std::fs::write(dir.join("edited.pptx"), edited).unwrap();
}
