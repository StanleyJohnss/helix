//! Token usage for the whole chat, including child agents and auxiliary calls.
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

pub fn summarize(db: &Connection, runs: &mut [Value]) -> Result<Value> {
    // Reuse the per-run scan for the inspector. Above 272k input tokens the
    // entire request costs 2x for input and cache reads, 1.5x for output.
    let mut metrics = db.prepare_cached(
        "SELECT coalesce(sum(attempts),0),coalesce(sum(duration_ms),0),
        (SELECT input FROM requests WHERE run=?1 AND kind='model' AND input IS NOT NULL ORDER BY rowid DESC LIMIT 1),
        count(cached),total(input-cached) FILTER (WHERE input>272000),
        total(cached) FILTER (WHERE input>272000),total(output) FILTER (WHERE input>272000)
        FROM requests WHERE run=?1",
    )?;
    let (mut input, mut cached, mut output, mut missing) = (0, 0, 0, 0);
    let mut reported_cache = false;
    let mut cost = Some(0.0);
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
        input += run_input;
        cached += run_cached;
        output += run_output;
        missing += usage["missing"].as_u64().unwrap_or_default();
        let known = row.get::<_, i64>(3)? > 0;
        reported_cache |= known;
        if run_input > 0 || run_output > 0 {
            // A legacy run without a request ledger cannot be priced.
            if let (Some(total), Some((read, hit, generate))) = (&mut cost, prices)
                && known
                && run_cached <= run_input
            {
                *total += ((run_input - run_cached) as f64 + row.get::<_, f64>(4)?) * read
                    + (run_cached as f64 + row.get::<_, f64>(5)?) * hit
                    + (run_output as f64 + 0.5 * row.get::<_, f64>(6)?) * generate;
            } else {
                cost = None;
            }
        }
    }
    if !reported_cache && input == 0 && output == 0 && missing == 0 {
        return Ok(Value::Null);
    }
    let complete = missing == 0 && reported_cache && cached <= input;
    Ok(json!({
        "input_tokens":input, "cached_tokens":reported_cache.then_some(cached),
        "output_tokens":output, "missing":missing,
        "cache_share":(complete && input>0).then(|| cached as f64 / input as f64),
        "estimated_cost_usd":cost.filter(|_| complete).map(|total| total / 1_000_000.0)
    }))
}
