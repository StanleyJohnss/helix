//! Separate parsing from evaluation of a pre-parsed expression.
use super::{
    book::Val,
    csv,
    eval::{Engine, V},
    formula,
};
use anyhow::Result;
use std::{hint::black_box, path::Path};

#[path = "harness.rs"]
mod harness;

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
