//! Parts made the way the kernel makes them: `meshbrep` primitives, Manifold
//! booleans, and the exact solid rebuilt from the tags.
#![allow(dead_code)]

use helix_cad::{
    export::Item,
    mesh::{Face, Mesh, Pose},
    model::{Material, materials},
};
use manifold_rust::{
    manifold::Manifold,
    types::{MeshGL64, OpType},
};
use meshbrep::{Brep, Surface, TaggedMesh, primitives, primitives::Transform};
use std::collections::HashMap;

pub type V = [f64; 3];

pub fn manifold(p: &TaggedMesh, table: &mut Vec<Surface>) -> Manifold {
    let offset = table.len() as u64;
    table.extend(p.surfaces.iter().cloned());
    let m = Manifold::from_mesh_gl64(&MeshGL64 {
        num_prop: 3,
        vert_properties: p.positions.iter().flatten().copied().collect(),
        tri_verts: p.triangles.iter().flatten().map(|&i| i as u64).collect(),
        face_id: p
            .triangle_surface
            .iter()
            .map(|&s| s as u64 + offset)
            .collect(),
        run_index: vec![0, 3 * p.triangles.len() as u64],
        run_original_id: vec![Manifold::reserve_ids(1)],
        ..Default::default()
    });
    assert_eq!(m.status(), manifold_rust::types::Error::NoError);
    m
}

pub struct Solid {
    pub mesh: Mesh,
    pub brep: Brep,
}

pub fn solid(m: &Manifold, table: Vec<Surface>) -> Solid {
    let gl = m.get_mesh_gl64(-1);
    let tagged = TaggedMesh {
        positions: gl
            .vert_properties
            .chunks(gl.num_prop as usize)
            .map(|c| [c[0], c[1], c[2]])
            .collect(),
        triangles: gl
            .tri_verts
            .chunks(3)
            .map(|c| [c[0] as u32, c[1] as u32, c[2] as u32])
            .collect(),
        triangle_surface: gl.face_id.iter().map(|&f| f as u32).collect(),
        surfaces: table,
    };
    let brep = meshbrep::reconstruct(&tagged, &meshbrep::Options::default()).unwrap();
    assert!(meshbrep::validate(&brep, 1e-6).is_valid());
    let faces = tagged
        .surfaces
        .iter()
        .enumerate()
        .map(|(i, s)| Face {
            label: format!("f{i}"),
            surface: s.clone(),
            area: 0.0,
            center: [0.0; 3],
            normal: [0.0; 3],
        })
        .collect();
    let mesh = Mesh {
        positions: tagged.positions,
        triangles: tagged.triangles,
        face: tagged.triangle_surface,
        faces,
    };
    Solid { mesh, brep }
}

fn cuboid(size: V, at: V, table: &mut Vec<Surface>) -> Manifold {
    manifold(&primitives::cuboid(size, &Transform::translate(at)), table)
}

fn cylinder(h: f64, r: f64, at: V, turn: f64, table: &mut Vec<Surface>) -> Manifold {
    let t = Transform::translate(at).then_after(&Transform::rotate([0.0, 0.0, turn]));
    manifold(&primitives::frustum(h, r, r, 64, &t), table)
}

/// A 20 × 20 × 10 block, its four upright edges rounded at r = 3, with a
/// Ø8 bore. The exact volume is 3640 − 70π.
pub fn bored() -> Solid {
    let mut t = vec![];
    let mut body = cuboid([20.0, 20.0, 10.0], [0.0; 3], &mut t);
    for (x, y, a) in [
        (17.0, 17.0, 0.0),
        (3.0, 17.0, 90.0),
        (3.0, 3.0, 180.0),
        (17.0, 3.0, 270.0),
    ] {
        let m = Transform::translate([x, y, -1.0]).then_after(&Transform::rotate([0.0, 0.0, a]));
        let corner = manifold(&primitives::cuboid([4.0, 4.0, 12.0], &m), &mut t);
        let round = cylinder(12.0, 3.0, [x, y, -1.0], a, &mut t);
        body = body.boolean(&corner.boolean(&round, OpType::Subtract), OpType::Subtract);
    }
    let bore = cylinder(12.0, 4.0, [10.0, 10.0, -1.0], 0.0, &mut t);
    solid(&body.boolean(&bore, OpType::Subtract), t)
}
pub const BORED: f64 = 3640.0 - 70.0 * std::f64::consts::PI;

/// A cube with a spherical cavity: two shells, one a void.
pub fn hollow() -> Solid {
    let mut t = vec![];
    let cube = cuboid([20.0; 3], [-10.0; 3], &mut t);
    let ball = manifold(&primitives::sphere(5.0, 48, &Transform::IDENTITY), &mut t);
    solid(&cube.boolean(&ball, OpType::Subtract), t)
}
pub const HOLLOW: f64 = 8000.0 - 500.0 * std::f64::consts::PI / 3.0;

/// Ring, cone and two separate blocks: every surface kind.
pub fn assorted() -> Vec<Solid> {
    let mut t = vec![];
    let ring = manifold(
        &primitives::torus(10.0, 3.0, 64, 32, 360.0, &Transform::IDENTITY),
        &mut t,
    );
    let ring = solid(&ring, t);
    let mut t = vec![];
    let cone = manifold(
        &primitives::frustum(8.0, 6.0, 2.0, 64, &Transform::IDENTITY),
        &mut t,
    );
    let cone = solid(&cone, t);
    let mut t = vec![];
    let two = cuboid([4.0; 3], [0.0; 3], &mut t);
    let two = two.boolean(&cuboid([2.0; 3], [9.0, 0.0, 0.0], &mut t), OpType::Add);
    vec![ring, cone, solid(&two, t)]
}

pub fn material(id: &str) -> Material {
    materials()[id].clone()
}

pub fn item<'a>(id: &'a str, solid: &'a Solid, pose: Pose, material: &'a Material) -> Item<'a> {
    Item {
        id,
        name: id,
        mesh: &solid.mesh,
        pose,
        material,
        brep: Some(solid.brep.clone()),
    }
}

/// Signed volume by the divergence theorem.
pub fn volume(triangles: &[[V; 3]]) -> f64 {
    triangles
        .iter()
        .map(|[a, b, c]| {
            (a[0] * (b[1] * c[2] - b[2] * c[1])
                + a[1] * (b[2] * c[0] - b[0] * c[2])
                + a[2] * (b[0] * c[1] - b[1] * c[0]))
                / 6.0
        })
        .sum()
}

/// Edges without exactly one opposite partner, corners compared by value.
pub fn open(triangles: &[[V; 3]]) -> usize {
    let key = |p: V| p.map(|x| (x + 0.0).to_bits());
    let mut edges: HashMap<([u64; 3], [u64; 3]), i32> = HashMap::new();
    for t in triangles {
        for i in 0..3 {
            let (a, b) = (key(t[i]), key(t[(i + 1) % 3]));
            if a < b {
                *edges.entry((a, b)).or_default() += 1;
            } else {
                *edges.entry((b, a)).or_default() -= 1;
            }
        }
    }
    edges.values().filter(|n| **n != 0).count()
}

pub fn corners(mesh: &Mesh, pose: &Pose) -> Vec<[V; 3]> {
    (0..mesh.triangles.len())
        .map(|t| mesh.corners(t).map(|p| pose.point(p)))
        .collect()
}

#[track_caller]
pub fn close(a: f64, b: f64, relative: f64) {
    assert!((a - b).abs() <= relative * b.abs(), "{a} is not {b}");
}
