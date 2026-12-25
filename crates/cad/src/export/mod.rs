//! Evaluated parts to interchange files. The same input gives the same bytes.
mod glb;
mod pack;
mod step;
mod stl;
mod threemf;

pub use glb::glb;
pub use pack::{Bed, Placed, arrange};
pub use step::{Fidelity, Step, step};
pub use stl::stl;
pub use threemf::threemf;

use crate::{
    mesh::{Mesh, Pose, V, cross, dot},
    model::Material,
};
use anyhow::{Result, ensure};
use std::collections::HashSet;

/// One part of what is exported.
pub struct Item<'a> {
    pub id: &'a str,
    pub name: &'a str,
    /// In part coordinates, millimetres.
    pub mesh: &'a Mesh,
    /// Part to assembly. Pass the identity to export a part by itself.
    pub pose: Pose,
    pub material: &'a Material,
    /// The exact surfaces, used by STEP only.
    pub brep: Option<meshbrep::Brep>,
}

const PARTS: usize = 4096;
const TRIANGLES: usize = 20_000_000;

fn check(items: &[Item]) -> Result<()> {
    ensure!(!items.is_empty(), "There is nothing to export.");
    ensure!(items.len() <= PARTS, "Over {PARTS} parts to export.");
    let mut ids = HashSet::new();
    let mut triangles = 0;
    for item in items {
        let (id, mesh) = (item.id, item.mesh);
        ensure!(ids.insert(id), "Two parts are called \"{id}\".");
        ensure!(!mesh.triangles.is_empty(), "Part \"{id}\" is empty.");
        triangles += mesh.triangles.len();
        ensure!(
            triangles <= TRIANGLES,
            "Over {TRIANGLES} triangles to export."
        );
        ensure!(
            mesh.positions.iter().flatten().all(|x| x.abs() <= 1e9),
            "Part \"{id}\" has a coordinate that is not a usable number."
        );
        ensure!(
            mesh.triangles
                .iter()
                .flatten()
                .all(|&i| (i as usize) < mesh.positions.len()),
            "Part \"{id}\" has a triangle without its corners."
        );
        ensure!(
            rigid(&item.pose),
            "Part \"{id}\" has a pose that is not rigid."
        );
    }
    Ok(())
}

fn rigid(pose: &Pose) -> bool {
    let columns: [V; 3] = [0, 1, 2].map(|j| [0, 1, 2].map(|i| pose.0[i][j]));
    let unit = (0..3)
        .all(|i| (0..3).all(|j| (dot(columns[i], columns[j]) - f64::from(i == j)).abs() < 1e-6));
    unit && dot(columns[0], cross(columns[1], columns[2])) > 0.0
        && pose.0.iter().all(|row| row[3].abs() <= 1e9)
}

/// Triangles with three different corners; the others have no area and no
/// format accepts them.
fn triangles(mesh: &Mesh) -> impl Iterator<Item = (usize, [u32; 3])> {
    mesh.triangles
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, [a, b, c])| a != b && b != c && a != c)
}
