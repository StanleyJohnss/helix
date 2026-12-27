//! Corrupt small, real inputs and exercise Data Studio through its public API.
//! Use scripts/fuzz.sh data to run or replay a case.
mod common;
#[path = "../../../scripts/fuzz.rs"]
mod fuzz;

use anyhow::{Result, ensure};
use fuzz::Rng;
use helix_data::{Page, Request, Studio};
use std::{fs, path::Path, thread, time::Duration};
use tokio_util::sync::CancellationToken;

const ROWS: &str = "id,name\n1,first\n2,second\n3,third\n";

fn check_page(path: &Path, bytes: &[u8], rng: &mut Rng, damaged_parquet: bool) -> Result<()> {
    fs::write(path, bytes)?;
    let studio = Studio::default();
    let cancel = CancellationToken::new();
    let request = Request {
        limit: Some(128),
        header: [None, Some(true), Some(false)][rng.below(3)],
        ..Default::default()
    };
    let first = match studio.page(path, request.clone(), &cancel) {
        Ok(page) => page,
        Err(error) if damaged_parquet && !error.to_string().trim().is_empty() => return Ok(()),
        Err(error) => return Err(error),
    };
    let width = first.schema.columns.len();
    ensure!(width == first.schema.types.len());
    ensure!(first.rows.len() == first.schema.total.min(128));
    ensure!(first.rows.iter().all(|row| row.len() == width));

    // Seeking into a decoded window must preserve values, including nulls.
    let offset = rng.below(first.rows.len() + 3);
    let limit = rng.below(12);
    let request = Request {
        offset,
        limit: Some(limit),
        ..request
    };
    let window = studio.page(path, request, &cancel)?;
    let start = offset.min(first.rows.len());
    let end = (start + limit).min(first.rows.len());
    ensure!(window.rows == first.rows[start..end]);
    Ok(())
}

fn query(studio: &Studio, path: &Path, sql: String, cancel: &CancellationToken) -> Result<Page> {
    let request = Request {
        sql: Some(sql),
        refresh: true,
        ..Default::default()
    };
    studio.page(path, request, cancel)
}

fn check_sql(dir: &Path, rng: &mut Rng) -> Result<()> {
    let path = dir.join("data.csv");
    let studio = Studio::default();
    let cancel = CancellationToken::new();
    let rejected = common::rejected_sql(dir, 1 + rng.below(3));
    let sql = &rejected[rng.below(rejected.len())];
    let error = query(&studio, &path, sql.clone(), &cancel)
        .err()
        .expect(sql);
    ensure!(!error.to_string().trim().is_empty());

    match rng.below(64) {
        0 => {
            // Cancel an aggregate that cannot produce a row before finishing
            // the recursive input. The seed watchdog is independent of SQLite.
            let sql = "WITH RECURSIVE seq(n) AS (SELECT min(id) FROM data
                UNION ALL SELECT n+1 FROM seq WHERE n<1000000000) SELECT max(n) FROM seq";
            let result = thread::scope(|scope| {
                scope.spawn(|| {
                    thread::sleep(Duration::from_millis(1));
                    cancel.cancel();
                });
                query(&studio, &path, sql.into(), &cancel)
            });
            ensure!(
                result
                    .err()
                    .is_some_and(|e| e.to_string() == "Data query cancelled.")
            );
        }
        1..=20 => {
            let depth = 1024 + rng.below(1024);
            let sql = format!(
                "SELECT {}id{} FROM data",
                "abs(".repeat(depth),
                ")".repeat(depth)
            );
            let error = query(&studio, &path, sql, &cancel)
                .err()
                .expect("expression depth");
            ensure!(!error.to_string().is_empty());
        }
        21..=40 => {
            let end = 1 + rng.below(512);
            let sql = format!(
                "WITH RECURSIVE seq(n) AS (SELECT min(id) FROM data
                UNION ALL SELECT n+1 FROM seq WHERE n<{end}) SELECT count(*) FROM seq"
            );
            let page = query(&studio, &path, sql, &cancel)?;
            ensure!(page.rows[0][0] == Some(end.to_string()));
        }
        _ => {
            let limit = i64::MAX - rng.below(512) as i64;
            let offset = rng.below(5);
            let sql = format!("SELECT id FROM data ORDER BY id LIMIT {limit} OFFSET {offset}");
            let page = query(&studio, &path, sql, &cancel)?;
            ensure!(page.rows.len() == 3usize.saturating_sub(offset));
        }
    }
    ensure!(fs::read_to_string(path)? == ROWS);
    ensure!(fs::read_dir(dir)?.count() == 1);
    Ok(())
}

#[test]
#[ignore = "seeded data reader checks, run by scripts/fuzz.sh"]
fn fuzz_data() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let sql_dir = dir.path().join("sql");
    fs::create_dir(&sql_dir)?;
    fs::write(sql_dir.join("data.csv"), ROWS)?;
    let parquet = common::parquet()?;
    let utf16 = "\u{feff}id\ttext\r\n1\t😀\r\n2\t\"one\ntwo\"\r\n";
    let corpus = [
        (
            "rows.csv",
            b"\xef\xbb\xbfid,note\n1,\"a,b\"\n2,\"broken\n3,ok\n".to_vec(),
        ),
        (
            "rows.tsv",
            b"id\tname\r\n1\t\"a\tb\"\r2\t\"\"\n3\t".to_vec(),
        ),
        (
            "le.tsv",
            utf16.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        ),
        (
            "be.tsv",
            utf16.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        ),
        (
            "rows.ndjson",
            b"{\"a\":[1,null],\"b\":{\"c\":true}}\ninvalid\n{}\n".to_vec(),
        ),
        (
            "events.log",
            b"2026-03-01 WARN id=1 note=\"text\"\n{\"id\":2}\nplain\n".to_vec(),
        ),
    ];
    fuzz::run(|seed, rng| {
        let (name, sample) = &corpus[rng.below(corpus.len())];
        check_page(&dir.path().join(name), &rng.mutate(sample), rng, false)
            .unwrap_or_else(|e| panic!("{name} seed {seed}: {e:#}"));
        let bytes = rng.mutate(&parquet);
        check_page(
            &dir.path().join("rows.parquet"),
            &bytes,
            rng,
            bytes != parquet,
        )
        .unwrap_or_else(|e| panic!("Parquet seed {seed}: {e:#}"));
        check_sql(&sql_dir, rng).unwrap_or_else(|e| panic!("SQL seed {seed}: {e:#}"));
    });
    Ok(())
}
