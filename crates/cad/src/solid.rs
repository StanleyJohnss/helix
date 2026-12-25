//! Closed solids. Manifold does the booleans on triangles; every triangle
//! carries the number of the primitive it came from and of its exact surface
//! there, and Manifold keeps both, with the primitive's transform, through
//! every later operation.
use crate::mesh::{self, Face, Mesh, Pose, V, add, cross, dot, mul, norm, sub, unit};
use anyhow::{Context, Result, bail, ensure};
use manifold_rust::{
    linalg::{Mat3x4, Vec3},
    manifold::Manifold,
    types::{Error, MeshGL64, OpType},
};
use meshbrep::{Surface, TaggedMesh};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

/// Triangles of one part.
pub const TRIANGLES: usize = 2_000_000;

/// Shorter edges are rounding, not shape.
const SHORT: f64 = 1e-6;

/// One exact surface of a primitive, in the primitive's own coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub label: Arc<str>,
    pub surface: Surface,
}

#[derive(Clone)]
pub struct Body {
    solid: Manifold,
    /// By the primitive's number.
    tags: Arc<BTreeMap<u32, Arc<Vec<Tag>>>>,
}

/// Triangles with the placed surface each one lies on.
struct Tagged {
    positions: Vec<V>,
    triangles: Vec<[u32; 3]>,
    /// By triangle, into `table`.
    names: Vec<u32>,
    table: Vec<(Arc<str>, Surface)>,
}

impl Tagged {
    /// Two cuts that should meet in a point can miss by 1e-7 mm. The edge
    /// between is no edge for STEP and vanishes in the floats of an STL.
    fn weld(&mut self) {
        let short = |t: &[u32; 3], i: usize| {
            let (a, b) = (t[i], t[(i + 1) % 3]);
            let d = sub(self.positions[a as usize], self.positions[b as usize]);
            (dot(d, d) < SHORT * SHORT).then_some((a, b))
        };
        let pairs: Vec<_> = (self.triangles.iter())
            .flat_map(|t| (0..3).filter_map(move |i| short(t, i)))
            .collect();
        if pairs.is_empty() {
            return;
        }
        let mut to: Vec<u32> = (0..self.positions.len() as u32).collect();
        let root = |to: &[u32], mut v: u32| {
            while to[v as usize] != v {
                v = to[v as usize];
            }
            v
        };
        for (a, b) in pairs {
            let (a, b) = (root(&to, a), root(&to, b));
            to[a.max(b) as usize] = a.min(b);
        }
        let mut index = vec![u32::MAX; to.len()];
        let mut out = Mesh::default();
        let mut names = vec![];
        for (t, name) in self.triangles.iter().zip(&self.names) {
            let t = t.map(|v| root(&to, v));
            if t[0] == t[1] || t[1] == t[2] || t[2] == t[0] {
                continue;
            }
            out.triangles.push(t.map(|v| {
                let i = &mut index[v as usize];
                if *i == u32::MAX {
                    *i = out.positions.len() as u32;
                    out.positions.push(self.positions[v as usize]);
                }
                *i
            }));
            names.push(*name);
        }
        // Closed comes first: a weld that would open the mesh is not made.
        if out.open_edges() == 0 {
            (self.positions, self.triangles, self.names) = (out.positions, out.triangles, names);
        }
    }
}

/// Collects the triangles of one primitive.
#[derive(Default)]
pub struct Builder {
    pub positions: Vec<V>,
    pub triangles: Vec<[u32; 3]>,
    pub tag: Vec<u32>,
    pub tags: Vec<Tag>,
}

impl Builder {
    pub fn vertex(&mut self, p: V) -> u32 {
        self.positions.push(p);
        self.positions.len() as u32 - 1
    }

