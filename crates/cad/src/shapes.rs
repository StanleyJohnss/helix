//! Solids from outlines: extrusions, turned, lofted and swept bodies, and the
//! simple primitives. Each side knows its exact surface where there is one.
use crate::{
    mesh::{Pose, V, add, cross, dot, mul, norm, sin_cos, sub, unit},
    sketch::{Curve, Loop, P, Sketch, segments},
    solid::{Body, Builder, TRIANGLES},
};
use anyhow::{Result, bail, ensure};
use manifold_rust::{linalg::Vec2, polygon::triangulate_idx, types::PolyVert};
use meshbrep::{Surface, TaggedMesh, primitives};

/// `front` looks along +y, as in a front view.
fn side_name(normal: V) -> &'static str {
    let near = |v: V| dot(normal, v) > 1.0 - 1e-9;
    if near([0.0, 0.0, 1.0]) {
        "top"
    } else if near([0.0, 0.0, -1.0]) {
        "bottom"
    } else if near([1.0, 0.0, 0.0]) {
        "right"
    } else if near([-1.0, 0.0, 0.0]) {
        "left"
    } else if near([0.0, 1.0, 0.0]) {
        "back"
    } else if near([0.0, -1.0, 0.0]) {
        "front"
    } else {
        "side"
    }
}

/// `box` and `top` give `box.top`.
fn label(name: &str, side: &str) -> String {
    format!("{name}.{side}")
}

/// A body from a primitive whose planes point outwards.
fn primitive(name: &str, m: TaggedMesh) -> Result<Body> {
    let mut b = Builder {
        positions: m.positions,
        ..Builder::default()
    };
    let tags: Vec<u32> = m
        .surfaces
        .into_iter()
        .map(|s| {
            let side = match &s {
                Surface::Plane { normal, .. } => side_name(*normal),
                _ => "side",
            };
            b.tag(&label(name, side), s)
        })
        .collect();
    for (t, s) in m.triangles.iter().zip(m.triangle_surface) {
        b.triangle(t[0], t[1], t[2], tags[s as usize]);
    }
    b.build()
}

/// Centered on z, standing on z = 0.
pub fn cuboid(name: &str, size: V) -> Result<Body> {
    let at = primitives::Transform::translate([-size[0] / 2.0, -size[1] / 2.0, 0.0]);
    primitive(name, primitives::cuboid(size, &at))
}

pub fn frustum(name: &str, height: f64, bottom: f64, top: f64, tolerance: f64) -> Result<Body> {
    ensure!(
        bottom > 0.0 || top > 0.0,
        "A cone needs a radius above zero."
    );
    let n = segments(bottom.max(top), tolerance) as u32;
    primitive(
        name,
        primitives::frustum(height, bottom, top, n, &primitives::Transform::IDENTITY),
    )
}

pub fn sphere(name: &str, r: f64, tolerance: f64) -> Result<Body> {
    let n = segments(r, tolerance) as u32;
    primitive(
        name,
        primitives::sphere(r, n, &primitives::Transform::IDENTITY),
    )
}

pub fn torus(name: &str, major: f64, minor: f64, tolerance: f64) -> Result<Body> {
    ensure!(
        major > minor,
        "A torus needs its ring radius above its tube radius."
    );
    primitive(
        name,
        primitives::torus(
            major,
            minor,
            segments(major + minor, tolerance) as u32,
            segments(minor, tolerance) as u32,
            360.0,
            &primitives::Transform::IDENTITY,
        ),
    )
}

/// Triangles over loops of vertices whose flat positions are `at`,
/// counter-clockwise like the loops.
fn cover(loops: &[Vec<u32>], at: &dyn Fn(usize, usize) -> P) -> Result<Vec<[u32; 3]>> {
    let count: usize = loops.iter().map(Vec::len).sum();
    let mut order = Vec::with_capacity(count);
    let polygons: Vec<Vec<PolyVert>> = loops
        .iter()
        .enumerate()
        .map(|(l, ring)| {
            ring.iter()
                .enumerate()
                .map(|(i, &v)| {
                    let [x, y] = at(l, i);
                    order.push(v);
                    PolyVert {
                        pos: Vec2::new(x, y),
                        idx: order.len() as i32 - 1,
                    }
                })
                .collect()
        })
        .collect();
    let pieces = polygons
        .iter()
        .filter(|p| {
            let twice = |i: usize| {
                let (a, b) = (p[i].pos, p[(i + 1) % p.len()].pos);
                a.x * b.y - a.y * b.x
            };
            (0..p.len()).map(twice).sum::<f64>() > 0.0
        })
        .count();
    let out = triangulate_idx(&polygons, -1.0, true);
    ensure!(
        out.len() + 2 * pieces >= count,
        "The outline crosses itself and cannot be filled."
    );
    Ok(out
        .iter()
        .map(|t| [t.x, t.y, t.z].map(|i| order[i as usize]))
        .collect())
}

