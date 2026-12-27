//! Office, text and spreadsheet files as addressable models. The caller owns
//! files, versions and permissions. This crate only turns bytes into models,
//! text, differences and new bytes. See docs/design/workspace/DESIGN.md.
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

pub mod address;
#[cfg(test)]
#[path = "../../../benches/hot_paths/documents.rs"]
mod benchmarks;
mod model;
mod package;
mod sheets;
mod slides;
mod text;
mod word;

pub use address::{Link, Location};

/// Bytes accepted for one document. Office packages expand further, so each
/// reader also bounds the unpacked size.
pub const LIMIT: u64 = 200 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Docx,
    Xlsx,
    Csv,
    Pptx,
    Text,
    Pdf,
    Image,
    /// A parametric `.hcad` model.
    Model,
    /// Triangles or solids from another program.
    Mesh,
    Other,
}

/// The viewer model plus images from the package, by name.
pub struct Opened {
    pub model: Value,
    pub media: BTreeMap<String, Vec<u8>>,
}

#[derive(Debug, Serialize)]
pub struct Excerpt {
    /// Text with a location at the start of each unit, ready for the model.
    pub text: String,
    /// Where to continue when the limit cut the document.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// Pages, blocks, slides, rows or lines in the whole document.
    pub total: usize,
}

#[derive(Debug, Serialize)]
pub struct Match {
    pub at: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Change {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub insert: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub delete: bool,
    /// `Some(Value::Null)` clears a cell.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub value: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<Vec<Value>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub find: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replace: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub all: bool,
}

fn present<'de, D: serde::Deserializer<'de>>(source: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(source).map(Some)
}

#[derive(Debug, Serialize)]
pub struct Difference {
    pub at: String,
    pub change: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// A short place name for people, such as "Budget · B2" or "Slide 3".
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revert: Option<Change>,
}

/// The contents decide, and the name settles text formats and CSV.
pub fn kind(path: &Path, bytes: &[u8]) -> Kind {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    // Some programs write a few bytes before the PDF header.
    let head = &bytes[..bytes.len().min(1024)];
    if bytes.starts_with(b"%PDF-")
        || (extension == "pdf" && head.windows(5).any(|part| part == b"%PDF-"))
    {
        return Kind::Pdf;
    }
    if bytes.starts_with(b"PK\x03\x04") {
        return match extension.as_str() {
            "docx" | "docm" | "dotx" => Kind::Docx,
            "xlsx" | "xlsm" | "xltx" => Kind::Xlsx,
            "pptx" | "pptm" | "potx" => Kind::Pptx,
            "3mf" => Kind::Mesh,
            _ => Kind::Other,
        };
    }
    let image = bytes.starts_with(b"\x89PNG")
        || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF8")
        || bytes.starts_with(b"II*\0")
        || bytes.starts_with(b"MM\0*")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
        || matches!(
            bytes.get(4..12),
            Some(b"ftypheic" | b"ftypheix" | b"ftypmif1" | b"ftypavif")
        );
    if image {
        return Kind::Image;
    }
    if ["stl", "3mf", "obj", "glb", "gltf", "step", "stp"].contains(&extension.as_str()) {
        return Kind::Mesh;
    }
    // Text written into a broken or empty Office file would only damage it.
    let packed = [
        "docx", "docm", "dotx", "xlsx", "xlsm", "xltx", "pptx", "pptm", "potx", "pdf",
    ];
    if packed.contains(&extension.as_str()) {
        return Kind::Other;
    }
    match extension.as_str() {
        "csv" | "tsv" if text::delimited(bytes) => Kind::Csv,
        "csv" | "tsv" => Kind::Other,
        "hcad" => Kind::Model,
        _ if text::decode(bytes).is_some() => Kind::Text,
        _ => Kind::Other,
    }
}

pub fn open(path: &Path, bytes: &[u8]) -> Result<Opened> {
    match kind(path, bytes) {
        Kind::Docx => word::open(bytes),
        Kind::Pptx => slides::open(bytes),
        Kind::Xlsx | Kind::Csv => sheets::open(path, bytes),
        Kind::Text => text::open(path, bytes),
        Kind::Model => model::open(bytes),
        _ => bail!("This format has no model."),
    }
}

/// `limit` is in bytes of returned text.
pub fn read(path: &Path, bytes: &[u8], at: Option<&Location>, limit: usize) -> Result<Excerpt> {
    match kind(path, bytes) {
        Kind::Docx => word::read(bytes, at, limit),
        Kind::Pptx => slides::read(bytes, at, limit),
        Kind::Xlsx | Kind::Csv => sheets::read(path, bytes, at, limit),
        Kind::Text | Kind::Model => text::read(bytes, at, limit),
        _ => bail!("Helix can't read text from this format."),
    }
}

/// Case-insensitive literal search. Each match has the narrowest location.
pub fn search(path: &Path, bytes: &[u8], query: &str, limit: usize) -> Result<Vec<Match>> {
    match kind(path, bytes) {
        Kind::Docx => word::search(bytes, query, limit),
        Kind::Pptx => slides::search(bytes, query, limit),
        Kind::Xlsx | Kind::Csv => sheets::search(path, bytes, query, limit),
        Kind::Text | Kind::Model => text::search(bytes, query, limit),
        _ => bail!("Helix can't search this format."),
    }
}

/// Applies every change or none.
pub fn edit(path: &Path, bytes: &[u8], changes: &[Change]) -> Result<Vec<u8>> {
    match kind(path, bytes) {
        Kind::Docx => word::edit(bytes, changes),
        Kind::Pptx => slides::edit(bytes, changes),
        Kind::Xlsx | Kind::Csv => sheets::edit(path, bytes, changes),
        Kind::Text => text::edit(bytes, changes),
        Kind::Model => model::edit(bytes, changes),
        _ => bail!("Helix can't edit this format."),
    }
}

/// Compare sources without building CAD geometry.
pub fn compare(path: &Path, before: &[u8], after: &[u8]) -> Result<Vec<Difference>> {
    compare_with_model(path, before, after, helix_cad_schema::revise::compare)
}

/// Service callers supply a model comparison that also measures the parts.
pub fn compare_with_model(
    path: &Path,
    before: &[u8],
    after: &[u8],
    compare_model: impl FnOnce(&str, &str) -> Result<Vec<helix_cad_schema::revise::Difference>>,
) -> Result<Vec<Difference>> {
    match kind(path, after) {
        Kind::Docx => word::compare(before, after),
        Kind::Pptx => slides::compare(before, after),
        Kind::Xlsx | Kind::Csv => sheets::compare(path, before, after),
        Kind::Text => text::compare(before, after),
        Kind::Model => model::compare(before, after, compare_model),
        _ => bail!("Helix can't compare versions of this format."),
    }
}

/// A new file. The extension of `path` picks the format. `images` resolves a
/// path named by the content to bytes.
pub fn create(
    path: &Path,
    content: &Value,
    images: &dyn Fn(&str) -> Result<Vec<u8>>,
) -> Result<Vec<u8>> {
    match path.extension().and_then(|e| e.to_str()) {
        Some("docx") => word::create(content, images),
        Some("pptx") => slides::create(content, images),
        Some("xlsx" | "csv" | "tsv") => sheets::create(path, content),
        Some("hcad") => model::create(content),
        _ => text::create(content),
    }
}

pub use sheets::Windows;

/// Further rows of a sheet, both ends included and counted from 1. To read many
/// of them keep a [`Windows`].
pub fn cells(path: &Path, bytes: &[u8], sheet: &str, from: usize, to: usize) -> Result<Value> {
    sheets::window(path, bytes, sheet, from, to)
}
