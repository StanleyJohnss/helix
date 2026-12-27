mod common;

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

#[test]
fn source_line_numbers_survive_empty_lines_and_crlf_at_an_index_boundary() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let studio = Studio::default();
    for (name, first, third) in [("events.log", "a", "b"), ("events.jsonl", "1", "2")] {
        let path = dir.path().join(name);
        let padding = " ".repeat((256 << 10) - first.len() - 1);
        fs::write(&path, format!("{first}{padding}\r\n\r\n{third}\n\nlast\n"))?;
        let table = run(&studio, &path, json!({}))?;
        assert_eq!(table.schema.total, 5);
        assert_eq!(table.rows[2][0].as_deref(), Some(third));
    }
    Ok(())
}

#[test]
fn timezone_offsets_order_instants_instead_of_local_clock_labels() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("events.csv");
    fs::write(
        &path,
        "id,at\n1,2024-01-01T12:00:00+12:00\n2,2024-01-01T04:00:00+00:00\n",
    )?;
    let page = run(
        &Studio::default(),
        &path,
        json!({"sort":[{"column":1}],"profile":1}),
    )?;
    assert_eq!(page.rows[0][0].as_deref(), Some("1"));
    assert_eq!(
        page.profile.unwrap().median.as_deref(),
        Some("2024-01-01T02:00:00Z")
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
fn a_bad_closing_quote_does_not_hide_the_last_field() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("bad.csv");
    fs::write(&path, "id,note\n1,\"left,right\"oops\n2,end\n")?;
    let page = run(&Studio::default(), &path, json!({}))?;
    let first = page.rows[0].iter().flatten().cloned().collect::<Vec<_>>();
    assert_eq!(first.join(","), "1,\"left,right\"oops");
    assert_eq!(page.rows[1][1].as_deref(), Some("end"));
    Ok(())
}

#[test]
fn fts_internal_metadata_reads_do_not_enable_user_pragmas() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("search.sqlite3");
    let db = Connection::open(&path)?;
    db.execute_batch(
        "CREATE VIRTUAL TABLE a_docs USING fts5(doc);
         INSERT INTO a_docs VALUES('summary');
         CREATE TABLE b_ok(x INTEGER);
         CREATE VIEW bad AS SELECT * FROM missing;",
    )?;
    let studio = Studio::default();
    let page = run(&studio, &path, json!({}))?;
    assert_eq!(page.rows[0][0].as_deref(), Some("summary"));
    let query = run(
        &studio,
        &path,
        json!({"sql":"SELECT doc FROM a_docs WHERE a_docs MATCH 'summary'"}),
    )?;
    assert_eq!(query.schema.total, 1);
    assert!(run(&studio, &path, json!({"sql":"PRAGMA main.data_version"})).is_err());
    let broken = run(&studio, &path, json!({"table":"bad"}))?;
    assert!(broken.schema.tables.contains(&"b_ok".to_owned()));
    assert!(!broken.schema.warnings.is_empty());
    Ok(())
}

#[test]
fn sparse_rows_retry_at_a_smaller_window_and_keep_sort_and_profile_available() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("sparse.csv");
    let studio = Studio::default();
    // A ragged export with one row wider than SQLite's column limit.
    let mut text = "id,note\n1,hello\n".to_owned();
    text.push_str(&"2,world\n".repeat(258));
    text.push_str(&",".repeat(24_000));
    text.push_str("last\n");
    fs::write(&path, text)?;
    let error = run(&studio, &path, json!({"limit":128}))
        .err()
        .expect("oversized page");
    assert!(error.to_string().contains("Request fewer rows"));
    let page = run(
        &studio,
        &path,
        json!({"limit":1,"sort":[{"column":24_000,"descending":true}],"profile":24_000}),
    )?;
    assert_eq!(page.rows[0][24_000].as_deref(), Some("last"));
    assert_eq!(page.profile.unwrap().nulls, 259);
    Ok(())
}

#[test]
fn an_untyped_sqlite_column_orders_numbers_the_same_way_as_a_select() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("untyped.db");
    Connection::open(&path)?.execute_batch(
        "CREATE TABLE amounts(\"\" , \"amount\");
        INSERT INTO amounts VALUES ('a', 10), ('b', 2);",
    )?;
    let studio = Studio::default();
    for sql in [None, Some("SELECT * FROM amounts")] {
        let page = run(
            &studio,
            &path,
            json!({"sql":sql,"sort":[{"column":1}],"profiles":[0,1]}),
        )?;
        assert_eq!(page.rows[0][0].as_deref(), Some("b"));
        assert_eq!(page.profiles[0].distinct, 2);
        assert_eq!(page.profiles[1].median.as_deref(), Some("6"));
    }
    Ok(())
}

#[test]
fn seeded_csv_windows_keep_escaped_fields_and_physical_newlines() -> Result<()> {
    use std::fmt::Write;
    let dir = tempfile::tempdir()?;
    let mut seed = 0x57d4_112bu32;
    let mut choose = |size: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as usize % size
    };
    let fragments = [
        "",
        "ё",
        "\"",
        "Пример",
        ",",
        ";",
        "\t",
        "\n",
        "\r\n",
        "東京",
        "😀",
    ];
    for separator in [',', ';', '\t', '|'] {
        let path = dir.path().join(format!("export-{}.csv", separator as u8));
        let mut csv = format!("id{separator}comment{separator}score\r\n");
        let mut expected = Vec::new();
        for id in 0..512 {
            let text: String = (0..choose(30))
                .map(|_| fragments[choose(fragments.len())])
                .collect();
            let newline = ["\r", "\n", "\r\n"][choose(3)];
            write!(
                csv,
                "{id}{separator}\"{}\"{separator}5{newline}",
                text.replace('"', "\"\"")
            )?;
            expected.push(text);
        }
        fs::write(&path, csv)?;
        let studio = Studio::default();
        for offset in (0..expected.len()).step_by(77) {
            let page = run(&studio, &path, json!({"offset":offset,"limit":77}))?;
            assert_eq!(page.schema.total, expected.len());
            for (i, row) in page.rows.iter().enumerate() {
                assert_eq!(
                    row[1].as_ref(),
                    Some(&expected[offset + i]),
                    "delimiter {separator:?}, row {}",
                    offset + i
                );
            }
        }
    }
    Ok(())
}

