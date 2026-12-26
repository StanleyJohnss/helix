use anyhow::Result;
use helix_data::{Page, Studio};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{fs, path::Path};
use tokio_util::sync::CancellationToken;

fn run(studio: &Studio, path: &Path, args: Value) -> Result<Page> {
    studio.page(
        path,
        serde_json::from_value(args)?,
        &CancellationToken::new(),
    )
}

#[test]
fn dirty_csv_preserves_quoted_newlines_and_rows_after_an_unclosed_quote() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Продажи.csv");
    fs::write(
        &path,
        "\u{feff}id;city;amount;note\r\n001;Москва;20;\"один;\r\n\"\"два\"\"\"\r\n002;Омск;3;\r\n003;Киев;15;\"broken\r\n004;Paris;10\r\n005;Berlin;12;\"\"\r\n006;Москва;90;text",
    )?;
    let studio = Studio::default();
    let page = run(&studio, &path, json!({}))?;
    assert_eq!(page.schema.columns, ["id", "city", "amount", "note"]);
    assert_eq!(page.schema.types, ["text", "text", "integer", "text"]);
    assert_eq!(page.schema.total, 6);
    assert!(!page.schema.warnings.is_empty());
    assert_eq!(page.rows[0][3].as_deref(), Some("один;\r\n\"два\""));
    assert_eq!(page.rows[1][3], None);
    assert_eq!(page.rows[3][1].as_deref(), Some("Paris"));
    assert_eq!(page.rows[4][3].as_deref(), Some(""));
    let page = run(
        &studio,
        &path,
        json!({"filter":"мОс","filters":[{"column":0,"value":"00"}],"sort":[{"column":2,"descending":true}],"profile":2}),
    )?;
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.rows[0][0].as_deref(), Some("006"));
    let profile = page.profile.unwrap();
    assert_eq!(profile.median.as_deref(), Some("55"));
    assert_eq!(profile.bins.iter().sum::<usize>(), 2);
    let page = run(&studio, &path, json!({"header":false,"limit":1}))?;
    assert_eq!(page.schema.total, 7);
    assert_eq!(page.rows[0][1].as_deref(), Some("city"));
    Ok(())
}

#[test]
fn empty_and_utf16_tab_files_do_not_lose_the_first_data_row() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rows.tsv");
    let studio = Studio::default();
    fs::write(&path, "")?;
    assert_eq!(run(&studio, &path, json!({}))?.schema.total, 0);
    let bytes = "\u{feff}1\tёжик\n2\t東京\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    fs::write(&path, bytes)?;
    let page = run(&studio, &path, json!({}))?;
    assert_eq!(page.schema.total, 2);
    assert_eq!(page.rows[0][1].as_deref(), Some("ёжик"));
    assert_eq!(page.rows[1][1].as_deref(), Some("東京"));
    Ok(())
}

#[test]
fn schema_union_keeps_nested_and_literal_dotted_keys_and_invalid_lines() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("nested.ndjson");
    let studio = Studio::default();
    fs::write(
        &path,
        "{\"a.b\":4,\"a\":{\"b\":2}}\n{\"a\":{\"b\":null},\"c\":[1,2]}\ninvalid\n",
    )?;
    let page = run(&studio, &path, json!({"profiles":[0,1]}))?;
    assert_eq!(page.schema.columns, ["a.b", "a\\.b", "c", "Unparsed line"]);
    assert_eq!(page.rows[0][0].as_deref(), Some("2"));
    assert_eq!(page.rows[0][1].as_deref(), Some("4"));
    assert_eq!(page.rows[1][2].as_deref(), Some("[1,2]"));
    assert_eq!(page.rows[2][3].as_deref(), Some("invalid"));
    assert_eq!(page.profiles[0].nulls, 2);
    let log = dir.path().join("events.log");
    fs::write(
        &log,
        "2026-03-07T12:00:00Z WARN user=Мария msg=\"no signal\"\n{\"user\":\"Sam\",\"level\":\"INFO\"}\n",
    )?;
    let page = run(&studio, &log, json!({"filter":"Мария"}))?;
    assert_eq!(page.schema.total, 1);
    let i = page
        .schema
        .columns
        .iter()
        .position(|s| s == "Fields.msg")
        .unwrap();
    assert_eq!(page.rows[0][i].as_deref(), Some("no signal"));
    Ok(())
}

