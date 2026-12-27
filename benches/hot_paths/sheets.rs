//! Separate parsing from evaluation of a pre-parsed expression.
use super::{
    book::Val,
    csv,
    eval::{Engine, V},
    formula,
};
use crate::benchmarks::harness;
use anyhow::Result;
use std::{hint::black_box, path::Path};

#[test]
#[ignore = "run with scripts/bench.sh"]
fn weighted_average() -> Result<()> {
    let text = "IFERROR(ROUND(SUMPRODUCT(A1:A1024,B1:B1024)/SUM(B1:B1024),2),0)";
    let parse = || formula::parse(black_box(text)).unwrap();
    let node = parse();
    let rows: String = (1..=1024).map(|row| format!("{row},2\n")).collect();
    let book = csv::load(Path::new("Sales.csv"), rows.as_bytes())?;
    let setup = || Ok(Engine::new(&book, Default::default()));
    let evaluate = |engine: &mut Engine| {
        let cx = engine.context((0, 1, 3), (0, 0));
        Ok(engine.eval(black_box(&node), cx).unwrap())
    };
    assert!(matches!(evaluate(&mut setup()?)?, V::Val(Val::Num(512.5))));
    harness::measure("sheets.parse.weighted_average", 1024, || Ok(parse()))?;
    harness::with_setup("sheets.evaluate.1024_rows", 16, setup, evaluate)
}

#[test]
#[ignore = "run with scripts/bench.sh"]
fn price_change() -> Result<()> {
    use crate::{Change, cells, create, edit};
    use serde_json::json;
    use std::collections::HashSet;

    // A single price changes every invoice line and the grand total.
    let path = Path::new("invoices.xlsx");
    let mut rows = vec![json!([2, "Quantity", "Total"])];
    rows.extend((2..=10_001).map(|i| json!([null, i - 1, format!("=$A$1*B{i}")])));
    rows.push(json!([null, "Grand total", "=SUM(C2:C10001)"]));
    let content = json!({"sheets":[{"name":"Orders", "rows": rows}]});
    let bytes = create(path, &content, &|_| unreachable!())?;

    let mut book = super::load(path, &bytes)?;
    book.sheets[0].cells.get_mut(&(1, 1)).unwrap().val = Val::Num(3.0);
    let changed = HashSet::from([(0, 1, 1)]);
    let mut recalc = || Ok(super::recalc::run(black_box(&mut book), &changed));
    assert_eq!(recalc()?.len(), 10_001);
    harness::measure("sheets.xlsx_recalc.10001_formulas", 1, recalc)?;
    assert_eq!(
        book.sheets[0].cells[&(10_002, 3)].val,
        Val::Num(150_015_000.0)
    );

    let change = [Change {
        at: Some("cells=Orders!A1".into()),
        value: Some(json!(3)),
        ..Default::default()
    }];
    let update = || edit(path, black_box(&bytes), &change);
    let total = cells(path, &update()?, "Orders", 10_002, 10_002)?;
    assert_eq!(total["cells"]["C10002"]["v"], 150_015_000);
    harness::measure("sheets.xlsx_edit.10001_formulas", 1, update)
}
