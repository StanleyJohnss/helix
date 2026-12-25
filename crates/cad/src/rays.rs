//! Finds where a ray meets a mesh.
use crate::mesh::{Bounds, Mesh, V, add, cross, dot, mul, norm, sub};

const LEAF: usize = 4;

struct Node {
    min: V,
    max: V,
    /// The first triangle of a leaf, or the second child.
    at: u32,
    /// Triangles in a leaf; zero for a branch, whose first child comes next.
    count: u32,
}

pub struct Rays {
    nodes: Vec<Node>,
    order: Vec<u32>,
    corners: Vec<[V; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub triangle: u32,
    pub distance: f64,
}

impl Rays {
    pub fn new(mesh: &Mesh) -> Self {
        let corners: Vec<_> = (0..mesh.triangles.len()).map(|t| mesh.corners(t)).collect();
        let centers: Vec<V> = corners
            .iter()
            .map(|c| [0, 1, 2].map(|i| (c[0][i] + c[1][i] + c[2][i]) / 3.0))
            .collect();
        let mut out = Self {
            nodes: Vec::with_capacity(corners.len()),
            order: (0..corners.len() as u32).collect(),
            corners,
        };
        if !out.order.is_empty() {
            out.split(&centers, 0, out.order.len());
        }
        out
    }

    fn split(&mut self, centers: &[V], from: usize, to: usize) {
        let points = self.order[from..to]
            .iter()
            .flat_map(|&t| self.corners[t as usize]);
        let Some(b) = Bounds::of(points) else { return };
        let node = self.nodes.len();
        self.nodes.push(Node {
            min: b.min,
            max: b.max,
            at: from as u32,
            count: (to - from) as u32,
        });
        if to - from <= LEAF {
            return;
        }
        let size = b.size();
        let axis = (0..3)
            .max_by(|&i, &j| size[i].total_cmp(&size[j]))
            .unwrap_or(0);
        let middle = (to - from) / 2;
        self.order[from..to].select_nth_unstable_by(middle, |&a, &b| {
            centers[a as usize][axis].total_cmp(&centers[b as usize][axis])
        });
        self.split(centers, from, from + middle);
        let second = self.nodes.len() as u32;
        self.split(centers, from + middle, to);
        (self.nodes[node].at, self.nodes[node].count) = (second, 0);
    }

