//! Data Studio's read-only file readers and query engine.

#[cfg(test)]
#[path = "../../../benches/hot_paths/data.rs"]
mod benchmarks;
mod cache;
mod index;
mod parquet;
mod profile;
mod query;
mod source;
mod sqlite;
mod text;
mod types;
mod vtab;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use cache::{Cache, Key, Loaded};
use parking_lot::Mutex;
pub use profile::Profile;
use query::Query;
use source::Source;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

// The Mac transport supports 64 MiB replies. Keep the dense Rust window
// within the same budget before allocating sparse rows. The viewer retries
// a smaller window without shortening a cell or changing the file.
const WINDOW_BYTES: usize = 64 << 20;
const LARGE_PAGE: &str = "This data page is too large. Request fewer rows.";

fn check_window(width: usize, count: usize) -> Result<()> {
    let row = size_of::<Row>().saturating_add(width.saturating_mul(size_of::<Option<String>>()));
    ensure!(row.saturating_mul(count) <= WINDOW_BYTES, LARGE_PAGE);
    Ok(())
}

/// Preserve the original spelling of a cell, including large integer IDs.
pub type Row = Vec<Option<String>>;

pub fn format(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "csv" => Some("csv"),
        "tsv" => Some("tsv"),
        "jsonl" | "ndjson" => Some("jsonl"),
        "log" => Some("log"),
        "parquet" => Some("parquet"),
        "sqlite" | "sqlite3" | "db" => Some("sqlite"),
        _ => None,
    }
}

#[derive(Default, Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Request {
    pub offset: usize,
    pub limit: Option<usize>,
    pub table: Option<String>,
    pub header: Option<bool>,
    pub preview: bool,
    pub refresh: bool,
    pub filter: String,
    pub filters: Vec<Filter>,
    pub sort: Vec<Sort>,
    pub sql: Option<String>,
    pub profile: Option<usize>,
    pub profiles: Vec<usize>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Filter {
    pub column: usize,
    pub value: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Sort {
    pub column: usize,
    #[serde(default)]
    pub descending: bool,
}

#[derive(Default, Clone, Serialize)]
pub struct Schema {
    pub columns: Vec<String>,
    pub types: Vec<String>,
    pub tables: Vec<String>,
    pub table: String,
    pub total: usize,
    pub warnings: Vec<String>,
    pub partial: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<bool>,
}

fn check(cancel: &CancellationToken) -> Result<()> {
    ensure!(!cancel.is_cancelled(), "Data query cancelled.");
    Ok(())
}

#[derive(Serialize)]
pub struct Page {
    pub kind: &'static str,
    pub format: &'static str,
    pub revision: String,
    #[serde(flatten)]
    pub schema: Schema,
    pub offset: usize,
    pub rows: Vec<Row>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<Profile>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<Profile>,
}

#[derive(Default)]
pub struct Studio {
    cache: Mutex<Cache>,
    next: AtomicU64,
}

impl Studio {
    /// Read a bounded row window. Offset and column indices are zero-based.
    /// Expensive work always happens outside the shared cache lock.
    pub fn page(
        &self,
        path: &Path,
        mut request: Request,
        cancel: &CancellationToken,
    ) -> Result<Page> {
        check(cancel)?;
        let format = format(path).context("This format is not a data table.")?;
        request.sql = request.sql.take().filter(|s| !s.trim().is_empty());
        request.preview &= request.sql.is_none()
            && request.offset == 0
            && request.profile.is_none()
            && request.profiles.is_empty()
            && request.filters.is_empty()
            && request.filter.is_empty()
            && request.sort.is_empty();
        let key = Key::new(path, format, &request)?;
        let result = self.read(&key, format, &request, cancel);
        check(cancel)?;
        ensure!(
            key.revision == cache::revision(path, format)?,
            "This file changed while reading. Reload it to continue."
        );
        result.map_err(|error| {
            match error
                .downcast_ref::<rusqlite::Error>()
                .and_then(rusqlite::Error::sqlite_error_code)
            {
                Some(rusqlite::ErrorCode::OperationInterrupted) => {
                    error.context("This query took more than 30 seconds.")
                }
                Some(rusqlite::ErrorCode::AuthorizationForStatementDenied) => {
                    error.context("Enter one read-only SELECT query.")
                }
                _ => error,
            }
        })
    }

    pub fn close(&self, path: &Path) {
        self.cache.lock().close(path);
    }

    /// Drop idle files. True means there is nothing left to evict.
    pub fn evict_idle(&self, age: Duration) -> bool {
        self.cache.lock().idle(age)
    }

    fn open(
        &self,
        key: &Key,
        format: &str,
        request: &Request,
        cancel: &CancellationToken,
    ) -> Result<Arc<Loaded>> {
        let refresh = request.refresh && key.sql.is_some();
        if !refresh && let Some(loaded) = self.cache.lock().find(key) {
            return Ok(loaded);
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let source = if let Some(sql) = &key.sql
            && format != "sqlite"
        {
            let mut original = key.clone();
            original.sql = None;
            let raw = self.open(&original, format, request, cancel)?;
            let deadline = sqlite::deadline();
            let db = vtab::connection(&raw.data, None, cancel, Some(deadline))?;
            sqlite::execute(&db, sql, raw.data.schema.clone(), cancel, deadline)?
        } else {
            Source::open(&key.path, format, request, cancel)?
        };
        check(cancel)?;
        let loaded = Arc::new(Loaded {
            data: Arc::new(source),
            id,
        });
        if loaded.data.schema.partial {
            return Ok(loaded);
        }
        Ok(self.cache.lock().insert(key.clone(), loaded, refresh))
    }

    fn read(
        &self,
        key: &Key,
        format: &'static str,
        request: &Request,
        cancel: &CancellationToken,
    ) -> Result<Page> {
        let loaded = self.open(key, format, request, cancel)?;
        let source = &loaded.data;
        let mut schema = source.schema.clone();
        let query = Query::new(request, schema.columns.len())?;
        let (offset, limit) = (request.offset, request.limit.unwrap_or(120));
        let rows = if query.empty() {
            check_window(
                schema.columns.len(),
                limit.min(schema.total.saturating_sub(offset)),
            )?;
            source.page(offset, limit, None, cancel)?
        } else {
            let cached = self.cache.lock().order(loaded.id, &query);
            let order = match cached {
                Some(index) => index,
                None => {
                    let index = Arc::new(query.order(source, cancel)?);
                    self.cache.lock().keep(loaded.id, &query, index.clone());
                    index
                }
            };
            schema.total = order.len();
            let start = offset.min(order.len());
            let count = limit.min(order.len() - start);
            check_window(schema.columns.len(), count)?;
            let ids = order
                .slice(start, count)?
                .into_iter()
                .map(|i| i as usize)
                .collect::<Vec<_>>();
            source.take(&ids, cancel)?
        };
        let profile = |column| Profile::calculate(source, &query, column, schema.total, cancel);
        let profiles = request
            .profiles
            .iter()
            .copied()
            .map(profile)
            .collect::<Result<_>>()?;
        let profile = request.profile.map(profile).transpose()?;
        let mut revision = key.revision.clone();
        if key.sql.is_some() {
            revision.push_str(&format!(":sql-{}", loaded.id));
        }
        Ok(Page {
            kind: "data",
            format,
            revision,
            schema,
            offset,
            rows,
            profile,
            profiles,
        })
    }
}
