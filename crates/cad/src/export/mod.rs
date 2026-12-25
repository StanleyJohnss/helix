//! Evaluated parts to interchange files. The same input gives the same bytes.
mod glb;
mod pack;
mod step;
mod stl;
mod threemf;

pub use glb::glb;
use pack::layout;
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

/// The formats a model can be written in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Stl,
    ThreeMf,
    Step,
    Glb,
}

impl Format {
    pub fn parse(name: &str) -> Result<Self> {
        Ok(
            match name.trim_start_matches('.').to_ascii_lowercase().as_str() {
                "stl" => Self::Stl,
                "3mf" => Self::ThreeMf,
                "step" | "stp" => Self::Step,
                "glb" => Self::Glb,
                _ => anyhow::bail!("Export as stl, 3mf, step or glb."),
            },
        )
    }
}

/// A file, and for STEP each part's id and fidelity.
pub struct Written {
    pub bytes: Vec<u8>,
    pub parts: Vec<(String, Fidelity)>,
}

/// Part `only`, or the whole model as assembled. Printed formats leave out
/// bought parts and, if there is a `bed`, lay the others out on it, each with
/// the side down that prints best.
pub fn write(
    model: &crate::Model,
    built: &[crate::Built],
    format: Format,
    only: Option<usize>,
    bed: Option<&Bed>,
) -> Result<Written> {
    let printed = matches!(format, Format::Stl | Format::ThreeMf);
    let bed = bed.filter(|_| printed && only.is_none());
    let chosen = (0..built.len())
        .filter(|&i| only.map_or(!(printed && model.parts[i].bought), |only| only == i))
        .collect::<Vec<_>>();
    let poses = model.poses();
    let turned = bed.map(|_| {
        let turn = |&i: &usize| built[i].mesh.moved(&lying(&built[i].mesh));
        chosen.iter().map(turn).collect::<Vec<_>>()
    });
    let mut items = (chosen.iter().enumerate())
        .map(|(n, &i)| Item {
            id: &model.parts[i].id,
            name: &model.parts[i].name,
            mesh: turned.as_ref().map_or(&built[i].mesh, |t| &t[n]),
            pose: if only.is_some() {
                Pose::IDENTITY
            } else {
                poses[i]
            },
            material: &model.parts[i].material,
            brep: (format == Format::Step).then(|| exact(&built[i])).flatten(),
        })
        .collect::<Vec<_>>();
    if let Some(bed) = bed {
        let places = layout(&items, bed)?;
        for (item, pose) in items.iter_mut().zip(places) {
            item.pose = pose;
        }
    }
    let bytes = match format {
        Format::Stl => stl(&items)?,
        Format::Glb => glb(&items)?,
        Format::ThreeMf => threemf(&items, None)?,
        Format::Step => {
            let Step { bytes, parts } = step(&items, &model.title)?;
            return Ok(Written { bytes, parts });
        }
    };
    Ok(Written {
        bytes,
        parts: vec![],
    })
}

/// `None` where the exact surfaces do not make a valid solid; STEP then gets
/// the triangles.
fn exact(built: &crate::Built) -> Option<meshbrep::Brep> {
    let brep =
        meshbrep::reconstruct(&built.body.as_ref()?.exact().ok()?, &Default::default()).ok()?;
    meshbrep::validate(&brep, 1e-6).is_valid().then_some(brep)
}

/// Turns the side that prints best to the bed.
fn lying(mesh: &Mesh) -> Pose {
    let up = crate::analyze::best_up(mesh, &Default::default());
    match up.map(|v| v as i32) {
        [1, _, _] => Pose::turn([0.0, -90.0, 0.0]),
        [-1, _, _] => Pose::turn([0.0, 90.0, 0.0]),
        [_, 1, _] => Pose::turn([90.0, 0.0, 0.0]),
        [_, -1, _] => Pose::turn([-90.0, 0.0, 0.0]),
        [_, _, -1] => Pose::turn([180.0, 0.0, 0.0]),
        _ => Pose::IDENTITY,
    }
}
