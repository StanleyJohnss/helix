//! Evaluate a parameter change from scratch. Export the already built assembly.
use crate::{Cache, Model, export, import};
use anyhow::Result;
use std::{collections::BTreeMap, hint::black_box};

#[path = "harness.rs"]
mod harness;

#[test]
#[ignore = "run with scripts/bench.sh"]
fn gearbox() -> Result<()> {
    let source = include_str!("../../crates/cad/examples/models/gearbox.hcad");
    let params = BTreeMap::from([("thick".to_owned(), 9.0)]);
    let evaluate = || {
        let model = Model::with(black_box(source), black_box(&params))?;
        let built = model.build(&Cache::default())?;
        Ok((model, built))
    };
    let (model, built) = evaluate()?;
    assert_eq!(built.len(), 4);
    assert!(built.iter().all(|b| b.mesh.open_edges() == 0));
    harness::measure("cad.evaluate.gearbox", 1, evaluate)?;

    let write = |format| export::write(black_box(&model), black_box(&built), format, None, None);
    let stl = || write(export::Format::Stl);
    let triangles: usize = built.iter().map(|b| b.mesh.triangles.len()).sum();
    assert_eq!(stl()?.bytes.len(), 84 + 50 * triangles);
    harness::measure("cad.stl.gearbox", 4, stl)?;
    let glb = || write(export::Format::Glb);
    assert!(glb()?.bytes.starts_with(b"glTF"));
    harness::measure("cad.glb.gearbox", 4, glb)?;

    // Include STEP parsing and tessellation, excluding the STEP writer.
    let step = write(export::Format::Step)?;
    let tessellate = || import::import(black_box(&step.bytes), import::Format::Step);
    let parts = tessellate()?;
    assert_eq!(parts.len(), built.len());
    assert!(parts.iter().all(|b| b.mesh.open_edges() == 0));
    harness::measure("cad.tessellate.gearbox_step", 1, tessellate)
}
