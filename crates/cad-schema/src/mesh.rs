//! Vectors and rigid transforms used by model placements.
use serde::Serialize;

pub type V = [f64; 3];

#[inline]
pub fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
pub fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline]
pub fn mul(a: V, s: f64) -> V {
    [a[0] * s, a[1] * s, a[2] * s]
}
#[inline]
pub fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
pub fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
#[inline]
pub fn norm(a: V) -> f64 {
    dot(a, a).sqrt()
}
/// The unit vector, or zero for a vector without a direction.
#[inline]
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

    #[inline]
    pub fn shift(t: V) -> Self {
        let mut m = Self::IDENTITY;
        for (row, t) in m.0.iter_mut().zip(t) {
            row[3] = t;
        }
        m
    }

    /// About x, then y, then z, in degrees.
    #[inline]
    pub fn turn(degrees: V) -> Self {
        let [x, y, z] = [0, 1, 2].map(|i| {
            let mut axis = [0.0; 3];
            axis[i] = 1.0;
            Self::about([0.0; 3], axis, degrees[i])
        });
        z.after(&y.after(&x))
    }

    /// About the unit `axis` through `origin`, in degrees. Right angles are exact.
    #[inline]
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
    #[inline]
    pub fn after(&self, other: &Self) -> Self {
        Self([0, 1, 2].map(|i| {
            [0, 1, 2, 3].map(|j| {
                (0..3).map(|k| self.0[i][k] * other.0[k][j]).sum::<f64>()
                    + if j == 3 { self.0[i][3] } else { 0.0 }
            })
        }))
    }

    #[inline]
    pub fn point(&self, p: V) -> V {
        self.0
            .map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3])
    }

    #[inline]
    pub fn direction(&self, d: V) -> V {
        self.0.map(|r| r[0] * d[0] + r[1] * d[1] + r[2] * d[2])
    }

    /// The inverse of a rigid pose.
    #[inline]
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
#[inline]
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