    /// The number of this surface under this label.
    pub fn tag(&mut self, label: &str, surface: Surface) -> u32 {
        // Neighbours share a surface far more often than distant faces do.
        if let Some(i) = self
            .tags
            .iter()
            .rev()
            .take(64)
            .position(|t| *t.label == *label && t.surface == surface)
        {
            return (self.tags.len() - 1 - i) as u32;
        }
        self.tags.push(Tag {
            label: label.into(),
            surface,
        });
        self.tags.len() as u32 - 1
    }

    /// Skips a triangle that lost a corner.
    pub fn triangle(&mut self, a: u32, b: u32, c: u32, tag: u32) {
        if a != b && b != c && a != c {
            self.triangles.push([a, b, c]);
            self.tag.push(tag);
        }
    }

    pub fn quad(&mut self, a: u32, b: u32, c: u32, d: u32, tag: u32) {
        // The shorter diagonal gives the better shaped triangles.
        let p = |i: u32| self.positions[i as usize];
        if norm(sub(p(a), p(c))) <= norm(sub(p(b), p(d))) {
            self.triangle(a, b, c, tag);
            self.triangle(a, c, d, tag);
        } else {
            self.triangle(a, b, d, tag);
            self.triangle(b, c, d, tag);
        }
    }

    pub fn build(self) -> Result<Body> {
        ensure!(
            self.triangles.len() <= TRIANGLES,
            "The shape needs over {TRIANGLES} triangles."
        );
        ensure!(
            self.positions.iter().flatten().all(|v| v.is_finite()),
            "The shape has points without a finite position."
        );
        let id = Manifold::reserve_ids(1);
        let solid = Manifold::from_mesh_gl64(&MeshGL64 {
            num_prop: 3,
            vert_properties: self.positions.into_iter().flatten().collect(),
            tri_verts: self
                .triangles
                .iter()
                .flatten()
                .map(|&i| u64::from(i))
                .collect(),
            face_id: self.tag.iter().map(|&t| u64::from(t)).collect(),
            run_index: vec![0, 3 * self.triangles.len() as u64],
            run_original_id: vec![id],
            ..MeshGL64::default()
        });
        Body {
            solid,
            tags: Arc::new(BTreeMap::from([(id, Arc::new(self.tags))])),
        }
        .checked()
    }
}

/// `m` applied to a surface. Exact surfaces survive moves, turns, mirrors and
/// even scaling; under anything else only planes do.
pub fn place(surface: &Surface, m: &[[f64; 4]; 3]) -> Surface {
    if let Surface::BSpline(s) = surface {
        let mut s = s.clone();
        for p in s.control.iter_mut().flatten() {
            *p = Pose(*m).point(*p);
        }
        return Surface::BSpline(s);
    }
    let column = |j: usize| [m[0][j], m[1][j], m[2][j]];
    let (x, y, z) = (column(0), column(1), column(2));
    let point = |p: &V| Pose(*m).point(*p);
    if let Surface::Plane { origin, normal } = surface {
        // Normals follow the cofactor matrix.
        let n = add(
            add(mul(cross(y, z), normal[0]), mul(cross(z, x), normal[1])),
            mul(cross(x, y), normal[2]),
        );
        let n = if dot(x, cross(y, z)) < 0.0 {
            mul(n, -1.0)
        } else {
            n
        };
        return Surface::Plane {
            origin: point(origin),
            normal: unit(n),
        };
    }
    let s = norm(x);
    let same = |a: f64, b: f64| (a - b).abs() <= 1e-9 * s;
    if !(same(norm(y), s)
        && same(norm(z), s)
        && dot(x, y).abs() <= 1e-9 * s * s
        && dot(y, z).abs() <= 1e-9 * s * s
        && dot(z, x).abs() <= 1e-9 * s * s)
    {
        return Surface::Faceted;
    }
    let direction = |d: &V| unit(Pose(*m).direction(*d));
    match surface {
        Surface::Cylinder {
            origin,
            axis,
            radius,
        } => Surface::Cylinder {
            origin: point(origin),
            axis: direction(axis),
            radius: radius * s,
        },
        Surface::Cone { apex, axis, slope } => Surface::Cone {
            apex: point(apex),
            axis: direction(axis),
            slope: *slope,
        },
        Surface::Sphere { center, radius } => Surface::Sphere {
            center: point(center),
            radius: radius * s,
        },
        Surface::Torus {
            center,
            axis,
            major_radius,
            minor_radius,
        } => Surface::Torus {
            center: point(center),
            axis: direction(axis),
            major_radius: major_radius * s,
            minor_radius: minor_radius * s,
        },
        _ => Surface::Faceted,
    }
}