/// The outline with every edge moved `d` into the material. The number of
/// points stays the same.
fn drafted(l: &Loop, d: f64) -> Result<Vec<P>> {
    // How deep a point lies inside the material, seen from one edge, and the
    // direction in which that grows.
    let depth = |i: usize, p: P| -> (f64, P) {
        let (a, b) = (l.points[i], l.points[l.next(i)]);
        match l.curves[i] {
            Curve::Arc { center, r } => {
                let (x, y) = (p[0] - center[0], p[1] - center[1]);
                let len = x.hypot(y).max(1e-12);
                let left = (a[0] - center[0]) * (b[1] - center[1])
                    - (a[1] - center[1]) * (b[0] - center[0])
                    > 0.0;
                let sign = if left { -1.0 } else { 1.0 };
                (sign * (len - r), [sign * x / len, sign * y / len])
            }
            _ => {
                let (x, y) = (b[0] - a[0], b[1] - a[1]);
                let len = x.hypot(y);
                let n = [-y / len, x / len];
                (n[0] * (p[0] - a[0]) + n[1] * (p[1] - a[1]), n)
            }
        }
    };
    let n = l.points.len();
    (0..n)
        .map(|i| {
            let before = if i == 0 { n - 1 } else { i - 1 };
            let mut p = l.points[i];
            for _ in 0..30 {
                let ((f, u), (g, w)) = (depth(before, p), depth(i, p));
                let (f, g) = (d - f, d - g);
                if f.abs().max(g.abs()) < 1e-11 {
                    return Ok(p);
                }
                let det = u[0] * w[1] - u[1] * w[0];
                let step = if det.abs() > 1e-6 {
                    [(f * w[1] - g * u[1]) / det, (g * u[0] - f * w[0]) / det]
                } else {
                    [(u[0] * f + w[0] * g) / 2.0, (u[1] * f + w[1] * g) / 2.0]
                };
                p = [p[0] + step[0], p[1] + step[1]];
            }
            let off = (d - depth(before, p).0)
                .abs()
                .max((d - depth(i, p).0).abs());
            ensure!(off < 1e-6, "The draft closes a rounded corner.");
            Ok(p)
        })
        .collect()
}

pub struct Extrude {
    pub height: f64,
    /// Degrees from vertical; positive narrows the material upwards.
    pub draft: f64,
    /// Degrees over the whole height, counter-clockwise.
    pub twist: f64,
}

fn divided(sketch: &Sketch, tolerance: f64) -> Sketch {
    let mut out = sketch.clone();
    let reach = (sketch.loops.iter().flat_map(|l| &l.points))
        .map(|p| p[0].hypot(p[1]))
        .fold(0.0, f64::max);
    let most = reach * std::f64::consts::TAU / segments(reach, tolerance) as f64;
    for (l, from) in out.loops.iter_mut().zip(&sketch.loops) {
        *l = Loop::default();
        for i in 0..from.points.len() {
            let (a, b) = (from.points[i], from.points[from.next(i)]);
            let pieces = ((b[0] - a[0]).hypot(b[1] - a[1]) / most).ceil().max(1.0);
            for k in 0..pieces as usize {
                let t = k as f64 / pieces;
                l.points
                    .push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
                l.curves.push(from.curves[i]);
            }
        }
    }
    out
}

