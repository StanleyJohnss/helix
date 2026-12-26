//! Data Studio's read-only file readers and query engine.

use std::path::Path;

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
