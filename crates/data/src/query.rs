//! A query order contains row numbers, not copies of the data. Search streams
//! just the participating columns. SQLite's external sorter handles large keys.
use crate::{Filter, Request, Row, Sort, check, index, source::Source, vtab};
use anyhow::{Context, Result, ensure};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

const BATCH: usize = 2048;
const BATCH_CELLS: usize = 65_536;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub filters: Vec<Filter>,
    pub sort: Vec<Sort>,
}

impl Query {
    pub fn new(request: &Request, width: usize) -> Result<Self> {
        let mut filters = request.filters.clone();
        filters.retain(|f| !f.value.is_empty());
        for f in &mut filters {
            f.value = f.value.to_lowercase();
        }
        for column in filters
            .iter()
            .map(|f| f.column)
            .chain(request.sort.iter().map(|s| s.column))
            .chain(request.profiles.iter().copied())
            .chain(request.profile)
        {
            ensure!(column < width, "This column is no longer in the table.");
        }
        Ok(Self {
            text: request.filter.to_lowercase(),
            filters,
            sort: request.sort.clone(),
        })
    }

    pub fn empty(&self) -> bool {
        self.text.is_empty() && self.filters.is_empty() && self.sort.is_empty()
    }

    pub fn weight(&self) -> usize {
        self.text.capacity()
            + self.filters.capacity() * size_of::<Filter>()
            + self
                .filters
                .iter()
                .map(|f| f.value.capacity())
                .sum::<usize>()
            + self.sort.capacity() * size_of::<Sort>()
    }

    pub fn order(&self, source: &Arc<Source>, cancel: &CancellationToken) -> Result<index::Index> {
        let mut index = index::Builder::default();
        if self.sort.is_empty() {
            let mut scan = Scan::new(source.clone(), self, &[], cancel);
            while let Some((position, _)) = scan.advance()? {
                index.push(position as u64)?;
            }
        } else {
            let columns = self.sort.iter().map(|s| s.column).collect();
            let db = vtab::connection(source, Some((self, columns)), cancel, None)?;
            let mut sort = self
                .sort
                .iter()
                .map(|s| {
                    let name = format!("c{}", s.column);
                    let key = match source.schema.types[s.column].as_str() {
                        "date" | "datetime" => format!("COALESCE(julianday({name}), {name})"),
                        _ => name,
                    };
                    format!("{key} {}", if s.descending { "DESC" } else { "ASC" })
                })
                .collect::<Vec<_>>();
            sort.push("rowid".into());
            let mut stmt = db.prepare(&format!(
                "SELECT rowid FROM data ORDER BY {}",
                sort.join(",")
            ))?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                index.push(row.get::<_, i64>(0)? as u64 - 1)?;
            }
        }
        index.finish()
    }
}

/// A projected cursor for the SQL engine and direct search.
pub struct Scan {
    source: Arc<Source>,
    cancel: CancellationToken,
    text: String,
    filters: Vec<Filter>,
    columns: Vec<usize>,
    pub slot: Vec<usize>,
    batch: std::vec::IntoIter<Row>,
    position: usize,
}

impl Scan {
    pub fn new(
        source: Arc<Source>,
        query: &Query,
        columns: &[usize],
        cancel: &CancellationToken,
    ) -> Self {
        let width = source.schema.columns.len();
        let mut slot = vec![usize::MAX; width];
        let mut needed = vec![!query.text.is_empty(); width];
        for id in columns
            .iter()
            .copied()
            .chain(query.filters.iter().map(|f| f.column))
        {
            needed[id] = true;
        }
        let mut projection = Vec::new();
        for (id, need) in needed.into_iter().enumerate() {
            if need {
                slot[id] = projection.len();
                projection.push(id);
            }
        }
        let mut filters = query.filters.clone();
        for filter in &mut filters {
            filter.column = slot[filter.column];
        }
        Self {
            source,
            cancel: cancel.clone(),
            text: query.text.clone(),
            filters,
            columns: projection,
            slot,
            batch: Vec::new().into_iter(),
            position: 0,
        }
    }

    pub fn advance(&mut self) -> Result<Option<(usize, Row)>> {
        while self.position < self.source.schema.total {
            if self.batch.len() == 0 {
                check(&self.cancel)?;
                let columns = (self.columns.len() < self.source.schema.columns.len())
                    .then_some(self.columns.as_slice());
                // Amortize the cost of opening Parquet dictionaries, while
                // keeping a wide projection small even for a single row group.
                let goal = if matches!(self.source.storage, crate::source::Storage::Parquet(_)) {
                    16_384
                } else {
                    BATCH
                };
                let mut batch = goal.min((BATCH_CELLS / self.columns.len().max(1)).max(1));
                if let crate::source::Storage::Text(reader) = &self.source.storage {
                    batch = reader.batch(self.position, batch)?;
                }
                self.batch = self
                    .source
                    .page(self.position, batch, columns, &self.cancel)?
                    .into_iter();
            }
            let row = self
                .batch
                .next()
                .context("This file changed while reading. Reload it to continue.")?;
            let id = self.position;
            self.position += 1;
            if self.filters.iter().all(|filter| {
                row[filter.column]
                    .as_ref()
                    .is_some_and(|s| contains(s, &filter.value))
            }) && (self.text.is_empty() || row.iter().flatten().any(|s| contains(s, &self.text)))
            {
                return Ok(Some((id, row)));
            }
        }
        Ok(None)
    }
}

fn contains(haystack: &str, needle: &str) -> bool {
    if haystack.contains(needle) {
        return true;
    }
    if !haystack.is_ascii() || !needle.is_ascii() {
        return haystack.to_lowercase().contains(needle);
    }
    if haystack.len() < needle.len() || !needle.bytes().any(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    let first = needle.as_bytes()[0];
    let bytes = haystack.as_bytes();
    memchr::memchr2_iter(first, first.to_ascii_uppercase(), bytes)
        .take_while(|&i| i + needle.len() <= bytes.len())
        .any(|i| bytes[i..i + needle.len()].eq_ignore_ascii_case(needle.as_bytes()))
}
