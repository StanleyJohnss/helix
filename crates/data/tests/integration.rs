use anyhow::Result;
use helix_data::{Page, Studio};
use parquet::{
    data_type::{ByteArray, ByteArrayType, Int32Type},
    file::{properties::WriterProperties, writer::SerializedFileWriter},
    schema::parser::parse_message_type,
};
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

/// Two independently encoded groups. Each contains a null list, an empty
/// list, a null element, and several repeated dictionary values.
fn parquet() -> Result<Vec<u8>> {
    let schema = parse_message_type(
        "message orders {
            REQUIRED INT32 id;
            OPTIONAL GROUP tags (LIST) {
                REPEATED GROUP list { OPTIONAL BINARY element (UTF8); }
            }
        }",
    )?;
    let props = WriterProperties::builder()
        .set_dictionary_enabled(true)
        .set_data_page_row_count_limit(2)
        .set_write_batch_size(2)
        .build();
    let mut writer = SerializedFileWriter::new(Vec::new(), schema.into(), props.into())?;
    for start in [0, 5] {
        let mut group = writer.next_row_group()?;
        let mut id = group.next_column()?.unwrap();
        id.typed::<Int32Type>()
            .write_batch(&(start..start + 5).collect::<Vec<_>>(), None, None)?;
        id.close()?;
        let mut tags = group.next_column()?.unwrap();
        tags.typed::<ByteArrayType>().write_batch(
            &["雪", "red", "red", "red"].map(ByteArray::from),
            Some(&[0, 1, 2, 3, 3, 3, 3]),
            Some(&[0, 0, 0, 0, 1, 1, 0]),
        )?;
        tags.close()?;
        let group = group.close()?;
        assert!(group.column(1).dictionary_page_offset().is_some());
    }
    Ok(writer.into_inner()?)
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
fn a_closed_wal_database_stays_sidecar_free_and_an_orphaned_wal_stays_visible() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let writer = Connection::open(dir.path().join("live.db"))?;
    writer.execute_batch(
        "PRAGMA journal_mode=WAL;
        CREATE TABLE rows (id INTEGER);
        PRAGMA wal_checkpoint(TRUNCATE);
        INSERT INTO rows VALUES(3);",
    )?;
    let path = dir.path().join("saved.db");
    fs::copy(dir.path().join("live.db"), &path)?;
    let studio = Studio::default();
    assert_eq!(run(&studio, &path, json!({}))?.schema.total, 0);
    let wal = dir.path().join("saved.db-wal");
    let shm = dir.path().join("saved.db-shm");
    assert!(!wal.exists() && !shm.exists());
    fs::copy(dir.path().join("live.db-wal"), &wal)?;
    let before = fs::read(&wal)?;
    let current = run(&studio, &path, json!({"sql":"SELECT id FROM rows"}))?;
    assert_eq!(current.rows[0][0].as_deref(), Some("3"));
    assert_eq!(fs::read(&wal)?, before);
    assert!(!shm.exists());
    Ok(())
}

#[test]
fn virtual_table_writes_leave_no_files_or_mutations() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rows.csv");
    let original = "id,name\n1,first\n2,second\n";
    fs::write(&path, original)?;
    let studio = Studio::default();
    let before = run(&studio, &path, json!({}))?;
    let directory_stamp = fs::metadata(dir.path())?.modified()?;
    let file = dir
        .path()
        .join("attached.db")
        .display()
        .to_string()
        .replace('\'', "''");
    for sql in [
        "UPDATE data SET name='new' WHERE id=1 RETURNING id",
        "DELETE FROM data",
        "DROP TABLE data",
        &format!("ATTACH '{file}' AS other"),
        "PRAGMA user_version=1",
        "SELECT * FROM data; DELETE FROM data",
    ] {
        let error = run(&studio, &path, json!({"sql":sql})).err().expect(sql);
        assert!(!error.to_string().is_empty(), "{sql}");
    }
    assert_eq!(fs::read_to_string(&path)?, original);
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    assert_eq!(fs::metadata(dir.path())?.modified()?, directory_stamp);
    assert_eq!(run(&studio, &path, json!({}))?.revision, before.revision);
    let after = run(
        &studio,
        &path,
        json!({"sql":"SELECT * FROM data ORDER BY id"}),
    )?;
    assert_eq!(after.rows, before.rows);
    Ok(())
}

#[test]
fn dictionary_lists_keep_nulls_across_sql_pages_and_row_groups() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("orders.parquet");
    fs::write(&path, parquet()?)?;
    let studio = Studio::default();
    let sql = r#"SELECT id, "tags.list.element" AS tags FROM data ORDER BY id DESC"#;
    let first = run(&studio, &path, json!({"sql":sql,"limit":3}))?;
    let next = run(
        &studio,
        &path,
        json!({"sql":sql,"offset":3,"limit":4,"profile":1}),
    )?;
    assert_eq!(first.revision, next.revision);
    assert_eq!(first.schema.total, 10);
    assert_eq!(first.rows[2][1].as_deref(), Some("[null]"));
    assert_eq!(next.profile.unwrap().nulls, 2);
    assert_eq!(
        next.rows,
        [
            [Some("6"), Some("[]")],
            [Some("5"), None],
            [Some("4"), Some(r#"["red"]"#)],
            [Some("3"), Some(r#"["雪","red","red"]"#)],
        ]
        .map(|row| row.map(|s| s.map(str::to_owned)).to_vec())
    );
    Ok(())
}