/// From z = 0 up.
pub fn extrude(name: &str, sketch: &Sketch, how: &Extrude, tolerance: f64) -> Result<Body> {
    if sketch.is_empty() {
        return Ok(Body::empty());
    }
    // Long edges of a twisted body would bulge between their ends.
    let split;
    let sketch = if how.twist == 0.0 {
        sketch
    } else {
        split = divided(sketch, tolerance);
        &split
    };
    let h = how.height;
    ensure!(
        how.draft.abs() <= 60.0,
        "The draft must stay within 60 degrees."
    );
    ensure!(
        how.twist.abs() <= 36_000.0,
        "The twist must stay within 100 turns."
    );
    let d = h * how.draft.to_radians().tan();
    let tops: Vec<Vec<P>> = sketch
        .loops
        .iter()
        .map(|l| {
            if d == 0.0 {
                Ok(l.points.clone())
            } else {
                drafted(l, d)
            }
        })
        .collect::<Result<_>>()?;
    if d != 0.0 {
        let top = Sketch {
            loops: sketch
                .loops
                .iter()
                .zip(&tops)
                .map(|(l, points)| Loop {
                    points: points.clone(),
                    curves: l.curves.clone(),
                })
                .collect(),
        };
        // A closed corner or a hole that grew past the edge changes the area.
        let same = Sketch::combine(
            &[top.clone(), Sketch::default()],
            manifold_rust::types::OpType::Add,
        )
        .is_ok_and(|clean| (clean.area() - top.area()).abs() < 1e-6 * (1.0 + top.area().abs()))
            && top
                .loops
                .iter()
                .zip(&sketch.loops)
                .all(|(a, b)| a.area() * b.area() > 0.0);
        ensure!(
            same,
            "The draft is too steep: the outline closes before the top."
        );
    }
    let reach = sketch
        .loops
        .iter()
        .flat_map(|l| &l.points)
        .map(|p| p[0].hypot(p[1]))
        .fold(0.0, f64::max);
    let layers = if how.twist == 0.0 {
        1
    } else {
        let per_turn = segments(reach, tolerance) as f64;
        ((how.twist.abs() / 360.0 * per_turn).ceil() as usize).max(2)
    };
    ensure!(
        sketch.len() * layers * 2 <= TRIANGLES,
        "The twisted shape needs too many triangles."
    );
    let mut b = Builder::default();
    let mut rows: Vec<Vec<Vec<u32>>> = vec![vec![]; sketch.loops.len()];
    for (l, outline) in sketch.loops.iter().enumerate() {
        for k in 0..=layers {
            let t = k as f64 / layers as f64;
            let (sin, cos) = sin_cos(how.twist * t);
            let row = (0..outline.points.len())
                .map(|i| {
                    let (p, q) = (outline.points[i], tops[l][i]);
                    let (x, y) = if k == layers {
                        (q[0], q[1])
                    } else {
                        (p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t)
                    };
                    b.vertex([
                        x * cos - y * sin,
                        x * sin + y * cos,
                        if k == layers { h } else { h * t },
                    ])
                })
                .collect();
            rows[l].push(row);
        }
    }
    for (l, outline) in sketch.loops.iter().enumerate() {
        for i in 0..outline.points.len() {
            let j = outline.next(i);
            let (p, q) = (outline.points[i], outline.points[j]);
            let surface = if how.twist != 0.0 {
                Surface::Faceted
            } else {
                match outline.curves[i] {
                    Curve::Free => Surface::Faceted,
                    Curve::Line => {
                        let n = unit([q[1] - p[1], p[0] - q[0], 0.0]);
                        Surface::Plane {
                            origin: [p[0], p[1], 0.0],
                            normal: unit([n[0], n[1], d / h]),
                        }
                    }
                    Curve::Arc { center, r } => {
                        let top = tops[l][i];
                        let r2 = (top[0] - center[0]).hypot(top[1] - center[1]);
                        round([center[0], center[1], 0.0], r, r2, h, d == 0.0)
                    }
                }
            };
            let side = match &surface {
                Surface::Plane { normal, .. } => side_name(*normal),
                _ => "side",
            };
            let tag = b.tag(&label(name, side), surface);
            for k in 0..layers {
                let (low, high) = (&rows[l][k], &rows[l][k + 1]);
                b.quad(low[i], low[j], high[j], high[i], tag);
            }
        }
    }
    let bottom = b.tag(
        &label(name, "bottom"),
        Surface::Plane {
            origin: [0.0; 3],
            normal: [0.0, 0.0, -1.0],
        },
    );
    let top = b.tag(
        &label(name, "top"),
        Surface::Plane {
            origin: [0.0, 0.0, h],
            normal: [0.0, 0.0, 1.0],
        },
    );
    let ring = |k: usize| rows.iter().map(|r| r[k].clone()).collect::<Vec<_>>();
    for t in cover(&ring(0), &|l, i| sketch.loops[l].points[i])? {
        b.triangle(t[0], t[2], t[1], bottom);
    }
    for t in cover(&ring(layers), &|l, i| tops[l][i])? {
        b.triangle(t[0], t[1], t[2], top);
    }
    b.build()
}

/// The side of a cylinder or cone about z through `base`, radius `r` there
/// and `r2` at `h` above.
fn round(base: V, r: f64, r2: f64, h: f64, straight: bool) -> Surface {
    if straight {
        return Surface::Cylinder {
            origin: base,
            axis: [0.0, 0.0, 1.0],
            radius: r,
        };
    }
    let slope = (r2 - r).abs() / h;
    let (apex, up) = if r2 > r {
        (-r / slope, 1.0)
    } else {
        (r / slope, -1.0)
    };
    Surface::Cone {
        apex: add(base, [0.0, 0.0, apex]),
        axis: [0.0, 0.0, up],
        slope,
    }
}

