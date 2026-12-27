//! Compare model revisions with optional measurements from the solid engine.
use crate::{Cache, analyze::mass};
use anyhow::Result;
pub use helix_cad_schema::revise::{Difference, number, set};

pub fn compare(before: &str, after: &str) -> Result<Vec<Difference>> {
    helix_cad_schema::revise::compare_with(before, after, |model| {
        let built = model.build(&Cache::default()).ok()?;
        Some(
            model
                .parts
                .iter()
                .zip(built)
                .map(|(part, body)| {
                    let mesh = body.mesh;
                    let grams = mass(part, mesh.solid().volume, mesh.area());
                    let size = mesh.bounds().size().map(|v| format!("{v:.1}")).join(" × ");
                    format!("{size} mm, {grams:.1} g, ")
                })
                .collect(),
        )
    })
}