/// The outward direction of the surface at `p`, up to sign.
pub fn normal_at(surface: &Surface, p: V) -> Option<V> {
    let radial = |origin: V, axis: V| {
        let d = sub(p, origin);
        sub(d, mul(axis, dot(d, axis)))
    };
    let n = match surface {
        Surface::Plane { normal, .. } => *normal,
        Surface::Cylinder { origin, axis, .. } => radial(*origin, *axis),
        Surface::Cone { apex, axis, slope } => {
            let out = unit(radial(*apex, *axis));
            if out == [0.0; 3] {
                return None;
            }
            sub(out, mul(*axis, *slope))
        }
        Surface::Sphere { center, .. } => sub(p, *center),
        Surface::Torus {
            center,
            axis,
            major_radius,
            ..
        } => {
            let out = unit(radial(*center, *axis));
            sub(sub(p, *center), mul(out, *major_radius))
        }
        _ => return None,
    };
    let n = unit(n);
    (n != [0.0; 3]).then_some(n)
}

/// Equal surfaces have equal keys, wherever their origin point was chosen.
fn key(surface: &Surface) -> Option<Vec<i64>> {
    let q = |v: f64| (v * 1e5).round() as i64;
    // An axis and its opposite are the same line.
    let axis = |a: V| {
        let first = a.iter().copied().find(|v| v.abs() > 1e-6).unwrap_or(1.0);
        if first < 0.0 { mul(a, -1.0) } else { a }
    };
    let foot = |o: V, a: V| sub(o, mul(a, dot(o, a)));
    let mut out = vec![];
    match surface {
        Surface::Plane { origin, normal } => {
            out.push(0);
            out.extend(normal.map(q));
            out.push(q(dot(*origin, *normal)));
        }
        Surface::Cylinder {
            origin,
            axis: a,
            radius,
        } => {
            let a = axis(*a);
            out.push(1);
            out.extend(a.map(q));
            out.extend(foot(*origin, a).map(q));
            out.push(q(*radius));
        }
        Surface::Cone { apex, axis, slope } => {
            out.push(2);
            out.extend(apex.map(q));
            out.extend(axis.map(q));
            out.push(q(*slope));
        }
        Surface::Sphere { center, radius } => {
            out.push(3);
            out.extend(center.map(q));
            out.push(q(*radius));
        }
        Surface::Torus {
            center,
            axis: a,
            major_radius,
            minor_radius,
        } => {
            out.push(4);
            out.extend(center.map(q));
            out.extend(axis(*a).map(q));
            out.extend([q(*major_radius), q(*minor_radius)]);
        }
        _ => return None,
    }
    Some(out)
}

impl Body {
    pub fn empty() -> Self {
        Self {
            solid: Manifold::empty(),
            tags: Arc::default(),
        }
    }

    fn checked(self) -> Result<Self> {
        match self.solid.status() {
            Error::NoError => {}
            Error::NotManifold => {
                bail!("The shape is not a closed solid. Its outline probably crosses itself.")
            }
            other => bail!("The shape could not be built: {other:?}."),
        }
        ensure!(
            self.solid.num_tri() <= TRIANGLES,
            "The shape needs over {TRIANGLES} triangles."
        );
        Ok(self)
    }

    pub fn is_empty(&self) -> bool {
        self.solid.is_empty()
    }

    pub fn triangles(&self) -> usize {
        self.solid.num_tri()
    }

    pub fn volume(&self) -> f64 {
        self.solid.volume()
    }