/// The outline (x is the distance from the axis, y the height) turned about
/// z, from the xz plane counter-clockwise.
pub fn revolve(name: &str, sketch: &Sketch, angle: f64, tolerance: f64) -> Result<Body> {
    if sketch.is_empty() {
        return Ok(Body::empty());
    }
    ensure!(
        angle > 0.0 && angle <= 360.0,
        "The angle must be above 0 and up to 360 degrees."
    );
    let [low, high] = sketch.bounds().unwrap_or_default();
    ensure!(
        low[0] > -1e-7,
        "A turned outline must stay on the side x >= 0 of the axis."
    );
    let whole = angle == 360.0;
    let n = segments(high[0], tolerance);
    let n = if whole {
        n
    } else {
        ((n as f64 * angle / 360.0).ceil() as usize).max(2)
    };
    ensure!(
        sketch.len() * n * 2 <= TRIANGLES,
        "The turned shape needs too many triangles."
    );
    let rows = if whole { n } else { n + 1 };
    let mut b = Builder::default();
    // By loop, then by angle, then by point.
    let rings: Vec<Vec<Vec<u32>>> = sketch
        .loops
        .iter()
        .map(|l| {
            let on_axis: Vec<Option<u32>> = l
                .points
                .iter()
                .map(|p| (p[0] < 1e-7).then(|| b.vertex([0.0, 0.0, p[1]])))
                .collect();
            (0..rows)
                .map(|k| {
                    let (sin, cos) = sin_cos(angle * k as f64 / n as f64);
                    l.points
                        .iter()
                        .zip(&on_axis)
                        .map(|(p, axis)| {
                            axis.unwrap_or_else(|| b.vertex([p[0] * cos, p[0] * sin, p[1]]))
                        })
                        .collect()
                })
                .collect()
        })
        .collect();
    for (l, outline) in sketch.loops.iter().enumerate() {
        for i in 0..outline.points.len() {
            let j = outline.next(i);
            let (p, q) = (outline.points[i], outline.points[j]);
            if p[0] < 1e-7 && q[0] < 1e-7 {
                continue;
            }
            let surface = match outline.curves[i] {
                Curve::Free => Surface::Faceted,
                Curve::Line if (p[1] - q[1]).abs() < 1e-9 => Surface::Plane {
                    origin: [0.0, 0.0, p[1]],
                    normal: [0.0, 0.0, if q[0] < p[0] { 1.0 } else { -1.0 }],
                },
                Curve::Line => {
                    let (a, z) = if p[1] < q[1] { (p, q) } else { (q, p) };
                    let straight = (p[0] - q[0]).abs() < 1e-9;
                    round([0.0, 0.0, a[1]], a[0], z[0], z[1] - a[1], straight)
                }
                Curve::Arc { center, r } if center[0].abs() < 1e-9 => Surface::Sphere {
                    center: [0.0, 0.0, center[1]],
                    radius: r,
                },
                // The inner part of a tube that crosses the axis has no exact
                // surface to name.
                Curve::Arc { center, .. } if center[0] < 0.0 => Surface::Faceted,
                Curve::Arc { center, r } => Surface::Torus {
                    center: [0.0, 0.0, center[1]],
                    axis: [0.0, 0.0, 1.0],
                    major_radius: center[0],
                    minor_radius: r,
                },
            };
            let side = match &surface {
                Surface::Plane { normal, .. } => side_name(*normal),
                _ => "side",
            };
            let tag = b.tag(&label(name, side), surface);
            for k in 0..n {
                let (now, then) = (&rings[l][k], &rings[l][(k + 1) % rows]);
                b.quad(now[i], then[i], then[j], now[j], tag);
            }
        }
    }
    if !whole {
        for (k, side) in [(0, "start"), (n, "end")] {
            let (sin, cos) = sin_cos(if k == 0 { 0.0 } else { angle });
            let out = if k == 0 { 1.0 } else { -1.0 };
            let tag = b.tag(
                &label(name, side),
                Surface::Plane {
                    origin: [0.0; 3],
                    normal: [out * sin, -out * cos, 0.0],
                },
            );
            let ring: Vec<_> = rings.iter().map(|r| r[k].clone()).collect();
            for t in cover(&ring, &|l, i| sketch.loops[l].points[i])? {
                // Counter-clockwise in (r, z) faces -y at the start.
                if k == 0 {
                    b.triangle(t[0], t[1], t[2], tag);
                } else {
                    b.triangle(t[0], t[2], t[1], tag);
                }
            }
        }
    }
    b.build()
}

/// The one outline of a section that lofts and sweeps can follow.
fn single(sketch: &Sketch) -> Result<&Loop> {
    ensure!(
        sketch.loops.len() == 1,
        "Each section must be one outline without holes."
    );
    Ok(&sketch.loops[0])
}

/// Points at the given shares of the outline's length, counted from where the
/// ray from its middle along +x leaves it.
struct Outline {
    points: Vec<P>,
    shares: Vec<f64>,
}

impl Outline {
    fn new(l: &Loop) -> Self {
        let n = l.points.len() as f64;
        let mid = l
            .points
            .iter()
            .fold([0.0; 2], |m, p| [m[0] + p[0] / n, m[1] + p[1] / n]);
        let mut start = (0, f64::MIN, l.points[0]);
        for i in 0..l.points.len() {
            let (a, b) = (l.points[i], l.points[l.next(i)]);
            let (ya, yb) = (a[1] - mid[1], b[1] - mid[1]);
            if (ya <= 0.0) != (yb <= 0.0) {
                let t = ya / (ya - yb);
                let x = a[0] + (b[0] - a[0]) * t;
                if x > start.1 {
                    start = (i, x, [x, mid[1]]);
                }
            }
        }
        let mut points = vec![start.2];
        for k in 1..=l.points.len() {
            let p = l.points[(start.0 + k) % l.points.len()];
            let last = points[points.len() - 1];
            if (p[0] - last[0]).hypot(p[1] - last[1]) > 1e-7 {
                points.push(p);
            }
        }
        if points.len() > 3 {
            let (a, z) = (points[0], points[points.len() - 1]);
            if (a[0] - z[0]).hypot(a[1] - z[1]) < 1e-7 {
                points.pop();
            }
        }
        let mut shares = vec![0.0];
        for i in 0..points.len() {
            let (a, b) = (points[i], points[(i + 1) % points.len()]);
            shares.push(shares[i] + (b[0] - a[0]).hypot(b[1] - a[1]));
        }
        let total = shares[points.len()];
        shares.iter_mut().for_each(|s| *s /= total);
        Self { points, shares }
    }

