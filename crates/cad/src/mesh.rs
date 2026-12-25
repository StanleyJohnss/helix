//! The evaluated geometry of one part: a closed triangle mesh whose triangles
//! name the face they belong to, and what can be measured on it.
use meshbrep::Surface;
use serde::Serialize;
use std::collections::HashMap;

pub type V = [f64; 3];

pub fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn mul(a: V, s: f64) -> V {
    [a[0] * s, a[1] * s, a[2] * s]
}
pub fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub fn norm(a: V) -> f64 {
    dot(a, a).sqrt()
}
/// The unit vector, or zero for a vector without a direction.
pub fn unit(a: V) -> V {
    let n = norm(a);
    if n > 1e-300 {
        mul(a, 1.0 / n)
    } else {
        [0.0; 3]
    }
}

/// A rotation and a translation: `p ↦ R p + t`, rows `[R | t]`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Pose(pub [[f64; 4]; 3]);

impl Default for Pose {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Pose {
    pub const IDENTITY: Self = Self([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ]);

    pub fn shift(t: V) -> Self {
        let mut m = Self::IDENTITY;
        for (row, t) in m.0.iter_mut().zip(t) {
            row[3] = t;
        }
        m
    }

    /// About x, then y, then z, in degrees.
    pub fn turn(degrees: V) -> Self {
        let [x, y, z] = [0, 1, 2].map(|i| {
            let mut axis = [0.0; 3];
            axis[i] = 1.0;
            Self::about([0.0; 3], axis, degrees[i])
        });
        z.after(&y.after(&x))
    }

    /// About the unit `axis` through `origin`, in degrees. Right angles are exact.
    pub fn about(origin: V, axis: V, degrees: f64) -> Self {
        let (sin, cos) = sin_cos(degrees);
        let [x, y, z] = axis;
        let c = 1.0 - cos;
        let r = [
            [cos + x * x * c, x * y * c - z * sin, x * z * c + y * sin],
            [y * x * c + z * sin, cos + y * y * c, y * z * c - x * sin],
            [z * x * c - y * sin, z * y * c + x * sin, cos + z * z * c],
        ];
        let turned = [dot(r[0], origin), dot(r[1], origin), dot(r[2], origin)];
        let t = sub(origin, turned);
        Self([0, 1, 2].map(|i| [r[i][0], r[i][1], r[i][2], t[i]]))
    }

    /// `other` first, then `self`.
    pub fn after(&self, other: &Self) -> Self {
        Self([0, 1, 2].map(|i| {
            [0, 1, 2, 3].map(|j| {
                (0..3).map(|k| self.0[i][k] * other.0[k][j]).sum::<f64>()
                    + if j == 3 { self.0[i][3] } else { 0.0 }
            })
        }))
    }

    pub fn point(&self, p: V) -> V {
        self.0
            .map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3])
    }

    pub fn direction(&self, d: V) -> V {
        self.0.map(|r| r[0] * d[0] + r[1] * d[1] + r[2] * d[2])
    }

    /// The inverse of a rigid pose.
    pub fn inverse(&self) -> Self {
        let m = &self.0;
        let t = [m[0][3], m[1][3], m[2][3]];
        Self([0, 1, 2].map(|i| {
            let column = [m[0][i], m[1][i], m[2][i]];
            [column[0], column[1], column[2], -dot(column, t)]
        }))
    }
}

/// Sine and cosine of degrees, exact at multiples of 90.
pub fn sin_cos(degrees: f64) -> (f64, f64) {
    let turns = degrees.rem_euclid(360.0);
    match turns {
        0.0 => (0.0, 1.0),
        90.0 => (1.0, 0.0),
        180.0 => (0.0, -1.0),
        270.0 => (-1.0, 0.0),
        _ => turns.to_radians().sin_cos(),
    }
}

/// A connected or repeated region that lies on one surface.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    /// Unique in the part, such as `hook.top`: what `face=` in a link names.
    pub label: String,
    /// The exact surface. `Surface::Faceted` when there is none.
    pub surface: Surface,
    pub area: f64,
    pub center: V,
    /// The area-weighted mean normal; short for a curved face.
    pub normal: V,
}

/// Triangles run counter-clockwise seen from outside.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub positions: Vec<V>,
    pub triangles: Vec<[u32; 3]>,
    /// For each triangle, an index into `faces`.
    pub face: Vec<u32>,
    pub faces: Vec<Face>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Bounds {
    pub min: V,
    pub max: V,
}

impl Bounds {
    pub fn of(points: impl IntoIterator<Item = V>) -> Option<Self> {
        points.into_iter().fold(None, |b: Option<Self>, p| {
            let b = b.unwrap_or(Self { min: p, max: p });
            Some(Self {
                min: [0, 1, 2].map(|i| b.min[i].min(p[i])),
                max: [0, 1, 2].map(|i| b.max[i].max(p[i])),
            })
        })
    }

    pub fn size(&self) -> V {
        sub(self.max, self.min)
    }

    pub fn center(&self) -> V {
        mul(add(self.max, self.min), 0.5)
    }
}

/// Volume, centroid and the inertia tensor about the centroid at density 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Solid {
    pub volume: f64,
    pub center: V,
    pub inertia: [[f64; 3]; 3],
}

impl Mesh {
    pub fn corners(&self, triangle: usize) -> [V; 3] {
        self.triangles[triangle].map(|i| self.positions[i as usize])
    }

    /// Twice the area, along the outward normal.
    pub fn span(&self, triangle: usize) -> V {
        let [a, b, c] = self.corners(triangle);
        cross(sub(b, a), sub(c, a))
    }