    pub fn bounds(&self) -> mesh::Bounds {
        if self.is_empty() {
            return mesh::Bounds::default();
        }
        let b = self.solid.bounding_box();
        mesh::Bounds {
            min: [b.min.x, b.min.y, b.min.z],
            max: [b.max.x, b.max.y, b.max.z],
        }
    }

    pub fn transformed(&self, m: &[[f64; 4]; 3]) -> Result<Self> {
        if *m == Pose::IDENTITY.0 {
            return Ok(self.clone());
        }
        let column = |j: usize| Vec3::new(m[0][j], m[1][j], m[2][j]);
        Self {
            solid: self.solid.transform(&Mat3x4::from_cols(
                column(0),
                column(1),
                column(2),
                column(3),
            )),
            tags: self.tags.clone(),
        }
        .checked()
    }

    pub fn placed(&self, pose: &Pose) -> Result<Self> {
        self.transformed(&pose.0)
    }

    fn joined(solid: Manifold, parts: &[&Self]) -> Result<Self> {
        let mut tags = parts.first().map(|p| p.tags.clone()).unwrap_or_default();
        for p in parts.iter().skip(1) {
            if p.tags.keys().any(|k| !tags.contains_key(k)) {
                let all = Arc::make_mut(&mut tags);
                all.extend(p.tags.iter().map(|(k, v)| (*k, v.clone())));
            }
        }
        Self { solid, tags }.checked()
    }

    /// Bodies whose boxes stand apart are put side by side, which costs almost
    /// nothing; the rest are joined in pairs of similar size.
    pub fn union(parts: &[Self]) -> Result<Self> {
        let mut groups: Vec<(Vec<mesh::Bounds>, Vec<&Self>)> = vec![];
        let mut total = 0;
        for p in parts.iter().filter(|p| !p.is_empty()) {
            total += p.triangles();
            ensure!(
                total <= TRIANGLES * 2,
                "The shape needs too many triangles."
            );
            let b = p.bounds();
            let apart = |o: &mesh::Bounds| {
                (0..3).any(|i| b.min[i] > o.max[i] + 1e-6 || o.min[i] > b.max[i] + 1e-6)
            };
            // A few groups are enough: a chain of touching bodies needs two.
            match groups
                .iter_mut()
                .take(8)
                .find(|(boxes, _)| boxes.iter().all(apart))
            {
                Some((boxes, solids)) => {
                    boxes.push(b);
                    solids.push(p);
                }
                None => groups.push((vec![b], vec![p])),
            }
        }
        let mut layer = groups
            .into_iter()
            .map(|(_, bodies)| {
                if let [one] = bodies[..] {
                    return Ok(one.clone());
                }
                let solids: Vec<_> = bodies.iter().map(|b| b.solid.clone()).collect();
                Self::joined(Manifold::compose(&solids), &bodies)
            })
            .collect::<Result<Vec<_>>>()?;
        while layer.len() > 1 {
            layer = layer
                .chunks(2)
                .map(|pair| match pair {
                    [a, b] => a.combined(b, OpType::Add),
                    _ => Ok(pair[0].clone()),
                })
                .collect::<Result<_>>()?;
        }
        Ok(layer.pop().unwrap_or_else(Self::empty))
    }

    pub fn difference(&self, cut: &Self) -> Result<Self> {
        self.combined(cut, OpType::Subtract)
    }

    pub fn intersection(&self, other: &Self) -> Result<Self> {
        self.combined(other, OpType::Intersect)
    }

