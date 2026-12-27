//! From an in-memory Office package to the complete viewer model.
use crate::{create, open};
use anyhow::Result;
use serde_json::json;
use std::{hint::black_box, path::Path};

#[path = "harness.rs"]
pub(super) mod harness;

#[test]
#[ignore = "run with scripts/bench.sh"]
fn office() -> Result<()> {
    let no_images = |_: &str| -> Result<Vec<u8>> { unreachable!() };
    let document = Path::new("report.docx");
    let text: String = (1..=1024)
        .map(|i| format!("Order **{i}** arrived in [Berlin](https://example.com/{i}).\n\n"))
        .collect();
    let docx = create(document, &text.into(), &no_images)?;
    let word = || open(document, black_box(&docx));
    assert_eq!(word()?.model["blocks"].as_array().unwrap().len(), 1024);
    harness::measure("documents.word.1024_paragraphs", 1, word)?;

    let deck = Path::new("review.pptx");
    let slides: Vec<_> = (1..=64)
        .map(|i| {
            json!({
                "title":format!("Week {i}"),
                "body":"- Orders **increased**\n- Fewer delays\n- No returns",
                "notes":format!("Check the totals for week {i}.")
            })
        })
        .collect();
    let pptx = create(deck, &json!({"slides":slides}), &no_images)?;
    let presentation = || open(deck, black_box(&pptx));
    assert_eq!(presentation()?.model["slides"][63]["title"], "Week 64");
    harness::measure("documents.slides.64_slides", 1, presentation)
}
