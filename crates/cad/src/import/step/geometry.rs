//! The surfaces and curves this reader knows, and their points.
use crate::mesh::{V, add, cross, dot, mul, sub, unit};
use std::f64::consts::TAU;

/// An orthonormal placement.
#[derive(Clone, Copy)]
pub(super) struct Frame {
    pub origin: V,
    pub x: V,
    pub y: V,
    pub z: V,
}

impl Frame {
    pub fn new(origin: V, z: V, x: V) -> Self {
        let z = unit(z);
        let mut x = unit(sub(x, mul(z, dot(x, z))));
        if dot(x, x) < 0.5 {
            let other = if z[0].abs() < 0.9 {
                [1.0, 0.0, 0.0]
            } else {
                [0.0, 1.0, 0.0]
            };
            x = unit(sub(other, mul(z, dot(other, z))));
        }
        Self {
            origin,
            x,
            y: cross(z, x),
            z,
        }
    }

    pub fn local(&self, p: V) -> V {
        let d = sub(p, self.origin);
        [dot(d, self.x), dot(d, self.y), dot(d, self.z)]
    }

    pub fn world(&self, p: V) -> V {
        add(
            add(self.origin, mul(self.x, p[0])),
            add(mul(self.y, p[1]), mul(self.z, p[2])),
        )
    }

    /// From this placement's coordinates to the file's.
    pub fn pose(&self) -> crate::mesh::Pose {
        let (x, y, z, t) = (self.x, self.y, self.z, self.origin);
        crate::mesh::Pose([0, 1, 2].map(|i| [x[i], y[i], z[i], t[i]]))
    }
}

#[derive(Clone, Copy)]
pub(super) enum Surface {
    Plane,
    Cylinder(f64),
    /// Radius at the placement, and its growth per unit of height.
    Cone(f64, f64),
    Sphere(f64),
    Torus(f64, f64),
}

impl Surface {
    /// Parameters of a point; u (and a torus's v) are angles.
    pub fn parameters(&self, f: &Frame, p: V) -> [f64; 2] {
        let [x, y, z] = f.local(p);
        let u = libm::atan2(y, x);
        match *self {
            Surface::Plane => [x, y],
            Surface::Cylinder(_) | Surface::Cone(..) => [u, z],
            Surface::Sphere(r) => [u, libm::asin((z / r).clamp(-1.0, 1.0))],
            Surface::Torus(major, _) => [u, libm::atan2(z, libm::hypot(x, y) - major)],
        }
    }

    pub fn point(&self, f: &Frame, [u, v]: [f64; 2]) -> V {
        let (sin, cos) = (libm::sin(u), libm::cos(u));
        let ring = |r: f64, z: f64| f.world([r * cos, r * sin, z]);
        match *self {
            Surface::Plane => f.world([u, v, 0.0]),
            Surface::Cylinder(r) => ring(r, v),
            Surface::Cone(r, slope) => ring(r + v * slope, v),
            Surface::Sphere(r) => ring(r * libm::cos(v), r * libm::sin(v)),
            Surface::Torus(major, minor) => {
                ring(major + minor * libm::cos(v), minor * libm::sin(v))
            }
        }
    }

    /// Lengths that one unit of u and of v are about worth.
    pub fn scale(&self) -> [f64; 2] {
        match *self {
            Surface::Plane => [1.0, 1.0],
            Surface::Cylinder(r) | Surface::Cone(r, _) => [r.abs().max(1.0), 1.0],
            Surface::Sphere(r) => [r, r],
            Surface::Torus(major, minor) => [major + minor, minor],
        }
    }

    /// Where u is undefined: a sphere's poles and a cone's apex.
    pub fn singular(&self, f: &Frame, p: V) -> bool {
        let [x, y, z] = f.local(p);
        match *self {
            Surface::Sphere(r) => libm::hypot(x, y) <= 1e-6 * r,
            Surface::Cone(r, slope) => (r + z * slope).abs() <= 1e-6 * (1.0 + r.abs()),
            _ => false,
        }
    }
}

/// Segments of a full turn of radius `r`, straying at most 0.02 mm.
pub(super) fn segments(r: f64) -> usize {
    let half = libm::acos((1.0 - 0.02 / r.abs()).clamp(-1.0, 1.0));
    if half > 0.0 {
        ((TAU / (2.0 * half)).ceil() as usize).clamp(24, 256)
    } else {
        256
    }
}

/// De Boor. `knots` has `points.len() + degree + 1` values.
pub(super) fn spline(degree: usize, knots: &[f64], points: &[V], t: f64) -> V {
    let span = knots[degree + 1..points.len()].partition_point(|&k| k <= t) + degree;
    let mut d: Vec<V> = points[span - degree..=span].to_vec();
    for r in 1..=degree {
        for j in (r..=degree).rev() {
            let (low, high) = (knots[j + span - degree], knots[j + 1 + span - r]);
            let a = if high > low {
                (t - low) / (high - low)
            } else {
                0.0
            };
            d[j] = add(mul(d[j - 1], 1.0 - a), mul(d[j], a));
        }
    }
    d[degree]
}