    fn at(&self, share: f64) -> P {
        let i = self
            .shares
            .partition_point(|s| *s <= share)
            .clamp(1, self.points.len())
            - 1;
        let (a, b) = (self.points[i], self.points[(i + 1) % self.points.len()]);
        let t = (share - self.shares[i]) / (self.shares[i + 1] - self.shares[i]).max(1e-300);
        let t = t.clamp(0.0, 1.0);
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
    }
}

/// A skin over sections, each placed in space, in order.
pub fn loft(name: &str, sections: &[(Sketch, Pose)], smooth: bool) -> Result<Body> {
    ensure!(sections.len() >= 2, "A loft needs at least two sections.");
    let outlines: Vec<Outline> = sections
        .iter()
        .map(|(s, _)| Ok(Outline::new(single(s)?)))
        .collect::<Result<_>>()?;
    // Every corner of every section has a line on the skin.
    let mut shares: Vec<f64> = outlines
        .iter()
        .flat_map(|o| o.shares[..o.points.len()].iter().copied())
        .collect();
    shares.sort_by(f64::total_cmp);
    shares.dedup_by(|a, b| (*a - *b).abs() < 1e-7);
    let mut rows: Vec<Vec<V>> = outlines
        .iter()
        .zip(sections)
        .map(|(o, (_, pose))| {
            shares
                .iter()
                .map(|&s| {
                    let [x, y] = o.at(s);
                    pose.point([x, y, 0.0])
                })
                .collect()
        })
        .collect();
    if smooth && rows.len() > 2 {
        const STEPS: usize = 12;
        let mut fine = vec![];
        for k in 0..rows.len() - 1 {
            let (a, b) = (&rows[k], &rows[k + 1]);
            let (before, after) = (
                &rows[k.saturating_sub(1)],
                &rows[(k + 2).min(rows.len() - 1)],
            );
            for s in 0..STEPS {
                let t = s as f64 / STEPS as f64;
                fine.push(
                    (0..shares.len())
                        .map(|i| curve(before[i], a[i], b[i], after[i], t))
                        .collect(),
                );
            }
        }
        fine.push(rows.pop().unwrap_or_default());
        rows = fine;
    }
    let ends = [sections[0].1, sections[sections.len() - 1].1];
    skin(name, &rows, &shares_flat(&outlines, &shares), ends)
}

/// Catmull-Rom between `a` and `b`.
fn curve(before: V, a: V, b: V, after: V, t: f64) -> V {
    let (t2, t3) = (t * t, t * t * t);
    [0, 1, 2].map(|i| {
        0.5 * (2.0 * a[i]
            + (b[i] - before[i]) * t
            + (2.0 * before[i] - 5.0 * a[i] + 4.0 * b[i] - after[i]) * t2
            + (3.0 * a[i] - before[i] - 3.0 * b[i] + after[i]) * t3)
    })
}

fn shares_flat(outlines: &[Outline], shares: &[f64]) -> [Vec<P>; 2] {
    [&outlines[0], &outlines[outlines.len() - 1]].map(|o| shares.iter().map(|&s| o.at(s)).collect())
}

/// Closed rings in order, and the flat outline of the first and the last with
/// where they stand.
fn skin(name: &str, rows: &[Vec<V>], ends: &[Vec<P>; 2], poses: [Pose; 2]) -> Result<Body> {
    let n = rows[0].len();
    ensure!(
        n * rows.len() * 2 <= TRIANGLES,
        "The shape needs too many triangles."
    );
    let mut b = Builder::default();
    let ring: Vec<Vec<u32>> = rows
        .iter()
        .map(|r| r.iter().map(|&p| b.vertex(p)).collect())
        .collect();
    let side = b.tag(&label(name, "side"), Surface::Faceted);
    for k in 0..rows.len() - 1 {
        for i in 0..n {
            let j = (i + 1) % n;
            b.quad(ring[k][i], ring[k][j], ring[k + 1][j], ring[k + 1][i], side);
        }
    }
    for (last, which) in [(false, "bottom"), (true, "top")] {
        let pose = poses[usize::from(last)];
        let out = if last { 1.0 } else { -1.0 };
        let tag = b.tag(
            &label(name, which),
            Surface::Plane {
                origin: pose.point([0.0; 3]),
                normal: pose.direction([0.0, 0.0, out]),
            },
        );
        let edge = &ring[if last { rows.len() - 1 } else { 0 }];
        for t in cover(std::slice::from_ref(edge), &|_, i| {
            ends[usize::from(last)][i]
        })? {
            if last {
                b.triangle(t[0], t[1], t[2], tag);
            } else {
                b.triangle(t[0], t[2], t[1], tag);
            }
        }
    }
    b.build()
}

