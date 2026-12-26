//! One private, eponymous read-only virtual table per SQLite connection.
//! SQLite projects columns using xBestIndex. Cursors fetch bounded batches
//! and carry their own cancellation token; no callbacks reopen user paths.
use crate::{
    Row,
    query::{Query, Scan},
    source::Source,
    sqlite,
};
use rusqlite::{
    Connection, Error, Result, ffi,
    vtab::{Context, Filters, IndexInfo, Module, VTab, VTabConnection, VTabCursor},
};
use std::{
    borrow::Cow,
    ffi::{CStr, CString},
    sync::Arc,
    time::Instant,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct Reader {
    source: Arc<Source>,
    query: Query,
    internal: bool,
    columns: Arc<[usize]>,
    cancel: CancellationToken,
}

pub fn connection(
    source: &Arc<Source>,
    query: Option<(&Query, Vec<usize>)>,
    cancel: &CancellationToken,
    deadline: Option<Instant>,
) -> anyhow::Result<Connection> {
    let mut db = Connection::open_in_memory()?;
    // A wide file may contain more fields than SQLite can declare in one
    // table. Sorting and profiling require only their own output columns.
    let internal = query.is_some();
    let (query, columns) = match query {
        Some((query, mut columns)) => {
            columns.sort_unstable();
            columns.dedup();
            (query.clone(), columns)
        }
        None => (Query::default(), (0..source.schema.columns.len()).collect()),
    };
    let reader = Reader {
        source: source.clone(),
        query,
        internal,
        columns: columns.into(),
        cancel: cancel.clone(),
    };
    const MODULE: Module<Table> = Module::eponymous_only_module();
    db.create_module(c"data", &MODULE, Some(reader))?;
    sqlite::guard(&mut db, cancel, deadline)?;
    Ok(db)
}

#[repr(C)]
struct Table {
    base: ffi::sqlite3_vtab,
    reader: Reader,
}

// SAFETY: Both Table and Cursor are repr(C) with SQLite's required prefix.
// All query state is owned, including the shared source and cancellation token.
unsafe impl VTab<'_> for Table {
    type Aux = Reader;
    type Cursor = Cursor;

    fn connect(
        _: &mut VTabConnection,
        aux: Option<&Reader>,
        _: &[u8],
        _: &[u8],
        _: &[u8],
        _: &[&[u8]],
    ) -> Result<(Cow<'static, CStr>, Self)> {
        let reader = aux
            .ok_or_else(|| Error::ModuleError("Missing table.".into()))?
            .clone();
        let schema = &reader.source.schema;
        if schema.columns.is_empty() {
            return Err(Error::ModuleError("This file has no columns.".into()));
        }
        let definitions = reader
            .columns
            .iter()
            .map(|&i| {
                let (column, kind) = (&schema.columns[i], &schema.types[i]);
                let label = if reader.internal {
                    format!("c{i}")
                } else {
                    sqlite::quote(column)
                };
                let affinity = match kind.as_str() {
                    "boolean" | "integer" => "INTEGER",
                    "number" => "REAL",
                    _ => "TEXT",
                };
                format!("{label} {affinity}")
            })
            .collect::<Vec<_>>()
            .join(",");
        let sql = CString::new(format!("CREATE TABLE x({definitions})"))?;
        Ok((
            Cow::Owned(sql),
            Self {
                base: ffi::sqlite3_vtab::default(),
                reader,
            },
        ))
    }

    fn best_index(&self, plan: &mut IndexInfo) -> Result<bool> {
        plan.set_idx_str(&plan.col_used().to_string());
        plan.set_estimated_cost(self.reader.source.schema.total.max(1) as f64);
        plan.set_estimated_rows(self.reader.source.schema.total as i64);
        Ok(true)
    }

    fn open(&mut self) -> Result<Cursor> {
        Ok(Cursor {
            base: ffi::sqlite3_vtab_cursor::default(),
            reader: self.reader.clone(),
            scan: None,
            current: None,
        })
    }
}

#[repr(C)]
struct Cursor {
    base: ffi::sqlite3_vtab_cursor,
    reader: Reader,
    scan: Option<Scan>,
    current: Option<(usize, Row)>,
}

// SAFETY: The SQLite cursor header is the first field, and the cursor owns
// every object it needs; it cannot outlive a borrowed table or iterator.
unsafe impl VTabCursor for Cursor {
    fn filter(&mut self, _: i32, mask: Option<&str>, _: &Filters<'_>) -> Result<()> {
        let mask = mask.and_then(|s| s.parse::<u64>().ok()).unwrap_or(u64::MAX);
        // SQLite uses bit 63 to request any column past 62.
        let columns = self
            .reader
            .columns
            .iter()
            .enumerate()
            .filter_map(|(i, &column)| (mask & (1 << i.min(63)) != 0).then_some(column))
            .collect::<Vec<_>>();
        self.scan = Some(Scan::new(
            self.reader.source.clone(),
            &self.reader.query,
            &columns,
            &self.reader.cancel,
        ));
        self.next()
    }

    fn next(&mut self) -> Result<()> {
        self.current = self
            .scan
            .as_mut()
            .ok_or(Error::QueryReturnedNoRows)?
            .advance()
            .map_err(|e| Error::ModuleError(e.to_string()))?;
        Ok(())
    }

    fn eof(&self) -> bool {
        self.current.is_none()
    }

    fn column(&self, ctx: &mut Context, i: i32) -> Result<()> {
        let id = *self
            .reader
            .columns
            .get(i as usize)
            .ok_or(Error::QueryReturnedNoRows)?;
        let scan = self.scan.as_ref().ok_or(Error::QueryReturnedNoRows)?;
        let row = &self.current.as_ref().ok_or(Error::QueryReturnedNoRows)?.1;
        let Some(value) = scan
            .slot
            .get(id)
            .and_then(|&slot| row.get(slot))
            .and_then(Option::as_deref)
        else {
            return ctx.set_result(rusqlite::types::Null);
        };
        match self.reader.source.schema.types[id].as_str() {
            "integer" => {
                if let Ok(n) = value.parse::<i64>() {
                    return ctx.set_result(n);
                }
            }
            "number" => {
                if let Ok(n) = value.parse::<f64>()
                    && n.is_finite()
                {
                    return ctx.set_result(n);
                }
            }
            "boolean" if value.eq_ignore_ascii_case("true") || value == "1" => {
                return ctx.set_result(true);
            }
            "boolean" if value.eq_ignore_ascii_case("false") || value == "0" => {
                return ctx.set_result(false);
            }
            _ => {}
        }
        ctx.set_result(value)
    }

    fn rowid(&self) -> Result<i64> {
        Ok(self.current.as_ref().ok_or(Error::QueryReturnedNoRows)?.0 as i64 + 1)
    }
}