#[test]
fn explicit_utf16_byte_order_precedes_the_zero_byte_heuristic() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("labels.tsv");
    let studio = Studio::default();
    // Each code unit ends in 00, the opposite of the usual pattern for ASCII.
    let bytes: Vec<_> = "\u{feff}一一"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    fs::write(&path, bytes)?;
    let page = run(&studio, &path, json!({"header": false}))?;
    assert_eq!(page.rows[0][0].as_deref(), Some("一一"));
    Ok(())
}

#[test]
fn utf16_recovers_quoted_rows_and_a_truncated_final_code_unit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("comments.csv");
    let text = "\u{feff}id,note\r\n1,\"line\r\n\"\"two\"\"\"\r\n2,\"unfinished\r\n3,東京";
    for encode in [u16::to_le_bytes, u16::to_be_bytes] {
        let mut bytes: Vec<_> = text.encode_utf16().flat_map(encode).collect();
        bytes.push(0x41);
        fs::write(&path, bytes)?;
        let page = run(&Studio::default(), &path, json!({}))?;
        assert_eq!(page.schema.columns, ["id", "note"]);
        assert_eq!(page.schema.total, 3);
        assert!(!page.schema.warnings.is_empty());
        assert_eq!(page.rows[0][1].as_deref(), Some("line\r\n\"two\""));
        assert_eq!(page.rows[1][1].as_deref(), Some("\"unfinished"));
        assert_eq!(page.rows[2][1].as_deref(), Some("東京\u{fffd}"));
    }
    Ok(())
}

#[test]
fn dictionary_lists_keep_nulls_across_sql_pages_and_row_groups() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("orders.parquet");
    fs::write(&path, common::parquet()?)?;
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

#[test]
fn damaged_parquet_footers_do_not_reuse_an_earlier_page() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("orders.parquet");
    let replacement = dir.path().join("replacement.parquet");
    let bytes = common::parquet()?;
    let studio = Studio::default();
    fs::write(&path, &bytes)?;
    assert_eq!(run(&studio, &path, json!({}))?.schema.total, 10);
    let footer = bytes.len() - 8;
    for suffix in [b"\xff\xff\xff\xffPAR1".as_slice(), b"\x01\0\0\0BAD!", b""] {
        fs::write(&replacement, [&bytes[..footer], suffix].concat())?;
        fs::rename(&replacement, &path)?;
        let error = run(&studio, &path, json!({})).err().expect("broken footer");
        assert!(!error.to_string().is_empty());
    }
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
    for sql in common::rejected_sql(dir.path(), 1) {
        let error = run(&studio, &path, json!({"sql":sql})).err().expect(&sql);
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
fn cancelled_reruns_preserve_the_last_complete_sql_result() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rows.csv");
    let mut contents = String::from("id,name\n");
    for i in 0..4097 {
        contents.push_str(&format!("{i},row{i}\n"));
    }
    fs::write(&path, contents)?;
    let studio = Studio::default();
    let sql = "SELECT rowid, id FROM data ORDER BY id DESC";
    let first = run(&studio, &path, json!({"sql":sql,"limit":0}))?;
    assert_eq!(first.schema.total, 4097);
    assert!(first.rows.is_empty());
    let cancel = CancellationToken::new();
    cancel.cancel();
    let request = serde_json::from_value(json!({"sql":sql,"refresh":true}))?;
    let error = studio
        .page(&path, request, &cancel)
        .err()
        .expect("cancellation");
    assert_eq!(error.to_string(), "Data query cancelled.");
    for (offset, limit) in [(2047, 3), (4094, usize::MAX), (usize::MAX, usize::MAX)] {
        let page = run(
            &studio,
            &path,
            json!({"sql":sql,"offset":offset,"limit":limit}),
        )?;
        assert_eq!(page.revision, first.revision);
        assert_eq!(page.rows.len(), limit.min(4097usize.saturating_sub(offset)));
        for (index, row) in page.rows.iter().enumerate() {
            let id = 4096 - offset - index;
            assert_eq!(row, &[Some((id + 1).to_string()), Some(id.to_string())]);
        }
    }
    Ok(())
}

#[test]
fn a_dirty_csv_preview_stops_at_the_last_recovered_record() -> Result<()> {
    use std::fmt::Write;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("partial.csv");
    for end in [256, 300] {
        let mut text = String::from("id,note\n1,\"unfinished\n");
        for i in 2..=end {
            writeln!(text, "{i},row{i}")?;
        }
        // This quote reveals that the previous lines were separate records.
        text.push_str("301,\"quoted\"\n302,last\n");
        fs::write(&path, text)?;
        let studio = Studio::default();
        let preview = run(&studio, &path, json!({"preview":true,"limit":256}))?;
        let full = run(&studio, &path, json!({"limit":256}))?;
        assert!(preview.schema.partial);
        assert_eq!(preview.schema.total, 256);
        assert_eq!(full.schema.total, end + 2);
        assert_eq!(full.rows[255][1].as_deref(), Some("row256"));
        assert_eq!(preview.rows[255], full.rows[255]);
    }
    Ok(())
}
