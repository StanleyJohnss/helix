//! Per-run token costs travel with the same incremental updates as usage.
use crate::*;

/// Standard API USD per million uncached input, cached input and output tokens.
/// https://developers.openai.com/api/docs/pricing (December 2026) and each
/// model's reference. This comparison excludes tool and cache-write premiums.
/// ChatGPT does not report the subscription's dollar cost in the token ledger.
fn rates(model: &str) -> Option<(f64, f64, f64)> {
    match model {
        "gpt-6.3-astra" | "gpt-6.2-astra" => Some((8.0, 0.40, 40.0)),
        "gpt-6.2-sol" | "gpt-6.1-sol" => Some((2.0, 0.10, 10.0)),
        "gpt-6.1-terra" => Some((1.0, 0.05, 5.0)),
        "gpt-6-astra" => Some((10.0, 1.0, 50.0)),
        "gpt-6-sol" => Some((2.0, 0.20, 10.0)),
        "gpt-6-luna" => Some((0.10, 0.01, 0.50)),
        _ => None,
    }
}

pub fn measure(db: &Connection, runs: &mut [Value]) -> Result<()> {
    // Reuse the per-run scan for the inspector. Above 272k input tokens the
    // entire request costs 2x for input and cache reads, 1.5x for output.
    let mut metrics = db.prepare_cached(
        "SELECT coalesce(sum(attempts),0),coalesce(sum(duration_ms),0),
        (SELECT input FROM requests WHERE run=?1 AND kind='model' AND status='completed' AND attempts=1 AND input IS NOT NULL ORDER BY rowid DESC LIMIT 1),
        count(cached),total(input-cached) FILTER (WHERE input>272000),
        total(cached) FILTER (WHERE input>272000),total(output) FILTER (WHERE input>272000)
        FROM requests WHERE run=?1",
    )?;
    for run in runs {
        let mut rows = metrics.query([s(&run["id"])])?;
        let row = rows.next()?.context("Missing usage aggregate")?;
        let prices = rates(s(&run["model"]));
        let usage = &mut run["usage"];
        usage["requests"] = json!(row.get::<_, i64>(0)?);
        usage["duration_ms"] = json!(row.get::<_, i64>(1)?);
        usage["last_input"] = json!(row.get::<_, Option<i64>>(2)?);

        let run_input = usage["input"].as_u64().unwrap_or_default();
        let run_cached = usage["cached"].as_u64().unwrap_or_default();
        let run_output = usage["output"].as_u64().unwrap_or_default();
        let known = row.get::<_, i64>(3)? > 0;
        usage["cache_reported"] = json!(known);
        // Missing usage, unpriced models and pre-ledger runs have no estimate.
        if let Some((read, hit, generate)) = prices
            && known
            && usage["missing"] == 0
            && run_cached <= run_input
        {
            let cost = ((run_input - run_cached) as f64 + row.get::<_, f64>(4)?) * read
                + (run_cached as f64 + row.get::<_, f64>(5)?) * hit
                + (run_output as f64 + 0.5 * row.get::<_, f64>(6)?) * generate;
            usage["estimated_cost_usd"] = json!(cost / 1_000_000.0);
        }
    }
    Ok(())
}
