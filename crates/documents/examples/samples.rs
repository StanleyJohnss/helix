//! Writes a Word file, a workbook and a presentation for checks and manual tests:
//! cargo run -p helix-documents --example samples -- <folder>
use serde_json::json;
use std::path::Path;

fn main() -> anyhow::Result<()> {
    let folder = std::env::args().nth(1).expect("Usage: samples <folder>");
    let folder = Path::new(&folder);
    std::fs::create_dir_all(folder)?;
    let report = "# Quarterly report\n\nRevenue grew by **18%** to €2.4 million, mostly from renewals. The full numbers are in the workbook.\n\n## What changed\n\n- Renewals closed two weeks earlier\n- Support costs fell by *9%*\n- One large contract moved to the next quarter\n\n| Region | Q3 | Q4 |\n| --- | ---: | ---: |\n| Europe | 1.2 | 1.4 |\n| America | 0.8 | 1.0 |\n\n## Next steps\n\n1. Confirm the forecast with finance\n2. Prepare the board deck\n\n> The forecast assumes no change in prices.\n";
    let months = ["January", "February", "March", "April", "May", "June"];
    let mut rows = vec![json!(["Month", "Revenue", "Costs", "Profit"])];
    for (i, month) in months.iter().enumerate() {
        let row = i + 2;
        rows.push(json!([
            month,
            12000 + i * 1450,
            8000 + i * 610,
            format!("=B{row}-C{row}")
        ]));
    }
    rows.push(json!([
        "Total",
        "=SUM(B2:B7)",
        "=SUM(C2:C7)",
        "=SUM(D2:D7)"
    ]));
    for (name, content) in [
        ("report.docx", json!(report)),
        (
            "budget.xlsx",
            json!({"sheets":[{"name":"Budget","rows":rows},{"name":"Notes","rows":[["Rates are net of tax."]]}]}),
        ),
        (
            "deck.pptx",
            json!({"slides":[
            {"title":"Quarterly review","body":"Revenue, costs and the plan for next quarter"},
            {"title":"Results","body":"- Revenue grew by 18%\n- Support costs fell by 9%\n- One contract moved","notes":"Mention the renewals."},
            {"title":"By region","table":[["Region","Q3","Q4"],["Europe","1.2","1.4"],["America","0.8","1.0"]]}]}),
        ),
    ] {
        let path = folder.join(name);
        std::fs::write(
            &path,
            helix_documents::create(&path, &content, &|_| anyhow::bail!("No pictures"))?,
        )?;
    }
    Ok(())
}
