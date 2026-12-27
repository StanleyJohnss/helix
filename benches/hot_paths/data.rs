//! Scan identical indexed files. Force a fresh SQL result for every iteration.
use crate::{Request, Studio};
use anyhow::Result;
use std::hint::black_box;
use tokio_util::sync::CancellationToken;

#[path = "harness.rs"]
mod harness;
#[path = "../../crates/data/examples/support/orders.rs"]
mod orders;

#[test]
#[ignore = "run with scripts/bench.sh"]
fn orders() -> Result<()> {
    const ROWS: usize = 100_000;
    let dir = tempfile::tempdir()?;
    let csv = dir.path().join("orders.csv");
    let parquet = dir.path().join("orders.parquet");
    orders::csv(&csv, ROWS, false)?;
    orders::parquet(&parquet, ROWS)?;
    let studio = Studio::default();
    let cancel = CancellationToken::new();
    for (format, path) in [("csv", csv), ("parquet", parquet)] {
        let profile = || {
            studio.page(
                black_box(&path),
                Request {
                    limit: Some(0),
                    profile: Some(2),
                    ..Default::default()
                },
                &cancel,
            )
        };
        let page = profile()?;
        assert_eq!(page.schema.total, ROWS);
        let amount = page.profile.unwrap();
        assert_eq!(amount.distinct, 1000);
        assert_eq!(amount.median.as_deref(), Some("499.5"));
        assert_eq!(amount.bins.iter().sum::<usize>(), ROWS);
        harness::measure(&format!("data.profile_{format}.{ROWS}_rows"), 1, profile)?;

        let aggregate = || {
            studio.page(
                black_box(&path),
                Request {
                    sql: Some(
                        "SELECT city, SUM(amount) FROM data GROUP BY city ORDER BY city".into(),
                    ),
                    refresh: true,
                    ..Default::default()
                },
                &cancel,
            )
        };
        let totals = aggregate()?;
        assert_eq!(totals.rows.len(), 4);
        assert_eq!(totals.rows[0][0].as_deref(), Some("Berlin"));
        assert_eq!(totals.rows[0][1].as_deref(), Some("12475000"));
        assert_ne!(totals.revision, aggregate()?.revision);
        harness::measure(&format!("data.sql_{format}.{ROWS}_rows"), 1, aggregate)?;
    }
    Ok(())
}
