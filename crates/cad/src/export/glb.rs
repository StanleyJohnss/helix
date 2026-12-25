//! Binary glTF 2.0: a node per part under a root that turns Z-up millimetres
//! into glTF's Y-up metres.
use super::{Item, check, triangles};
use crate::{
    mesh::{Mesh, V, add, dot, unit},
    model::Material,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;

/// Normals are shared within a face while they stay this close (cos 40°).
const CREASE: f64 = 0.766;
/// Bounds the search at a vertex where very many normals meet.
const NORMALS_PER_CORNER: usize = 16;

pub fn glb(items: &[Item]) -> Result<Vec<u8>> {
    check(items)?;
    let mut bin: Vec<u8> = vec![];
    let (mut views, mut accessors, mut meshes) = (vec![], vec![], vec![]);
    let mut materials: Vec<&Material> = vec![];
    // The first node is the root, filled in once the parts are known.
    let mut nodes = vec![Value::Null];
    for item in items {
        let material = materials
            .iter()
            .position(|m| *m == item.material)
            .unwrap_or_else(|| {
                materials.push(item.material);
                materials.len() - 1
            });
        let (positions, normals, indices) = surface(item.mesh);
        let first = accessors.len();
        for data in [&positions, &normals] {
            views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": data.len() * 12, "target": 34962}));
            bin.extend(data.iter().flatten().flat_map(|x| x.to_le_bytes()));
            let mut accessor = json!({"bufferView": views.len() - 1, "componentType": 5126, "count": data.len(), "type": "VEC3"});
            if accessors.len() == first {
                let mut min = [f32::INFINITY; 3];
                let mut max = [f32::NEG_INFINITY; 3];
                for p in data.iter() {
                    for i in 0..3 {
                        min[i] = min[i].min(p[i]);
                        max[i] = max[i].max(p[i]);
                    }
                }
                accessor["min"] = json!(min);
                accessor["max"] = json!(max);
            }
            accessors.push(accessor);
        }
        views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": indices.len() * 4, "target": 34963}));
        bin.extend(indices.iter().flat_map(|x| x.to_le_bytes()));
        accessors.push(json!({"bufferView": views.len() - 1, "componentType": 5125, "count": indices.len(), "type": "SCALAR"}));
        meshes.push(json!({"name": item.name, "primitives": [{
            "attributes": {"POSITION": first, "NORMAL": first + 1},
            "indices": first + 2, "material": material, "mode": 4}]}));
        let m = item.pose.0;
        // Column-major.
        let matrix: Vec<f64> = (0..4)
            .flat_map(|c| [m[0][c], m[1][c], m[2][c], f64::from(c == 3)])
            .collect();
        nodes.push(
            json!({"name": item.name, "mesh": meshes.len() - 1, "matrix": matrix,
            "extras": {"id": item.id}}),
        );
    }
    // A quarter turn about X takes Z-up to Y-up; the scale takes mm to m.
    nodes[0] = json!({"name": "assembly",
        "matrix": [0.001, 0, 0, 0, 0, 0, -0.001, 0, 0, 0.001, 0, 0, 0, 0, 0, 1],
        "children": (1..nodes.len()).collect::<Vec<_>>()});
    let materials: Vec<Value> = materials
        .iter()
        .map(|m| {
            let [r, g, b] = m.color.map(linear);
            json!({"name": m.name, "pbrMetallicRoughness": {
                "baseColorFactor": [r, g, b, 1.0],
                "metallicFactor": m.metallic.clamp(0.0, 1.0),
                "roughnessFactor": m.roughness.clamp(0.0, 1.0)}})
        })
        .collect();
    let mut text = serde_json::to_vec(&json!({
        "asset": {"version": "2.0", "generator": "helix-cad"},
        "scene": 0, "scenes": [{"nodes": [0]}], "nodes": nodes, "meshes": meshes,
        "materials": materials, "accessors": accessors, "bufferViews": views,
        "buffers": [{"byteLength": bin.len()}]}))?;
    text.resize(text.len().next_multiple_of(4), b' ');
    bin.resize(bin.len().next_multiple_of(4), 0);
    let total = 12 + 8 + text.len() + 8 + bin.len();
    ensure!(
        u32::try_from(total).is_ok(),
        "The model is over 4 GB as GLB."
    );
    let mut out = b"glTF".to_vec();
    out.extend(2u32.to_le_bytes());
    out.extend((total as u32).to_le_bytes());
    for (kind, data) in [(b"JSON", &text), (b"BIN\0", &bin)] {
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(kind);
        out.extend(data);
    }
    Ok(out)
}

/// sRGB to the linear values glTF factors are in.
fn linear(c: f64) -> f64 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        libm::pow((c + 0.055) / 1.055, 2.4)
    }
}

type Buffers = (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<u32>);
/// The normals met at one corner of one face: the first, their sum, and the
/// vertex they became.
type Groups = Vec<(V, V, u32)>;

/// Vertices split where faces or creases meet, with smooth normals between.
fn surface(mesh: &Mesh) -> Buffers {
    // By vertex and face.
    let mut corners: HashMap<(u32, u32), Groups> = HashMap::new();
    let mut positions = vec![];
    let mut indices = vec![];
    for (t, triangle) in triangles(mesh) {
        let span = mesh.span(t);
        let normal = unit(span);
        let face = mesh.face.get(t).copied().unwrap_or(0);
        for v in triangle {
            let groups = corners.entry((v, face)).or_default();
            let near = groups.iter().position(|g| dot(g.0, normal) >= CREASE);
            let full = (groups.len() == NORMALS_PER_CORNER).then_some(0);
            let at = near.or(full).unwrap_or_else(|| {
                groups.push((normal, [0.0; 3], positions.len() as u32));
                positions.push(mesh.positions[v as usize].map(|x| x as f32));
                groups.len() - 1
            });
            groups[at].1 = add(groups[at].1, span);
            indices.push(groups[at].2);
        }
    }
    let mut normals = vec![[0.0, 0.0, 1.0]; positions.len()];
    for (first, sum, i) in corners.values().flatten() {
        // A sliver has no normal of its own; glTF wants unit ones.
        let n = [unit(*sum), *first, [0.0, 0.0, 1.0]]
            .into_iter()
            .find(|n| dot(*n, *n) > 0.5)
            .unwrap_or_default();
        normals[*i as usize] = n.map(|x| x as f32);
    }
    (positions, normals, indices)
}
