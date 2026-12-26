//! Read-only connections are scoped to each query or window. Never hold a
//! transaction (or a WAL reader) while the user is looking at a page.
use crate::{
    Request, Row, Schema,
    cache::sidecar,
    check, index,
    source::{Source, Storage},
    text::Results,
    types,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{
    Batch, Connection, OpenFlags, Statement,
    config::DbConfig,
    fallible_iterator::FallibleIterator,
    hooks::{AuthAction, AuthContext, Authorization},
    types::ValueRef,
};
use std::{
    fs,
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

const TIMEOUT: Duration = Duration::from_secs(30);

pub fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn select_only(db: &mut Connection) -> Result<()> {
    let mut selecting = false;
    db.authorizer(Some(move |ctx: AuthContext<'_>| {
        match ctx.action {
            AuthAction::Select => {
                selecting = true;
                Authorization::Allow
            }
            AuthAction::Read { .. } | AuthAction::Recursive => Authorization::Allow,
            AuthAction::Function { function_name }
                if !function_name.eq_ignore_ascii_case("load_extension") =>
            {
                Authorization::Allow
            }
            // FTS5 consults data_version while connecting a table during a
            // SELECT. A top-level PRAGMA or any assignment is still denied.
            AuthAction::Pragma {
                pragma_name: "data_version",
                pragma_value: None,
            } if selecting => Authorization::Allow,
            _ => Authorization::Deny,
        }
    }))?;
    Ok(())
}

/// SQLite invokes the progress callback even before a query emits its first row.
pub fn guard(
    db: &mut Connection,
    cancel: &CancellationToken,
    deadline: Option<Instant>,
) -> Result<()> {
    let cancel = cancel.clone();
    db.pragma_update(None, "query_only", true)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    select_only(db)?;
    db.progress_handler(
        1024,
        Some(move || cancel.is_cancelled() || deadline.is_some_and(|end| Instant::now() >= end)),
    )?;
    Ok(())
}

fn connect(
    path: &Path,
    cancel: &CancellationToken,
    deadline: Option<Instant>,
) -> Result<Connection> {
    check(cancel)?;
    let mut db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::ZERO)?;
    guard(&mut db, cancel, deadline)?;
    Ok(db)
}

/// Opening a WAL database without its sidecars can create both of them
/// beside the original, even in read-only mode. Use a private snapshot in
/// that case only. A surviving WAL may contain committed rows absent from
/// the main file; never discard it by declaring a live database immutable.
fn location(
    path: &Path,
    cancel: &CancellationToken,
) -> Result<(PathBuf, Option<tempfile::TempDir>)> {
    let mut header = Vec::new();
    fs::File::open(path)?.take(20).read_to_end(&mut header)?;
    let wal = sidecar(path, "-wal");
    if !header.starts_with(b"SQLite format 3\0")
        || header.get(18..20) != Some(&[2, 2])
        || wal.try_exists()? && sidecar(path, "-shm").try_exists()?
    {
        return Ok((path.to_owned(), None));
    }
    let dir = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let copy = dir.path().join("snapshot.db");
    fs::copy(path, &copy)?;
    check(cancel)?;
    if wal.try_exists()? {
        fs::copy(wal, sidecar(&copy, "-wal"))?;
    }
    Ok((copy, Some(dir)))
}

pub struct Database {
    path: PathBuf,
    _snapshot: Option<tempfile::TempDir>,
    table: String,
    columns: Vec<String>,
    key: &'static str,
    ids: index::Index,
}

impl Database {
    pub fn weight(&self) -> usize {
        self.path.capacity()
            + self.table.capacity()
            + self.ids.weight()
            + self.columns.capacity() * size_of::<String>()
            + self.columns.iter().map(String::capacity).sum::<usize>()
    }