/// The points of a path with its corners rounded by `r`.
pub fn bent(path: &[V], r: f64, tolerance: f64) -> Result<Vec<V>> {
    if r == 0.0 || path.len() < 3 {
        return Ok(path.to_vec());
    }
    let mut out = vec![path[0]];
    let mut used = 0.0;
    for w in path.windows(3) {
        let (a, b) = (sub(w[1], w[0]), sub(w[2], w[1]));
        let (u, v) = (unit(a), unit(b));
        let turn = dot(u, v).clamp(-1.0, 1.0).acos();
        if turn < 1e-6 {
            used = 0.0;
            out.push(w[1]);
            continue;
        }
        ensure!(turn < 3.1, "The path turns back on itself.");
        let cut = r * (turn / 2.0).tan();
        ensure!(
            cut + used <= norm(a) + 1e-9 && cut <= norm(b) + 1e-9,
            "A bend radius of {r} does not fit between the points of the path."
        );
        used = cut;
        let start = sub(w[1], mul(u, cut));
        let side = unit(sub(v, mul(u, dot(u, v))));
        let center = add(start, mul(side, r));
        let steps =
            ((turn / std::f64::consts::TAU * segments(r, tolerance) as f64).ceil() as usize).max(2);
        for k in 0..=steps {
            let (sin, cos) = (turn * k as f64 / steps as f64).sin_cos();
            out.push(add(center, sub(mul(u, r * sin), mul(side, r * cos))));
        }
    }
    out.push(path[path.len() - 1]);
    out.dedup_by(|a, b| norm(sub(*a, *b)) < 1e-7);
    Ok(out)
}

/// A smooth curve through the points.
pub fn smoothed(path: &[V]) -> Vec<V> {
    const STEPS: usize = 16;
    let mut out = vec![];
    for k in 0..path.len().saturating_sub(1) {
        let before = path[k.saturating_sub(1)];
        let after = path[(k + 2).min(path.len() - 1)];
        for s in 0..STEPS {
            out.push(curve(
                before,
                path[k],
                path[k + 1],
                after,
                s as f64 / STEPS as f64,
            ));
        }
    }
    out.extend(path.last());
    out
}

pub fn helix(r: f64, pitch: f64, turns: f64, tolerance: f64) -> Vec<V> {
    let steps = ((turns * segments(r, tolerance) as f64).ceil() as usize).max(4);
    (0..=steps)
        .map(|k| {
            let t = turns * k as f64 / steps as f64;
            let (sin, cos) = sin_cos(360.0 * t);
            [r * cos, r * sin, pitch * t]
        })
        .collect()
}