    /// The nearest triangle between `from` and `to` along the ray.
    pub fn first(&self, origin: V, direction: V, from: f64, to: f64) -> Option<Hit> {
        let inverse = direction.map(|d| 1.0 / d);
        let mut best: Option<Hit> = None;
        let mut stack = [0u32; 64];
        let mut depth = usize::from(!self.nodes.is_empty());
        while depth > 0 {
            depth -= 1;
            let i = stack[depth] as usize;
            let node = &self.nodes[i];
            let (mut a, mut b) = (from, best.map_or(to, |h| h.distance));
            for k in 0..3 {
                let (s, t) = (node.min[k] - origin[k], node.max[k] - origin[k]);
                if direction[k] == 0.0 {
                    if s > 1e-9 || t < -1e-9 {
                        a = f64::INFINITY;
                    }
                    continue;
                }
                let (s, t) = (s * inverse[k], t * inverse[k]);
                a = a.max(s.min(t));
                b = b.min(s.max(t));
            }
            if a > b + 1e-9 {
                continue;
            }
            if node.count == 0 {
                stack[depth] = node.at;
                stack[depth + 1] = i as u32 + 1;
                depth += 2;
                continue;
            }
            for &t in &self.order[node.at as usize..(node.at + node.count) as usize] {
                let limit = best.map_or(to, |h| h.distance);
                if let Some(d) = meet(origin, direction, &self.corners[t as usize])
                    && d >= from
                    && d < limit
                {
                    best = Some(Hit {
                        triangle: t,
                        distance: d,
                    });
                }
            }
        }
        best
    }
}

/// The least distance between two surfaces, or `reach` if they are farther
/// apart. Zero where they touch or cross.
pub fn gap(a: &Rays, b: &Rays, reach: f64) -> f64 {
    let apart = |i: u32, j: u32| {
        let (p, q) = (&a.nodes[i as usize], &b.nodes[j as usize]);
        (0..3)
            .map(|k| {
                (p.min[k] - q.max[k])
                    .max(q.min[k] - p.max[k])
                    .max(0.0)
                    .powi(2)
            })
            .sum::<f64>()
    };
    if a.nodes.is_empty() || b.nodes.is_empty() {
        return reach;
    }
    let mut best = reach * reach;
    let mut stack = vec![(apart(0, 0), 0u32, 0u32)];
    while let Some((near, i, j)) = stack.pop() {
        if near >= best {
            continue;
        }
        let (p, q) = (&a.nodes[i as usize], &b.nodes[j as usize]);
        let next = match (p.count, q.count) {
            (0, 0) => {
                let size = |n: &Node| norm(sub(n.max, n.min));
                if size(p) > size(q) {
                    [(i + 1, j), (p.at, j)]
                } else {
                    [(i, j + 1), (i, q.at)]
                }
            }
            (0, _) => [(i + 1, j), (p.at, j)],
            (_, 0) => [(i, j + 1), (i, q.at)],
            _ => {
                for &s in &a.order[p.at as usize..(p.at + p.count) as usize] {
                    for &t in &b.order[q.at as usize..(q.at + q.count) as usize] {
                        let d = between(&a.corners[s as usize], &b.corners[t as usize]);
                        best = best.min(d);
                    }
                }
                continue;
            }
        };
        let mut pairs = next.map(|(i, j)| (apart(i, j), i, j));
        // The nearer pair is looked at first.
        pairs.sort_by(|x, y| y.0.total_cmp(&x.0));
        stack.extend(pairs.into_iter().filter(|x| x.0 < best));
    }
    best.sqrt()
}

/// Squared distance of two triangles.
fn between(p: &[V; 3], q: &[V; 3]) -> f64 {
    let mut best = f64::MAX;
    for i in 0..3 {
        let (a, b) = (p[i], p[(i + 1) % 3]);
        for j in 0..3 {
            best = best.min(edges(a, b, q[j], q[(j + 1) % 3]));
        }
        let (c, d) = (q[i], q[(i + 1) % 3]);
        for (from, to, other) in [(a, b, q), (c, d, p)] {
            let d = sub(to, from);
            // On a sliver the crossing is mostly rounding error: the point
            // must lie in the triangle's plane and near its edges.
            if let Some(t) = meet(from, d, other).filter(|t| (0.0..=1.0).contains(t)) {
                let hit = add(from, mul(d, t));
                let off = (0..3)
                    .map(|k| edges(hit, hit, other[k], other[(k + 1) % 3]))
                    .fold(above(hit, other), f64::min);
                if off < 1e-12 {
                    return 0.0;
                }
            }
        }
        best = best.min(above(a, q)).min(above(c, p));
    }
    best
}

/// Squared height of a point over a triangle, if it stands over it.
fn above(p: V, [a, b, c]: &[V; 3]) -> f64 {
    let n = cross(sub(*b, *a), sub(*c, *a));
    let nn = dot(n, n);
    if nn < 1e-30 {
        return f64::MAX;
    }
    let inside = [(a, b), (b, c), (c, a)]
        .iter()
        .all(|(u, v)| dot(cross(sub(**v, **u), sub(p, **u)), n) >= 0.0);
    if inside {
        dot(sub(p, *a), n).powi(2) / nn
    } else {
        f64::MAX
    }
}

/// Squared distance of two segments.
fn edges(a: V, b: V, c: V, d: V) -> f64 {
    let (u, v, w) = (sub(b, a), sub(d, c), sub(a, c));
    let (uu, uv, vv) = (dot(u, u), dot(u, v), dot(v, v));
    let (uw, vw) = (dot(u, w), dot(v, w));
    let det = uu * vv - uv * uv;
    let clamp = |x: f64| {
        if x.is_finite() {
            x.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let s = if det > 1e-12 * uu * vv {
        clamp((uv * vw - vv * uw) / det)
    } else {
        0.0
    };
    let t = (uv * s + vw) / vv;
    let (s, t) = if (0.0..=1.0).contains(&t) {
        (s, t)
    } else {
        let t = clamp(t);
        (clamp((uv * t - uw) / uu), t)
    };
    let e = sub(add(w, mul(u, s)), mul(v, t));
    dot(e, e)
}

fn meet(origin: V, direction: V, [a, b, c]: &[V; 3]) -> Option<f64> {
    let (u, v) = (sub(*b, *a), sub(*c, *a));
    let p = cross(direction, v);
    let det = dot(u, p);
    if det == 0.0 {
        return None;
    }
    let s = sub(origin, *a);
    let x = dot(s, p) / det;
    let q = cross(s, u);
    let y = dot(direction, q) / det;
    // A little wide, so that no ray slips through an edge.
    (x >= -1e-9 && y >= -1e-9 && x + y <= 1.0 + 1e-9).then(|| dot(v, q) / det)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes;

    #[test]
    fn finds_the_same_triangle_as_a_search_through_all() {
        let mesh = shapes::torus("t", 10.0, 3.0, 0.05).unwrap().mesh().unwrap();
        let rays = Rays::new(&mesh);
        for i in 0..400 {
            let a = f64::from(i) * 0.7;
            let from = [20.0 * a.cos(), 20.0 * a.sin(), f64::from(i % 7) - 3.0];
            let to = [f64::from(i % 5), f64::from(i % 3), 0.0];
            let d = sub(to, from);
            let slow = (0..mesh.triangles.len())
                .filter_map(|t| meet(from, d, &mesh.corners(t)))
                .filter(|t| *t >= 0.0)
                .fold(f64::MAX, f64::min);
            let fast = rays.first(from, d, 0.0, f64::MAX).map(|h| h.distance);
            assert_eq!(fast.unwrap_or(f64::MAX), slow);
        }
        // Against every pair of triangles, at several distances.
        for x in [0.0, 14.5, 17.0, 40.0] {
            let pose =
                crate::Pose::shift([x, 3.0, 5.5]).after(&crate::Pose::turn([70.0, 20.0, 0.0]));
            let small = shapes::torus("s", 3.0, 1.0, 0.1).unwrap().mesh().unwrap();
            let other = Rays::new(&small.moved(&pose));
            let slow = (rays.corners.iter())
                .flat_map(|p| other.corners.iter().map(|q| between(p, q)))
                .fold(f64::MAX, f64::min)
                .sqrt();
            assert_eq!(gap(&rays, &other, 100.0), slow);
            assert_eq!(gap(&rays, &other, 0.01), slow.min(0.01));
        }
        // Straight down along an axis.
        let hit = rays.first([10.0, 0.0, 9.0], [0.0, 0.0, -1.0], 0.0, 100.0);
        assert!((hit.unwrap().distance - 6.0).abs() < 1e-9);
    }
}
