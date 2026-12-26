//! Recently visited files and filtered/sorted row indexes share one budget.
//! Never keep a file handle to an open SQLite connection in this cache.
use crate::{Request, index::Index, query::Query, source::Source};
use anyhow::Result;
use std::{
    collections::VecDeque,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const BUDGET: usize = 96 << 20;
const FILES: usize = 16;
const ORDERS: usize = 24;

#[derive(PartialEq, Eq, Clone)]
pub struct Key {
    pub path: PathBuf,
    pub revision: String,
    pub sql: Option<String>,
    table: Option<String>,
    header: Option<bool>,
}

impl Key {
    pub fn new(path: &Path, format: &str, request: &Request) -> Result<Self> {
        Ok(Self {
            path: path.to_owned(),
            revision: revision(path, format)?,
            table: request
                .table
                .clone()
                .filter(|name| format == "sqlite" && !name.is_empty()),
            header: request.header.filter(|_| matches!(format, "csv" | "tsv")),
            sql: request.sql.clone(),
        })
    }

    fn weight(&self) -> usize {
        self.path.capacity()
            + self.revision.capacity()
            + self.table.as_ref().map_or(0, String::capacity)
            + self.sql.as_ref().map_or(0, String::capacity)
    }
}

fn stamp(meta: &fs::Metadata) -> String {
    format!(
        "{}-{}-{}-{}-{}-{}-{}",
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec()
    )
}

pub(super) fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

pub fn revision(path: &Path, format: &str) -> Result<String> {
    let mut value = stamp(&fs::metadata(path)?);
    if format == "sqlite" {
        // Committed rows can be in the WAL while the main file is unchanged.
        if sidecar(path, "-shm").try_exists()? {
            value.push_str(":shm");
        }
        match fs::metadata(sidecar(path, "-wal")) {
            Ok(meta) => value.push_str(&format!(":{}", stamp(&meta))),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(value)
}

pub struct Loaded {
    pub data: Arc<Source>,
    pub id: u64,
}

struct Entry {
    key: Key,
    loaded: Arc<Loaded>,
    weight: usize,
    touched: Instant,
}

impl Entry {
    fn matches(&self, key: &Key) -> bool {
        let schema = &self.loaded.data.schema;
        self.key.path == key.path
            && self.key.revision == key.revision
            && self.key.sql == key.sql
            && (self.key.table == key.table
                || self.key.table.is_none() && key.table.as_ref() == schema.tables.first())
            && (self.key.header == key.header
                || self.key.header.is_none() && key.header == schema.header)
    }
}

struct Order {
    id: u64,
    query: Query,
    index: Arc<Index>,
    weight: usize,
}

#[derive(Default)]
pub struct Cache {
    files: VecDeque<Entry>,
    orders: VecDeque<Order>,
}

impl Cache {
    pub fn find(&mut self, key: &Key) -> Option<Arc<Loaded>> {
        let pos = self.files.iter().position(|entry| entry.matches(key))?;
        let mut entry = self.files.remove(pos)?;
        entry.touched = Instant::now();
        let data = entry.loaded.clone();
        self.files.push_front(entry);
        Some(data)
    }

    pub fn insert(&mut self, key: Key, loaded: Arc<Loaded>, refresh: bool) -> Arc<Loaded> {
        if let Some(prior) = self.find(&key)
            && (!refresh || prior.id > loaded.id)
        {
            return prior;
        }
        self.files.retain(|e| {
            e.key.path != key.path || e.key.revision == key.revision && !e.matches(&key)
        });
        let weight =
            key.weight() + loaded.data.weight() + size_of::<Loaded>() + size_of::<Source>() + 512;
        if weight <= BUDGET {
            self.files.push_front(Entry {
                key,
                loaded: loaded.clone(),
                weight,
                touched: Instant::now(),
            });
        }
        self.trim();
        loaded
    }

    pub fn order(&mut self, id: u64, query: &Query) -> Option<Arc<Index>> {
        let pos = self
            .orders
            .iter()
            .position(|order| order.id == id && &order.query == query)?;
        let order = self.orders.remove(pos)?;
        let index = order.index.clone();
        self.orders.push_front(order);
        Some(index)
    }

    pub fn keep(&mut self, id: u64, query: &Query, index: Arc<Index>) {
        self.orders.retain(|v| v.id != id || &v.query != query);
        let weight = query.weight() + index.weight() + 512;
        self.orders.push_front(Order {
            id,
            query: query.clone(),
            index,
            weight,
        });
        self.trim();
    }

    pub fn idle(&mut self, idle: Duration) -> bool {
        self.files.retain(|entry| entry.touched.elapsed() < idle);
        self.trim();
        self.files.is_empty()
    }

    pub fn close(&mut self, path: &Path) {
        self.files.retain(|entry| entry.key.path != path);
        self.trim();
    }

    fn trim(&mut self) {
        self.files.truncate(FILES);
        self.orders.truncate(ORDERS);
        let mut remaining = BUDGET;
        self.files.retain(|entry| {
            if entry.weight > remaining {
                return false;
            }
            remaining -= entry.weight;
            true
        });
        self.orders.retain(|order| {
            if order.weight > remaining
                || !self.files.iter().any(|entry| entry.loaded.id == order.id)
            {
                return false;
            }
            remaining -= order.weight;
            true
        });
    }
}
