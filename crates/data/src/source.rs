//! The viewer and SQLite virtual table share the same projected page readers.
use crate::{Request, Row, Schema, check, parquet::Parquet, sqlite, text::Text, types};
use anyhow::{Result, ensure};
use std::path::Path;
use tokio_util::sync::CancellationToken;

pub struct Source {
    pub schema: Schema,
    pub(crate) storage: Storage,
}

pub(crate) enum Storage {
    Text(Text),
    Database(sqlite::Database),
    Parquet(Box<Parquet>),
}

impl Source {
    pub fn open(
        path: &Path,
        format: &str,
        request: &Request,
        cancel: &CancellationToken,
    ) -> Result<Self> {
        let preview = request.preview.then_some(request.limit.unwrap_or(120));
        match format {
            "sqlite" => sqlite::open(path, request, cancel),
            "parquet" => {
                let reader = Parquet::open(path, cancel)?;
                let mut columns = reader.columns.clone();
                types::unique(&mut columns);
                let schema = Schema {
                    columns,
                    types: reader.types.clone(),
                    total: reader.total,
                    table: "data".into(),
                    tables: vec!["data".into()],
                    ..Schema::default()
                };
                Ok(Self {
                    storage: Storage::Parquet(Box::new(reader)),
                    schema,
                })
            }
            _ => {
                let (text, schema) = Text::open(path, format, request.header, preview, cancel)?;
                Ok(Self {
                    storage: Storage::Text(text),
                    schema,
                })
            }
        }
    }

    pub fn weight(&self) -> usize {
        let payload = match &self.storage {
            Storage::Text(reader) => reader.weight(),
            Storage::Parquet(reader) => reader.weight(),
            Storage::Database(reader) => reader.weight(),
        };
        payload + self.schema.weight()
    }

    pub fn page(
        &self,
        start: usize,
        limit: usize,
        projection: Option<&[usize]>,
        cancel: &CancellationToken,
    ) -> Result<Vec<Row>> {
        check(cancel)?;
        let count = limit.min(self.schema.total.saturating_sub(start));
        if count == 0 {
            return Ok(Vec::new());
        }
        if let Some(columns) = projection
            && columns.is_empty()
        {
            return Ok(vec![Vec::new(); count]);
        }
        let rows = match &self.storage {
            Storage::Parquet(reader) => match projection {
                Some(columns) => reader.projected_page(start, count, columns, cancel)?,
                None => reader.page(start, count, cancel)?,
            },
            Storage::Text(reader) => {
                reader.page(start, count, self.schema.columns.len(), projection, cancel)?
            }
            Storage::Database(reader) => {
                reader.page(start, count, &self.schema.columns, projection, cancel)?
            }
        };
        ensure!(
            rows.len() == count,
            "This file changed while reading. Reload it to continue."
        );
        Ok(rows)
    }

    pub fn take(&self, rows: &[usize], cancel: &CancellationToken) -> Result<Vec<Row>> {
        check(cancel)?;
        match &self.storage {
            Storage::Text(reader) => reader.take(rows, self.schema.columns.len(), cancel),
            Storage::Database(reader) => reader.take(rows, cancel),
            Storage::Parquet(reader) => reader.take(rows, cancel),
        }
    }
}

impl Schema {
    fn weight(&self) -> usize {
        self.table.capacity()
            + [&self.columns, &self.types, &self.tables, &self.warnings]
                .iter()
                .map(|values| {
                    values.capacity() * size_of::<String>()
                        + values.iter().map(String::capacity).sum::<usize>()
                })
                .sum::<usize>()
    }
}