#[test]
fn sql_over_text_uses_typed_columns_and_stable_result_pages() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("times.csv");
    let studio = Studio::default();
    fs::write(
        &path,
        "team,date,score\na,2026-02-01,-4\na,2026-02-03,3\nb,2026-02-05,11\nc,,\n",
    )?;
    let plain = run(&studio, &path, json!({"profiles":[1,2]}))?;
    assert_eq!(plain.profiles[0].median.as_deref(), Some("2026-02-03"));
    assert_eq!(plain.profiles[1].median.as_deref(), Some("3"));
    let sql = "SELECT team, sum(score) AS total FROM data GROUP BY team ORDER BY team";
    let page = run(&studio, &path, json!({"sql":sql,"limit":1}))?;
    assert_eq!(page.schema.total, 3);
    assert_eq!(page.rows[0][1].as_deref(), Some("-1"));
    let next = run(
        &studio,
        &path,
        json!({"sql":sql,"offset":1,"limit":1,"profile":1}),
    )?;
    assert_eq!(next.rows[0][1].as_deref(), Some("11"));
    assert_eq!(next.revision, page.revision);
    assert_eq!(next.profile.unwrap().nulls, 1);
    let again = run(
        &studio,
        &path,
        json!({"sql":sql,"refresh":true,"filters":[{"column":0,"value":"a"}]}),
    )?;
    assert_ne!(again.revision, page.revision);
    assert_eq!(again.schema.total, 1);
    assert!(run(&studio, &path, json!({"sql":"DELETE FROM data"})).is_err());
    Ok(())
}

#[test]
fn sqlite_denies_writes_reads_views_and_releases_the_wal_between_pages() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("accounts.sqlite");
    let studio = Studio::default();
    let writer = Connection::open(&path)?;
    writer.execute_batch(
        "PRAGMA journal_mode=WAL;
        CREATE TABLE \"two words\"(id INTEGER PRIMARY KEY, name TEXT);
        INSERT INTO \"two words\" VALUES(-3,'Anna'),(42,'Лев');
        CREATE VIEW names AS SELECT name FROM \"two words\";
        CREATE TABLE other(id TEXT PRIMARY KEY) WITHOUT ROWID;
        INSERT INTO other VALUES('test');",
    )?;
    let first = run(
        &studio,
        &path,
        json!({"table":"two words","offset":1,"limit":1}),
    )?;
    assert_eq!(first.schema.total, 2);
    assert_eq!(first.rows[0][1].as_deref(), Some("Лев"));
    assert_eq!(
        run(&studio, &path, json!({"table":"names"}))?.schema.total,
        2
    );
    assert_eq!(
        run(&studio, &path, json!({"table":"other"}))?.rows[0][0].as_deref(),
        Some("test")
    );
    for sql in [
        "DROP TABLE other",
        "INSERT INTO other VALUES('oops')",
        "DELETE FROM other RETURNING id",
        "SELECT 1; DROP TABLE other",
        "PRAGMA user_version=8",
        "ATTACH ':memory:' AS second",
        "WITH input AS (SELECT 'x') UPDATE other SET id='new' RETURNING id",
    ] {
        assert!(run(&studio, &path, json!({"sql":sql})).is_err(), "{sql}");
    }
    let page = run(&studio, &path, json!({"sql":"SELECT count(*) FROM names"}))?;
    assert_eq!(page.rows[0][0].as_deref(), Some("2"));
    writer.execute("INSERT INTO \"two words\" VALUES(256,'Jo')", [])?;
    let next = run(
        &studio,
        &path,
        json!({"table":"two words","sort":[{"column":1}]}),
    )?;
    assert_ne!(first.revision, next.revision);
    assert_eq!(next.schema.total, 3);
    assert_eq!(next.rows[1][0].as_deref(), Some("256"));
    assert_eq!(
        writer.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row
            .get::<_, i32>(0))?,
        0
    );
    Ok(())
}

#[test]
fn changed_files_discard_cached_orders_and_a_preview_does_not_hide_later_rows() -> Result<()> {
    use std::fmt::Write;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("cities.csv");
    let studio = Studio::default();
    let mut text = "id,city\n".to_owned();
    for i in 0..5000 {
        writeln!(text, "{i},city{}", i % 3)?;
    }
    fs::write(&path, &text)?;
    assert!(run(&studio, &path, json!({"preview":true}))?.schema.partial);
    let request =
        json!({"filter":"city2","sort":[{"column":1},{"column":0,"descending":true}],"limit":1});
    let original = run(&studio, &path, request.clone())?;
    assert_eq!(original.rows[0][0].as_deref(), Some("4997"));
    let temp = dir.path().join("new.csv");
    fs::write(&temp, text.replace("city2", "city3"))?;
    fs::rename(&temp, &path)?;
    let updated = run(&studio, &path, request)?;
    assert_ne!(updated.revision, original.revision);
    assert_eq!(updated.schema.total, 0);
    studio.close(&path);
    assert!(studio.evict_idle(std::time::Duration::from_secs(60)));
    Ok(())
}