    /// A boolean without films. Faces that should be flush miss each other by
    /// rounding once a body was turned, and a sheet of 1e-15 mm stays between
    /// them. Such faces of `other` are first moved past those of `self`, by
    /// less than any STEP reader can see.
    fn combined(&self, other: &Self, op: OpType) -> Result<Self> {
        const PAST: f64 = 3e-7;
        if other.is_empty() || self.is_empty() {
            return match op {
                OpType::Intersect => Ok(Self::empty()),
                OpType::Add if self.is_empty() => Ok(other.clone()),
                _ => Ok(self.clone()),
            };
        }
        let (facing, way) = match op {
            OpType::Subtract => (1.0, PAST),
            OpType::Add => (-1.0, PAST),
            OpType::Intersect => (-1.0, -PAST),
        };
        let mine = self.planes();
        let mut flush = other.planes();
        flush.retain(|(o, n)| {
            mine.iter().any(|(p, m)| {
                dot(*n, *m) * facing > 1.0 - 1e-10 && dot(sub(*o, *p), *n).abs() < SHORT
            })
        });
        if !flush.is_empty() {
            // Faces that agree to the last bit are safe as they are.
            let (a, b) = (self.points(), other.points());
            flush.retain(|(o, n)| {
                let Some(axis) = (0..3).find(|i| n[*i].abs() == 1.0) else {
                    return true;
                };
                let mut on = (a.iter().chain(&b))
                    .map(|p| p[axis])
                    .filter(|v| (v - o[axis]).abs() < SHORT);
                let first = on.next();
                on.any(|v| Some(v) != first)
            });
        }
        if flush.is_empty() {
            return Self::joined(self.solid.boolean(&other.solid, op), &[self, other]);
        }
        let moved = other.solid.warp(|p| {
            let at = [p.x, p.y, p.z];
            for (o, n) in &flush {
                if dot(sub(at, *o), *n).abs() < SHORT {
                    p.x += n[0] * way;
                    p.y += n[1] * way;
                    p.z += n[2] * way;
                }
            }
        });
        Self::joined(self.solid.boolean(&moved, op), &[self, other])
    }

    fn points(&self) -> Vec<V> {
        let gl = self.solid.get_mesh_gl64(-1);
        let stride = (gl.num_prop as usize).max(3);
        (gl.vert_properties.chunks_exact(stride))
            .map(|p| [p[0], p[1], p[2]])
            .collect()
    }

    /// The planes of all faces: a point and the normal.
    fn planes(&self) -> Vec<(V, V)> {
        let gl = self.solid.get_mesh_gl64(-1);
        let mut out: Vec<(V, V)> = vec![];
        for run in 0..gl.run_original_id.len() {
            let Some(tags) = self.tags.get(&gl.run_original_id[run]) else {
                continue;
            };
            let m = pose(&gl, run);
            for tag in tags.iter() {
                if let Surface::Plane { .. } = &tag.surface
                    && let Surface::Plane { origin, normal } = place(&tag.surface, &m)
                    && !out.iter().rev().take(64).any(|(o, n)| {
                        dot(*n, normal) > 1.0 - 1e-12 && dot(sub(*o, origin), normal).abs() < 1e-9
                    })
                {
                    out.push((origin, normal));
                }
            }
        }
        out
    }

    pub fn hull(parts: &[Self], label: &str) -> Result<Self> {
        let all: Vec<_> = parts.iter().map(|p| p.solid.clone()).collect();
        Self::untagged(Manifold::hull_manifolds(&all), label)
    }

    /// The surface moved inwards by `t` everywhere, by a ball of facets.
    pub fn eroded(&self, t: f64, label: &str) -> Result<Self> {
        let ball = Manifold::sphere(t, 16);
        Self::untagged(self.solid.minkowski_difference(&ball), label)
    }

    /// The surface moved outwards by `t` everywhere, by a ball of facets.
    pub fn grown(&self, t: f64, label: &str) -> Result<Self> {
        let ball = Manifold::sphere(t, 16);
        Self::untagged(self.solid.minkowski_sum(&ball), label)
    }

    /// The same body with `prefix.` before every label.
    pub fn labelled(self, prefix: &str) -> Self {
        self.retagged(|t| t.label = format!("{prefix}.{}", t.label).into())
    }

    /// The same body with its curved surfaces taken as the facets they are.
    pub fn faceted(self) -> Self {
        self.retagged(|t| {
            if !matches!(t.surface, Surface::Plane { .. }) {
                t.surface = Surface::Faceted;
            }
        })
    }

