//! Compare the editor's original CSV window reader and Data Studio in separate
//! processes on the same synthetic data. See crates/data/README.md.
use anyhow::{Context, Result, bail, ensure};
use helix_data::{Request, Sort, Studio};
use helix_documents::Windows;
use serde_json::{Value, json};
use std::{fs, path::Path, time::Instant};
use tokio_util::sync::CancellationToken;

const LIMIT: usize = 128;

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1_000.
}

fn timings(mut read: impl FnMut(usize) -> Result<()>, count: usize) -> Result<Value> {
    let mut samples = Vec::new();
    for i in 0..101 {
        let start = Instant::now();
        read((i * 73_939) % (count - LIMIT + 1))?;
        samples.push(ms(start));
    }
    samples.sort_by(f64::total_cmp);
    Ok(json!({"median_ms":samples[50],"p95_ms":samples[95],"max_ms":samples[100]}))
}

fn editor(path: &Path, count: usize) -> Result<Value> {
    let start = Instant::now();
    let mut book = Windows::open(path, fs::read(path)?)?;
    let mut read = |offset: usize| -> Result<()> {
        // The editing grid includes the header and counts from one.
        let first = offset + 2;
        let page = book.rows("", first, first + LIMIT - 1)?;
        ensure!(page["cells"][format!("A{first}")]["text"] == offset.to_string());
        Ok(())
    };
    read(0)?;
    let first = ms(start);
    Ok(json!({"first_ms":first,"windows":timings(read,count)?}))
}

fn data(path: &Path, count: usize, queries: bool) -> Result<Value> {
    let studio = Studio::default();
    let cancel = CancellationToken::new();
    let load = |request| -> Result<_> {
        let page = studio.page(path, request, &cancel)?;
        // Match the service boundary. Windows::rows already returns a Value.
        std::hint::black_box(serde_json::to_value(&page)?);
        Ok(page)
    };
    let mut request = Request {
        limit: Some(LIMIT),
        preview: true,
        ..Request::default()
    };
    let start = Instant::now();
    let first = load(request.clone())?;
    let first_ms = ms(start);
    ensure!(first.rows.len() == LIMIT && first.rows[0][0].as_deref() == Some("0"));
    request.preview = false;
    let complete = load(request.clone())?;
    let indexed_ms = ms(start);
    ensure!(
        complete.schema.total == count,
        "Unexpected row count {}",
        complete.schema.total
    );
    let mut result =
        json!({"first_ms":first_ms,"indexed_ms":indexed_ms,"warnings":complete.schema.warnings});
    let read = |offset| -> Result<()> {
        let page = load(Request {
            offset,
            ..request.clone()
        })?;
        ensure!(page.rows.len() == LIMIT && page.rows[0][0].as_ref() == Some(&offset.to_string()));
        Ok(())
    };
    result["windows"] = timings(read, count)?;
    if !queries {
        return Ok(result);
    }
    let mut filtered = Request {
        filter: "berlin".into(),
        ..request.clone()
    };
    let start = Instant::now();
    let matches = load(filtered.clone())?;
    result["filter_ms"] = json!(ms(start));
    ensure!(matches.schema.total == count / 4 && matches.rows[0][1].as_deref() == Some("Berlin"));
    result["filtered_windows"] = timings(
        |offset| {
            let page = load(Request {
                offset,
                ..filtered.clone()
            })?;
            ensure!(page.rows[0][0].as_ref() == Some(&(offset * 4 + 1).to_string()));
            Ok(())
        },
        matches.schema.total,
    )?;
    filtered.sort = vec![
        Sort {
            column: 2,
            descending: true,
        },
        Sort {
            column: 0,
            descending: false,
        },
    ];
    let start = Instant::now();
    let sorted = load(filtered.clone())?;
    result["sort_filtered_ms"] = json!(ms(start));
    ensure!(sorted.rows[0][0].as_deref() == Some("997"));
    result["sorted_windows"] = timings(
        |offset| {
            let page = load(Request {
                offset,
                ..filtered.clone()
            })?;
            ensure!(page.rows.len() == LIMIT);
            Ok(())
        },
        sorted.schema.total,
    )?;
    let start = Instant::now();
    let profile = load(Request {
        profile: Some(2),
        ..request.clone()
    })?
    .profile
    .context("Missing profile")?;
    result["profile_ms"] = json!(ms(start));
    ensure!(profile.distinct == 1_000 && profile.median.as_deref() == Some("499.5"));
    let start = Instant::now();
    let sql = load(Request {
        sql: Some("SELECT SUM(amount) FROM data".into()),
        ..request
    })?;
    result["sql_ms"] = json!(ms(start));
    ensure!(sql.rows[0][0].as_ref() == Some(&(count * 999 / 2).to_string()));
    Ok(result)
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let mode = args.next().context("Choose editor, data or queries.")?;
    let path = args.next().context("Choose a generated fixture.")?;
    let count: usize = args.next().context("Enter the number of rows.")?.parse()?;
    ensure!(count >= LIMIT && count.is_multiple_of(1000));
    let path = Path::new(&path);
    let measurements = match mode.as_str() {
        "editor" => editor(path, count)?,
        "data" | "queries" => data(path, count, mode == "queries")?,
        _ => bail!("Choose editor, data or queries."),
    };
    println!(
        "{}",
        json!({"mode":mode,"rows":count,"measurements":measurements})
    );
    Ok(())
}
