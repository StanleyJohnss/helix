//! Parametric solids: the `.hcad` document, exact booleans, print checks,
//! exports, load and motion estimates, and pictures. The crate turns text
//! into geometry; the only files it reads are fonts.
use std::sync::{Mutex, MutexGuard};

pub mod analyze;
#[cfg(test)]
#[path = "../../../benches/hot_paths/cad.rs"]
mod benchmarks;
pub mod blend;
pub mod eval;
pub mod export;
pub use helix_cad_schema::{expr, fields, model};
pub mod features;
pub mod import;
pub mod mesh;
pub mod motion;
pub mod picture;
pub mod rays;
pub mod revise;
pub mod shade;
pub mod shapes;
pub mod sketch;
pub mod solid;
pub mod stress;
pub mod text;

/// How to write a `.hcad` file, for Astra.
pub const GUIDE: &str = include_str!("guide.md");

pub use eval::{Built, Cache};
pub use mesh::{Mesh, Pose};
pub use model::Model;

/// The geometry and font caches can be rebuilt from their sources. After a
/// panic, discard the entries and their accounting together under the lock.
fn lock_cache<T: Default>(cache: &Mutex<T>) -> MutexGuard<'_, T> {
    cache.lock().unwrap_or_else(|poisoned| {
        let mut entries = poisoned.into_inner();
        *entries = T::default();
        cache.clear_poison();
        entries
    })
}