    fn retagged(mut self, change: impl Fn(&mut Tag)) -> Self {
        let tags = self.tags.iter().map(|(id, tags)| {
            let mut tags = tags.as_ref().clone();
            tags.iter_mut().for_each(&change);
            (*id, Arc::new(tags))
        });
        self.tags = Arc::new(tags.collect());
        self
    }

    /// A new primitive from a mesh without exact surfaces.
    fn untagged(solid: Manifold, label: &str) -> Result<Self> {
        let gl = solid.get_mesh_gl64(-1);
        let stride = gl.num_prop as usize;
        let positions = gl
            .vert_properties
            .chunks_exact(stride.max(3))
            .map(|c| [c[0], c[1], c[2]])
            .collect();
        let mut b = Builder {
            positions,
            ..Builder::default()
        };
        let tag = b.tag(label, Surface::Faceted);
        for t in gl.tri_verts.as_chunks::<3>().0 {
            let t = [t[0] as u32, t[1] as u32, t[2] as u32];
            b.triangle(t[0], t[1], t[2], tag);
        }
        if b.triangles.is_empty() {
            return Ok(Self::empty());
        }
        b.build()
    }

    fn tagged(&self) -> Result<Tagged> {
        let gl = self.solid.get_mesh_gl64(-1);
        let mut table = vec![];
        let mut known: HashMap<(usize, u64), u32> = HashMap::new();
        let mut names = Vec::with_capacity(gl.tri_verts.len() / 3);
        for run in 0..gl.run_original_id.len() {
            let tags = self
                .tags
                .get(&gl.run_original_id[run])
                .context("A face lost the surface it came from.")?;
            let m = pose(&gl, run);
            let range = gl.run_index[run] as usize / 3..gl.run_index[run + 1] as usize / 3;
            for &face in &gl.face_id[range] {
                let name = match known.get(&(run, face)) {
                    Some(n) => *n,
                    None => {
                        let tag = tags
                            .get(face as usize)
                            .context("A face lost the surface it came from.")?;
                        table.push((tag.label.clone(), place(&tag.surface, &m)));
                        let n = table.len() as u32 - 1;
                        known.insert((run, face), n);
                        n
                    }
                };
                names.push(name);
            }
        }
        ensure!(
            names.len() * 3 == gl.tri_verts.len(),
            "Some faces have no surface."
        );
        let mut out = Tagged {
            positions: gl
                .vert_properties
                .chunks_exact((gl.num_prop as usize).max(3))
                .map(|c| [c[0], c[1], c[2]])
                .collect(),
            triangles: (gl.tri_verts.as_chunks::<3>().0.iter())
                .map(|t| t.map(|v| v as u32))
                .collect(),
            names,
            table,
        };
        out.weld();
        Ok(out)
    }

    pub fn mesh(&self) -> Result<Mesh> {
        let Tagged {
            positions,
            triangles,
            names,
            table,
        } = self.tagged()?;
        let mut mesh = Mesh {
            positions,
            triangles,
            ..Mesh::default()
        };
        // Pieces of one surface under one label are one face.
        let mut faces: HashMap<(Arc<str>, Vec<i64>), u32> = HashMap::new();
        let merged: Vec<u32> = table
            .iter()
            .enumerate()
            .map(|(i, (label, surface))| {
                let key = key(surface).unwrap_or_else(|| vec![-1, i as i64]);
                *faces.entry((label.clone(), key)).or_insert_with(|| {
                    mesh.faces.push(Face {
                        label: label.to_string(),
                        surface: surface.clone(),
                        area: 0.0,
                        center: [0.0; 3],
                        normal: [0.0; 3],
                    });
                    mesh.faces.len() as u32 - 1
                })
            })
            .collect();
        mesh.face = names.iter().map(|&n| merged[n as usize]).collect();
        for t in 0..mesh.triangles.len() {
            let span = mesh.span(t);
            let area = norm(span) / 2.0;
            let [a, b, c] = mesh.corners(t);
            let face = &mut mesh.faces[mesh.face[t] as usize];
            face.area += area;
            face.center = add(face.center, mul(add(add(a, b), c), area / 3.0));
            face.normal = add(face.normal, mul(span, 0.5));
        }
        for face in &mut mesh.faces {
            let by = 1.0 / face.area.max(1e-300);
            face.center = mul(face.center, by);
            face.normal = mul(face.normal, by);
        }
        number(&mut mesh.faces);
        Ok(mesh)
    }