    pub fn page(
        &self,
        start: usize,
        count: usize,
        projection: Option<&[usize]>,
        cancel: &CancellationToken,
    ) -> Result<Vec<Row>> {
        let db = connect(&self.path, cancel, None)?;
        let key = self.key;
        let list = projection.map_or_else(
            || "*".to_owned(),
            |ids| {
                ids.iter()
                    .map(|&i| quote(&self.columns[i]))
                    .collect::<Vec<_>>()
                    .join(",")
            },
        );
        let mut stmt = db.prepare(&format!(
            "SELECT {list} FROM {} WHERE {key} >= ?1 ORDER BY {key} LIMIT ?2",
            self.table
        ))?;
        let first = self.ids.slice(start, 1)?[0] as i64;
        Ok(stmt
            .query_map([first, count as i64], row)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn take(&self, rows: &[usize], cancel: &CancellationToken) -> Result<Vec<Row>> {
        let db = connect(&self.path, cancel, None)?;
        let mut stmt = db.prepare(&format!(
            "SELECT * FROM {} WHERE {} = ?1",
            self.table, self.key
        ))?;
        let mut selected = Vec::with_capacity(rows.len());
        for &pos in rows {
            check(cancel)?;
            let id = self.ids.slice(pos, 1)?[0] as i64;
            selected.push(stmt.query_row([id], row)?);
        }
        Ok(selected)
    }
}

fn row(record: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    (0..record.as_ref().column_count())
        .map(|i| {
            Ok(match record.get_ref(i)? {
                ValueRef::Null => None,
                ValueRef::Integer(value) => Some(value.to_string()),
                ValueRef::Real(value) => Some(value.to_string()),
                ValueRef::Text(value) => Some(String::from_utf8_lossy(value).into_owned()),
                ValueRef::Blob(value) => Some(format!("BLOB ({} bytes)", value.len())),
            })
        })
        .collect()
}

fn describe(stmt: &Statement<'_>, schema: &mut Schema) {
    (schema.columns, schema.types) = stmt
        .columns()
        .map(|column| {
            let declaration = column.decl_type().unwrap_or_default().to_ascii_uppercase();
            let kind = if declaration.contains("INT") {
                "integer"
            } else if declaration.contains("BOOL") {
                "boolean"
            } else if declaration.contains("TIME") {
                "datetime"
            } else if declaration.contains("DATE") {
                "date"
            } else if declaration.contains("BLOB") {
                "binary"
            } else if ["REAL", "NUM", "DEC", "FLOA", "DOUB"]
                .iter()
                .any(|n| declaration.contains(n))
            {
                "number"
            } else if declaration.is_empty() {
                ""
            } else {
                "text"
            };
            (column.name().to_owned(), kind.to_owned())
        })
        .unzip();
    types::unique(&mut schema.columns);
}

pub fn open(path: &Path, request: &Request, cancel: &CancellationToken) -> Result<Source> {
    let (path, snapshot) = location(path, cancel)?;
    let deadline = Instant::now() + TIMEOUT;
    let mut db = connect(&path, cancel, Some(deadline))?;
    let mut tables = Vec::new();
    let mut views = Vec::new();
    {
        let mut stmt = db.prepare(
            "SELECT name, type FROM sqlite_schema WHERE type IN ('table', 'view')
             AND name NOT GLOB 'sqlite_*' ORDER BY type, name COLLATE NOCASE",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            if row.get::<_, String>(1)? == "view" {
                views.push(name.clone());
            }
            tables.push(name);
        }
    }
    let table = request
        .table
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| tables.first().cloned())
        .unwrap_or_default();
    let mut schema = Schema {
        tables,
        table,
        ..Schema::default()
    };
    if let Some(sql) = &request.sql {
        // The catalog read is separate from the user's statement.
        select_only(&mut db)?;
        return execute(&db, sql, schema, cancel, deadline);
    }
    if schema.tables.is_empty() {
        return Ok(Source {
            storage: Storage::Text(Results::new()?.finish()?),
            schema,
        });
    }
    ensure!(
        schema.tables.contains(&schema.table),
        "This table is no longer in the database."
    );
    let table = quote(&schema.table);
    let mut stmt = match db.prepare(&format!("SELECT * FROM {table}")) {
        Ok(stmt) => stmt,
        Err(error) => {
            // Broken views and unavailable virtual-table modules should not
            // strand the viewer without its table switcher.
            schema
                .warnings
                .push(format!("Could not read {}. {error}", schema.table));
            return Ok(Source {
                storage: Storage::Text(Results::new()?.finish()?),
                schema,
            });
        }
    };
    describe(&stmt, &mut schema);
    // A real rowid provides an indexed seek for a deep scroll, even with gaps,
    // negative keys, or a user column named "rowid".
    let key = ["rowid", "_rowid_", "oid"]
        .into_iter()
        .find(|key| !schema.columns.iter().any(|c| c.eq_ignore_ascii_case(key)));
    if !views.contains(&schema.table)
        && let Some(key) = key
        && let Ok(mut query) = db.prepare(&format!("SELECT {key} FROM {table} ORDER BY {key}"))
    {
        let mut ids = index::Builder::default();
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            if request.preview && ids.len() >= request.limit.unwrap_or(120).max(256) {
                schema.partial = true;
                break;
            }
            ids.push(row.get::<_, i64>(0)? as u64)?;
        }
        schema.total = ids.len();
        // A SQLite column need not have a declared type. Sample storage
        // classes just as for an explicit SELECT result.
        let unknown = untyped(&schema);
        if !unknown.is_empty() {
            let mut sample = stmt.query([])?;
            for _ in 0..256 {
                let Some(record) = sample.next()? else { break };
                infer(&mut schema, &unknown, record)?;
            }
        }
        types::finish(&mut schema.types);
        let reader = Database {
            columns: stmt.column_names().map(str::to_owned).collect(),
            path,
            _snapshot: snapshot,
            table,
            key,
            ids: ids.finish()?,
        };
        return Ok(Source {
            storage: Storage::Database(reader),
            schema,
        });
    }
    // Views and WITHOUT ROWID tables have no such position. Materialize one
    // consistent snapshot into an unnamed file, not into the source database.
    collect(
        stmt,
        schema,
        cancel,
        deadline,
        request.preview.then_some(request.limit.unwrap_or(120)),
    )
}