/// The section carried along the path without twisting. The section's y axis
/// starts as close to up as the path allows.
pub fn sweep(name: &str, section: &Sketch, path: &[V]) -> Result<Body> {
    let outline = single(section)?;
    ensure!(path.len() >= 2, "A path needs at least two points.");
    let directions: Vec<V> = path.windows(2).map(|w| unit(sub(w[1], w[0]))).collect();
    ensure!(
        directions.iter().all(|d| *d != [0.0; 3]),
        "Two points of the path are the same."
    );
    let first = directions[0];
    let up = [0.0, 0.0, 1.0];
    let mut v = if dot(first, up).abs() > 0.999 {
        [0.0, 1.0, 0.0]
    } else {
        up
    };
    v = unit(sub(v, mul(first, dot(v, first))));
    let mut rows: Vec<Vec<V>> = vec![];
    let mut poses = [Pose::IDENTITY; 2];
    for (i, &p) in path.iter().enumerate() {
        let d = directions[i.min(directions.len() - 1)];
        let before = directions[i.saturating_sub(1)];
        ensure!(
            dot(before, d) > -0.95,
            "The path turns back on itself. Give it a bend radius \"r\"."
        );
        if i > 0 {
            // The smallest turn that takes the last direction to this one.
            let axis = cross(before, d);
            let (sin, cos) = (norm(axis), dot(before, d));
            if sin > 1e-12 {
                v = Pose::about([0.0; 3], unit(axis), sin.atan2(cos).to_degrees()).direction(v);
            }
            v = unit(sub(v, mul(d, dot(v, d))));
        }
        let u = cross(v, d);
        // Sections meet in the plane halfway between both directions.
        let n = unit(add(before, d));
        rows.push(
            outline
                .points
                .iter()
                .map(|q| {
                    let flat = add(mul(u, q[0]), mul(v, q[1]));
                    add(p, sub(flat, mul(d, dot(flat, n) / dot(d, n))))
                })
                .collect(),
        );
        if i == 0 || i == path.len() - 1 {
            poses[usize::from(i > 0)] = Pose([0, 1, 2].map(|k| [u[k], v[k], d[k], p[k]]));
        }
    }
    let flat = [outline.points.clone(), outline.points.clone()];
    let body = skin(name, &rows, &flat, poses)?;
    // A bend tighter than the section folds the skin through itself.
    let reach = outline
        .points
        .iter()
        .map(|p| p[0].hypot(p[1]))
        .fold(0.0, f64::max);
    for w in 1..path.len() - 1 {
        let (a, b) = (directions[w - 1], directions[w]);
        let turn = dot(a, b).clamp(-1.0, 1.0).acos();
        let room = norm(sub(path[w], path[w - 1])).min(norm(sub(path[w + 1], path[w])));
        if turn > 1e-9 && 2.0 * reach * (turn / 2.0).tan() > room + 1e-9 {
            // Only wrong if the section reaches that far inwards.
            let inward = unit(sub(b, a));
            let deep = rows[w]
                .iter()
                .map(|q| dot(sub(*q, path[w]), inward))
                .fold(0.0, f64::max);
            if 2.0 * deep * (turn / 2.0).tan() > room + 1e-9 {
                bail!("The path bends too tightly for the section.");
            }
        }
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use manifold_rust::types::OpType;
    use std::f64::consts::PI;

    const T: f64 = 0.02;

    /// The exact volume from the boundary representation, after checking that
    /// the mesh is closed and near it.
    fn exact(body: &Body) -> f64 {
        let mesh = body.mesh().unwrap();
        assert_eq!(mesh.open_edges(), 0);
        let brep = meshbrep::reconstruct(&body.exact().unwrap(), &Default::default()).unwrap();
        assert!(meshbrep::validate(&brep, 1e-6).is_valid());
        let volume = meshbrep::measure(&brep).unwrap().volume;
        assert!(
            (mesh.solid().volume - volume).abs() < volume * 0.04,
            "{} {volume}",
            mesh.solid().volume
        );
        volume
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6 * b.abs().max(1.0), "{a} is not {b}");
    }

    fn labels(body: &Body) -> Vec<String> {
        let mut l: Vec<_> = body
            .mesh()
            .unwrap()
            .faces
            .into_iter()
            .map(|f| f.label)
            .collect();
        l.sort();
        l
    }

    #[test]
    fn primitives_have_exact_volumes() {
        close(exact(&cuboid("a", [2.0, 3.0, 4.0]).unwrap()), 24.0);
        close(exact(&frustum("a", 10.0, 5.0, 5.0, T).unwrap()), 250.0 * PI);
        close(
            exact(&frustum("a", 6.0, 3.0, 1.0, T).unwrap()),
            2.0 * PI * 13.0,
        );
        close(exact(&sphere("a", 3.0, T).unwrap()), 36.0 * PI);
        close(exact(&torus("a", 10.0, 2.0, T).unwrap()), 80.0 * PI * PI);
        assert_eq!(
            labels(&cuboid("a", [2.0, 3.0, 4.0]).unwrap()),
            [
                "a.back", "a.bottom", "a.front", "a.left", "a.right", "a.top"
            ]
        );
    }

    #[test]
    fn extrudes_with_draft_and_holes() {
        let plate = Sketch::rect([40.0, 20.0], 3.0, T).unwrap();
        let hole = Sketch::circle(5.0, T);
        let s = Sketch::combine(&[plate.clone(), hole], OpType::Subtract).unwrap();
        let how = |draft, twist| Extrude {
            height: 10.0,
            draft,
            twist,
        };
        let area = 800.0 - (4.0 - PI) * 9.0 - 25.0 * PI;
        close(
            exact(&extrude("a", &s, &how(0.0, 0.0), T).unwrap()),
            10.0 * area,
        );
        // Steiner: a drafted plate loses perimeter times depth at each level.
        let body = extrude("a", &plate, &how(5.0, 0.0), T).unwrap();
        let k = 5f64.to_radians().tan();
        let (full, perimeter) = (800.0 - (4.0 - PI) * 9.0, 120.0 - 24.0 + 6.0 * PI);
        close(
            exact(&body),
            full * 10.0 - perimeter * k * 50.0 + PI * k * k * 1000.0 / 3.0,
        );
        assert!(exact(&extrude("a", &s, &how(-8.0, 0.0), T).unwrap()) > 10.0 * area);
        assert!(extrude("a", &s, &how(45.0, 0.0), T).is_err());
        let twisted = extrude("a", &plate, &how(0.0, 90.0), T).unwrap();
        let ratio = twisted.volume() / (10.0 * plate.area());
        assert!((ratio - 1.0).abs() < 0.01, "{ratio}");
        assert_eq!(twisted.mesh().unwrap().open_edges(), 0);
    }

    #[test]
    fn turns_outlines_about_the_axis() {
        let ring = Sketch::rect([4.0, 6.0], 1.0, T)
            .unwrap()
            .placed([10.0, 3.0], 0.0, false);
        // Pappus: area times the path of the middle.
        close(
            exact(&revolve("a", &ring, 360.0, T).unwrap()),
            (24.0 - (4.0 - PI)) * 20.0 * PI,
        );
        let quarter = revolve("a", &ring, 90.0, T).unwrap();
        close(exact(&quarter), (24.0 - (4.0 - PI)) * 5.0 * PI);
        assert!(labels(&quarter).contains(&"a.end".to_owned()));
        let cone = Sketch::path(
            [0.0, 0.0],
            &[[3.0, 0.0], [0.0, 4.0]].map(crate::sketch::Step::To),
            T,
        )
        .unwrap();
        close(exact(&revolve("a", &cone, 360.0, T).unwrap()), 12.0 * PI);
        close(exact(&revolve("a", &cone, 180.0, T).unwrap()), 6.0 * PI);
        let ball = Sketch::path(
            [0.0, -2.0],
            &[crate::sketch::Step::Arc([2.0, 0.0], [0.0, 2.0])],
            T,
        )
        .unwrap();
        close(
            exact(&revolve("a", &ball, 360.0, T).unwrap()),
            32.0 / 3.0 * PI,
        );
        assert!(revolve("a", &ring.placed([-10.0, 0.0], 0.0, false), 360.0, T).is_err());
    }

    #[test]
    fn lofts_and_sweeps_close() {
        let square = Sketch::rect([10.0, 10.0], 0.0, T).unwrap();
        let circle = Sketch::circle(4.0, T);
        let up = |z| Pose::shift([0.0, 0.0, z]);
        let body = loft(
            "a",
            &[
                (square.clone(), up(0.0)),
                (circle.clone(), up(10.0)),
                (square.clone(), up(25.0)),
            ],
            true,
        )
        .unwrap();
        let mesh = body.mesh().unwrap();
        assert_eq!(mesh.open_edges(), 0);
        assert!(mesh.solid().volume > 1200.0 && mesh.solid().volume < 2500.0);
        // A straight loft between equal squares is a box.
        let b = loft(
            "a",
            &[(square.clone(), up(0.0)), (square.clone(), up(5.0))],
            false,
        )
        .unwrap();
        close(b.volume(), 500.0);

        let corner = [[0.0, 0.0, 0.0], [30.0, 0.0, 0.0], [30.0, 20.0, 0.0]];
        let mitred = sweep("a", &Sketch::rect([4.0, 2.0], 0.0, T).unwrap(), &corner).unwrap();
        // The middle line keeps its length through a mitre.
        close(mitred.volume(), 8.0 * 50.0);
        let path = bent(&corner, 8.0, T).unwrap();
        let pipe = sweep("a", &Sketch::circle(2.0, T), &path).unwrap();
        let length = 50.0 - 16.0 + 4.0 * PI;
        let ratio = pipe.volume() / (Sketch::circle(2.0, T).area() * length);
        assert!((ratio - 1.0).abs() < 0.01, "{ratio}");
        assert_eq!(pipe.mesh().unwrap().open_edges(), 0);
        assert!(sweep("a", &Sketch::circle(9.0, T), &path).is_err());
        assert!(bent(&corner, 25.0, T).is_err());
        let spring = sweep("a", &Sketch::circle(1.0, T), &helix(10.0, 5.0, 3.0, T)).unwrap();
        let turn = (20.0 * PI).hypot(5.0) * 3.0;
        assert!((spring.volume() / (Sketch::circle(1.0, T).area() * turn) - 1.0).abs() < 0.02);
    }

    #[test]
    fn exact_surfaces_survive_booleans_and_moves() {
        let block = cuboid("block", [30.0, 20.0, 10.0]).unwrap();
        let drill = frustum("hole", 12.0, 3.0, 3.0, T)
            .unwrap()
            .placed(&Pose::shift([5.0, 0.0, -1.0]))
            .unwrap();
        let bored = block.difference(&drill).unwrap();
        let turned = bored
            .placed(&Pose::shift([100.0, -7.0, 3.0]).after(&Pose::turn([30.0, 40.0, 50.0])))
            .unwrap();
        close(exact(&turned), 6000.0 - 90.0 * PI);
        assert!(labels(&bored).contains(&"hole.side".to_owned()));
        let mirror = [
            [-1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ];
        let mirrored = bored.transformed(&mirror).unwrap();
        close(exact(&mirrored), 6000.0 - 90.0 * PI);
        let double = [
            [2.0, 0.0, 0.0, 0.0],
            [0.0, 2.0, 0.0, 0.0],
            [0.0, 0.0, 2.0, 0.0],
        ];
        close(
            exact(&bored.transformed(&double).unwrap()),
            8.0 * (6000.0 - 90.0 * PI),
        );
        // Copies of one body keep their own places.
        let row: Vec<_> = (0..4)
            .map(|i| {
                bored
                    .placed(&Pose::shift([40.0 * f64::from(i), 0.0, 0.0]))
                    .unwrap()
            })
            .collect();
        let row = Body::union(&row).unwrap();
        close(exact(&row), 4.0 * (6000.0 - 90.0 * PI));
        assert!(labels(&row).contains(&"hole.side~4".to_owned()));
        let two = Body::union(&[
            bored.clone(),
            bored.placed(&Pose::shift([15.0, 0.0, 0.0])).unwrap(),
        ])
        .unwrap();
        assert!(exact(&two) < 9000.0);
    }
}