    /// The input of `meshbrep`: exact surfaces where they are known.
    pub fn exact(&self) -> Result<TaggedMesh> {
        let t = self.tagged()?;
        Ok(TaggedMesh {
            positions: t.positions,
            triangles: t.triangles,
            triangle_surface: t.names,
            surfaces: t.table.into_iter().map(|(_, s)| s).collect(),
        })
    }
}

/// Where the primitive of a run was put.
fn pose(gl: &MeshGL64, run: usize) -> [[f64; 4]; 3] {
    gl.run_transform
        .get(run * 12..run * 12 + 12)
        .map_or(Pose::IDENTITY.0, |c| {
            [0, 1, 2].map(|i| [c[i], c[3 + i], c[6 + i], c[9 + i]])
        })
}

/// Labels that repeat get `~2`, `~3` in a fixed order: by position, so that
/// they do not depend on how the kernel stored the triangles.
fn number(faces: &mut [Face]) {
    let mut same: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, f) in faces.iter().enumerate() {
        same.entry(f.label.clone()).or_default().push(i);
    }
    let q = |v: f64| (v * 1e4).round() as i64;
    for list in same.values_mut().filter(|l| l.len() > 1) {
        list.sort_by_key(|&i| {
            let f = &faces[i];
            (f.center.map(q), f.normal.map(q), q(f.area))
        });
        for (n, &i) in list.iter().enumerate().skip(1) {
            faces[i].label = format!("{}~{}", faces[i].label, n + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flush_faces_leave_no_film_when_turned() {
        let pose = Pose::shift([3.3, 1.7, 0.1]).after(&Pose::turn([10.0, 20.0, 30.0]));
        let put = |b: Body| b.placed(&pose).unwrap();
        let plate = put(crate::shapes::cuboid("plate", [20.0, 20.0, 4.0]).unwrap());
        let rod = put(crate::shapes::frustum("rod", 4.0, 5.0, 5.0, 0.02).unwrap());
        let area = |b: &Body, label: &str| {
            let m = b.mesh().unwrap();
            assert_eq!((m.open_edges(), m.pieces().1), (0, 1));
            (m.faces.iter())
                .filter(|f| f.label.starts_with(label))
                .map(|f| f.area)
                .sum::<f64>()
        };
        let ring = plate.difference(&rod).unwrap();
        assert_eq!(area(&ring, "rod.top") + area(&ring, "rod.bottom"), 0.0);
        let exact = meshbrep::reconstruct(&ring.exact().unwrap(), &Default::default()).unwrap();
        let volume = meshbrep::measure(&exact).unwrap().volume;
        assert!((volume - (1600.0 - 100.0 * std::f64::consts::PI)).abs() < 1e-3);
        // Side by side and on top of each other.
        let shift = |v: V| plate.placed(&Pose::shift(pose.direction(v))).unwrap();
        let wide = Body::union(&[plate.clone(), shift([20.0, 0.0, 0.0])]).unwrap();
        assert!((area(&wide, "plate.left") + area(&wide, "plate.right") - 160.0).abs() < 1e-6);
        let tall = Body::union(&[plate.clone(), shift([0.0, 0.0, 4.0])]).unwrap();
        assert!((area(&tall, "plate.top") - 400.0).abs() < 1e-6);
        assert!(
            plate
                .intersection(&shift([0.0, 0.0, 4.0]))
                .unwrap()
                .volume()
                .abs()
                < 1e-9
        );
    }
}