    pub fn bounds(&self) -> Bounds {
        Bounds::of(self.positions.iter().copied()).unwrap_or_default()
    }

    pub fn area(&self) -> f64 {
        (0..self.triangles.len())
            .map(|t| norm(self.span(t)) / 2.0)
            .sum()
    }

    pub fn solid(&self) -> Solid {
        // Measured from the middle of the box, so that distance from the
        // origin costs no precision.
        let middle = self.bounds().center();
        let (mut volume, mut first, mut second) = (0.0, [0.0; 3], [[0.0; 3]; 3]);
        for t in 0..self.triangles.len() {
            let p = self.corners(t).map(|p| sub(p, middle));
            let det = dot(p[0], cross(p[1], p[2]));
            volume += det / 6.0;
            let sum = add(add(p[0], p[1]), p[2]);
            for i in 0..3 {
                first[i] += det * sum[i] / 24.0;
                for j in 0..3 {
                    let products: f64 = p.iter().map(|p| p[i] * p[j]).sum();
                    second[i][j] += det * (sum[i] * sum[j] + products) / 120.0;
                }
            }
        }
        if volume.abs() < 1e-12 {
            return Solid::default();
        }
        let center = mul(first, 1.0 / volume);
        let mut spread = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                spread[i][j] = second[i][j] - volume * center[i] * center[j];
            }
        }
        let trace = spread[0][0] + spread[1][1] + spread[2][2];
        let mut inertia = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                inertia[i][j] = if i == j { trace } else { 0.0 } - spread[i][j];
            }
        }
        Solid {
            volume,
            center: add(center, middle),
            inertia,
        }
    }

    /// Edges not shared by exactly two triangles in opposite directions. A
    /// closed, consistently oriented mesh has none.
    pub fn open_edges(&self) -> usize {
        let mut seen: HashMap<[u32; 2], u32> = HashMap::with_capacity(self.triangles.len() * 3);
        for t in &self.triangles {
            for i in 0..3 {
                *seen.entry([t[i], t[(i + 1) % 3]]).or_default() += 1;
            }
        }
        seen.iter()
            .filter(|(e, n)| **n != 1 || seen.get(&[e[1], e[0]]) != Some(&1))
            .count()
    }

    /// For each triangle the number of its connected piece, and their count.
    pub fn pieces(&self) -> (Vec<u32>, usize) {
        let mut parent: Vec<u32> = (0..self.positions.len() as u32).collect();
        fn root(parent: &mut [u32], mut i: u32) -> u32 {
            while parent[i as usize] != i {
                parent[i as usize] = parent[parent[i as usize] as usize];
                i = parent[i as usize];
            }
            i
        }
        for t in &self.triangles {
            let a = root(&mut parent, t[0]);
            for &v in &t[1..] {
                let b = root(&mut parent, v);
                parent[b as usize] = a;
            }
        }
        let mut names = HashMap::new();
        let piece = self
            .triangles
            .iter()
            .map(|t| {
                let r = root(&mut parent, t[0]);
                let next = names.len() as u32;
                *names.entry(r).or_insert(next)
            })
            .collect();
        (piece, names.len())
    }

    pub fn moved(&self, pose: &Pose) -> Self {
        let mut out = self.clone();
        for p in &mut out.positions {
            *p = pose.point(*p);
        }
        for f in &mut out.faces {
            f.center = pose.point(f.center);
            f.normal = pose.direction(f.normal);
            f.surface = meshbrep::primitives::Transform(pose.0).surface(&f.surface);
        }
        out
    }

    pub fn find(&self, label: &str) -> Option<u32> {
        self.faces
            .iter()
            .position(|f| f.label == label)
            .map(|i| i as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn tetrahedron(at: V) -> Mesh {
        Mesh {
            positions: [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]
                .map(|p| add(p, at))
                .to_vec(),
            triangles: vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
            face: vec![0; 4],
            faces: vec![],
        }
    }

    #[test]
    fn measures_a_solid_far_from_the_origin() {
        let solid = tetrahedron([1e4, -1e4, 5e3]).solid();
        assert!((solid.volume - 1.0 / 6.0).abs() < 1e-12);
        assert!((solid.center[0] - 1e4 - 0.25).abs() < 1e-9);
        // The textbook value for this tetrahedron about its centroid.
        assert!((solid.inertia[0][0] - 1.0 / 80.0).abs() < 1e-9);
        assert!((solid.inertia[0][1] - 1.0 / 480.0).abs() < 1e-9);
    }

    #[test]
    fn finds_holes_and_pieces() {
        let mut mesh = tetrahedron([0.0; 3]);
        assert_eq!((mesh.open_edges(), mesh.pieces().1), (0, 1));
        let other = tetrahedron([5.0; 3]);
        mesh.positions.extend(other.positions);
        mesh.triangles
            .extend(other.triangles.iter().map(|t| t.map(|i| i + 4)));
        assert_eq!(mesh.pieces().1, 2);
        mesh.triangles.pop();
        assert_eq!(mesh.open_edges(), 3);
    }

    #[test]
    fn poses_compose_and_invert() {
        let pose = Pose::shift([1.0, 2.0, 3.0]).after(&Pose::turn([90.0, 0.0, 90.0]));
        assert_eq!(pose.point([0.0, 0.0, 1.0]), [2.0, 2.0, 3.0]);
        let back = pose.inverse().after(&pose);
        assert_eq!(back, Pose::IDENTITY);
        let hinge = Pose::about([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 180.0);
        assert_eq!(hinge.point([2.0, 0.0, 0.0]), [0.0, 0.0, 0.0]);
    }
}