pub fn execute(
    db: &Connection,
    sql: &str,
    schema: Schema,
    cancel: &CancellationToken,
    deadline: Instant,
) -> Result<Source> {
    let mut statements = Batch::new(db, sql);
    let stmt = statements.next()?.context("Enter a SELECT query.")?;
    ensure!(
        stmt.readonly() && stmt.column_count() > 0 && statements.next()?.is_none(),
        "Enter one read-only SELECT query."
    );
    collect(stmt, schema, cancel, deadline, None)
}

fn untyped(schema: &Schema) -> Vec<usize> {
    schema
        .types
        .iter()
        .enumerate()
        .filter_map(|(i, kind)| kind.is_empty().then_some(i))
        .collect()
}

fn infer(schema: &mut Schema, unknown: &[usize], record: &rusqlite::Row<'_>) -> Result<()> {
    for &i in unknown {
        if schema.types[i] == "text" {
            continue;
        }
        let kind = match record.get_ref(i)? {
            ValueRef::Null => continue,
            ValueRef::Integer(_) => "integer",
            ValueRef::Real(_) => "number",
            ValueRef::Blob(_) => "binary",
            ValueRef::Text(bytes) => types::infer(&String::from_utf8_lossy(bytes)),
        };
        types::include(&mut schema.types[i], kind);
    }
    Ok(())
}

fn collect(
    mut stmt: Statement<'_>,
    mut schema: Schema,
    cancel: &CancellationToken,
    deadline: Instant,
    preview: Option<usize>,
) -> Result<Source> {
    describe(&stmt, &mut schema);
    schema.total = 0;
    let unknown = untyped(&schema);
    let mut rows = stmt.query([])?;
    let mut out = Results::new()?;
    while let Some(record) = rows.next()? {
        if preview.is_some_and(|limit| schema.total >= limit) {
            schema.partial = true;
            break;
        }
        if schema.total.is_multiple_of(256) {
            check(cancel)?;
            ensure!(
                Instant::now() < deadline,
                "This query took more than 30 seconds."
            );
        }
        infer(&mut schema, &unknown, record)?;
        out.push(&row(record)?)?;
        schema.total += 1;
    }
    types::finish(&mut schema.types);
    Ok(Source {
        schema,
        storage: Storage::Text(out.finish()?),
    })
}

pub fn deadline() -> Instant {
    Instant::now() + TIMEOUT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_running_statements_stop_before_emitting_a_row() -> Result<()> {
        let sql =
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n) SELECT sum(x) FROM n";
        for expired in [false, true] {
            let mut db = Connection::open_in_memory()?;
            let cancel = CancellationToken::new();
            guard(&mut db, &cancel, expired.then(Instant::now))?;
            let mut statement = db.prepare(sql)?;
            if !expired {
                cancel.cancel();
            }
            let error = statement
                .query_row([], |row| row.get::<_, i64>(0))
                .unwrap_err();
            assert_eq!(
                error.sqlite_error_code(),
                Some(rusqlite::ErrorCode::OperationInterrupted)
            );
        }
        Ok(())
    }
}
