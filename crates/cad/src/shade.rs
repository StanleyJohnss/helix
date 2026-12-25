//! What a renderer needs: vertices split where the surface breaks, normals
//! from the exact surfaces, and the edges a drawing would show.
use crate::{
    mesh::{Mesh, V, add, dot, norm, unit},
    solid::normal_at,
};
use meshbrep::Surface;
use std::collections::HashMap;

/// Facets of a free surface that meet at less than this are one smooth skin.
const SMOOTH: f64 = 0.819; // cos 35°
/// A bend of the shading of more than this is drawn as an edge.
const CREASE: f64 = 0.966; // cos 15°

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shaded {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// For each vertex, the vertex of the mesh it came from.
    pub source: Vec<u32>,
    /// In the order of the mesh's triangles.
    pub triangles: Vec<[u32; 3]>,
    pub face: Vec<u32>,
    /// Pairs of vertices of the mesh.
    pub edges: Vec<[u32; 2]>,
}

impl Shaded {
    pub fn new(mesh: &Mesh) -> Self {
        let count = mesh.triangles.len();
        let spans: Vec<V> = (0..count).map(|t| mesh.span(t)).collect();
        let flat: Vec<V> = spans.iter().map(|s| unit(*s)).collect();
        // The triangles around each vertex.
        let mut start = vec![0u32; mesh.positions.len() + 1];
        for v in mesh.triangles.iter().flatten() {
            start[*v as usize + 1] += 1;
        }
        for i in 1..start.len() {
            start[i] += start[i - 1];
        }
        let mut next = start.clone();
        let mut around = vec![0u32; count * 3];
        for (t, corners) in mesh.triangles.iter().enumerate() {
            for v in corners {
                around[next[*v as usize] as usize] = t as u32;
                next[*v as usize] += 1;
            }
        }
        let normal = |t: usize, v: u32| -> V {
            let face = &mesh.faces[mesh.face[t] as usize];
            if let Surface::Plane { .. } = face.surface {
                return flat[t];
            }
            if let Some(n) = normal_at(&face.surface, mesh.positions[v as usize]) {
                let side = dot(n, flat[t]);
                return match side {
                    s if s > 0.2 => n,
                    s if s < -0.2 => n.map(|c| -c),
                    _ => flat[t],
                };
            }
            let near = &around[start[v as usize] as usize..start[v as usize + 1] as usize];
            let sum = near
                .iter()
                .map(|u| *u as usize)
                .filter(|u| mesh.face[*u] == mesh.face[t] && dot(flat[*u], flat[t]) > SMOOTH)
                .fold([0.0; 3], |sum, u| add(sum, spans[u]));
            if norm(sum) > 0.0 { unit(sum) } else { flat[t] }
        };
        let normals: Vec<[V; 3]> = (mesh.triangles.iter().enumerate())
            .map(|(t, corners)| corners.map(|v| normal(t, v)))
            .collect();

        let mut out = Self {
            face: mesh.face.clone(),
            ..Self::default()
        };
        let mut seen: HashMap<(u32, [i16; 3]), u32> = HashMap::with_capacity(count);
        for (corners, normals) in mesh.triangles.iter().zip(&normals) {
            out.triangles.push([0, 1, 2].map(|i| {
                let key = normals[i].map(|c| (c * 4096.0).round() as i16);
                *seen.entry((corners[i], key)).or_insert_with(|| {
                    out.positions
                        .push(mesh.positions[corners[i] as usize].map(|c| c as f32));
                    out.normals.push(normals[i].map(|c| c as f32));
                    out.source.push(corners[i]);
                    out.source.len() as u32 - 1
                })
            }));
        }

        let mut sides: Vec<([u32; 2], u32)> = Vec::with_capacity(count * 3);
        for (t, c) in mesh.triangles.iter().enumerate() {
            for i in 0..3 {
                let (a, b) = (c[i], c[(i + 1) % 3]);
                sides.push(([a.min(b), a.max(b)], t as u32));
            }
        }
        sides.sort_unstable();
        for pair in sides.as_chunks::<2>().0 {
            let [(edge, t), (other, u)] = *pair;
            if edge != other {
                break; // An open mesh; the kernel makes none.
            }
            let at = |t: u32, v: u32| {
                let t = t as usize;
                let i = mesh.triangles[t].iter().position(|c| *c == v).unwrap_or(0);
                normals[t][i]
            };
            if edge.iter().any(|v| dot(at(t, *v), at(u, *v)) < CREASE) {
                out.edges.push(edge);
            }
        }
        out
    }
}

/// What a point of the surface carries beside its shape: a stress and how far
/// it moves.
pub type Extra = [f32; 4];

impl Shaded {
    /// The bytes the viewer loads into one buffer, little endian:
    /// `HXM1`, the counts of vertices, triangles, edges and extras, then
    /// vertices (position, normal, source), triangles, the face of each
    /// triangle, edges as two positions and the extra of each vertex.
    pub fn pack(&self, mesh: &Mesh, extra: Option<&[Extra]>) -> Vec<u8> {
        let vertices = self.positions.len();
        let size = 20 + vertices * 44 + self.triangles.len() * 16 + self.edges.len() * 24;
        let mut out = Vec::with_capacity(size);
        out.extend(b"HXM1");
        let extras = extra.map_or(0, |_| vertices);
        for n in [vertices, self.triangles.len(), self.edges.len(), extras] {
            out.extend((n as u32).to_le_bytes());
        }
        let floats =
            |out: &mut Vec<u8>, v: &[f32]| v.iter().for_each(|x| out.extend(x.to_le_bytes()));
        for i in 0..vertices {
            floats(&mut out, &self.positions[i]);
            floats(&mut out, &self.normals[i]);
            out.extend(self.source[i].to_le_bytes());
        }
        for v in self.triangles.iter().flatten().chain(&self.face) {
            out.extend(v.to_le_bytes());
        }
        for v in self.edges.iter().flatten() {
            floats(&mut out, &mesh.positions[*v as usize].map(|c| c as f32));
        }
        if let Some(extra) = extra {
            for v in &self.source {
                floats(&mut out, &extra[*v as usize]);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes;

    #[test]
    fn a_cylinder_is_smooth_with_two_sharp_rims() {
        let mesh = shapes::frustum("rod", 10.0, 5.0, 5.0, 0.02)
            .unwrap()
            .mesh()
            .unwrap();
        let shaded = Shaded::new(&mesh);
        assert_eq!(shaded.triangles.len(), mesh.triangles.len());
        // Every vertex of the mesh lies on a rim and is needed twice.
        assert_eq!(shaded.positions.len(), mesh.positions.len() * 2);
        assert_eq!(shaded.edges.len(), mesh.positions.len());
        for (p, n) in shaded.positions.iter().zip(&shaded.normals) {
            let out = (p[0] * n[0] + p[1] * n[1]) / 5.0;
            assert!((out - 1.0).abs() < 1e-5 || n[2].abs() == 1.0);
        }
    }
}
