//! Flat outlines whose edges remember the exact line or circle they came
//! from, so that an extruded circle is a true cylinder after any boolean.
//! Clipper does the 2D booleans on polygons; the curves are recovered from
//! where each resulting edge lies.
use anyhow::{Result, ensure};
use manifold_rust::{cross_section::CrossSection, linalg::Vec2, types::OpType};
use std::collections::HashMap;

pub type P = [f64; 2];

/// Points in one sketch.
pub const POINTS: usize = 20_000;
/// Clipper rounds to 1e-8 mm; two crossings can add up to a little more.
const SNAP: f64 = 4e-8;
/// Rounding leaves edges this short where a line meets an arc; no STEP reader
/// takes them for edges.
const SHORT: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    Line,
    Arc {
        center: P,
        r: f64,
    },
    /// Part of a smooth curve without an exact surface: text, gear flanks.
    Free,
}

/// Counter-clockwise around material, clockwise around a hole.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loop {
    pub points: Vec<P>,
    /// `curves[i]` runs from `points[i]` to the next point.
    pub curves: Vec<Curve>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sketch {
    pub loops: Vec<Loop>,
}

/// Segments of a whole circle: a multiple of 4, so that circles touch planes
/// along the axes at a vertex.
pub fn segments(r: f64, tolerance: f64) -> usize {
    let step = (1.0 - (tolerance / r).min(1.0)).acos().max(1e-3);
    let n = (std::f64::consts::PI / step / 4.0).ceil() as usize * 4;
    n.clamp(16, 360)
}

pub fn on_circle(center: P, r: f64, degrees: f64) -> P {
    let (sin, cos) = crate::mesh::sin_cos(degrees);
    [center[0] + r * cos, center[1] + r * sin]
}

fn degrees(center: P, p: P) -> f64 {
    (p[1] - center[1])
        .atan2(p[0] - center[0])
        .to_degrees()
        .rem_euclid(360.0)
}

fn distance(a: P, b: P) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl Loop {
    pub fn next(&self, i: usize) -> usize {
        if i + 1 == self.points.len() { 0 } else { i + 1 }
    }

    pub(crate) fn push(&mut self, point: P, curve: Curve) {
        self.points.push(point);
        self.curves.push(curve);
    }

    /// From the last point's place `from` along the circle to `to`, which is
    /// left for the next push. Samples sit at fixed angles of the circle, so
    /// two arcs of one circle share their vertices.
    pub(crate) fn arc(&mut self, center: P, r: f64, from: P, to: P, left: bool, tolerance: f64) {
        let curve = Curve::Arc { center, r };
        let step = 360.0 / segments(r, tolerance) as f64;
        let start = degrees(center, from);
        let mut sweep = (degrees(center, to) - start) * if left { 1.0 } else { -1.0 };
        if sweep <= 1e-9 {
            sweep += 360.0;
        }
        self.push(from, curve);
        let sign = if left { 1.0 } else { -1.0 };
        let mut k = if left {
            (start / step).floor() + 1.0
        } else {
            (start / step).ceil() - 1.0
        };
        loop {
            let gone = (k * step - start) * sign;
            if gone >= sweep - step * 0.05 {
                break;
            }
            if gone > step * 0.05 {
                self.push(on_circle(center, r, (k * step).rem_euclid(360.0)), curve);
            }
            k += sign;
        }
    }

    pub fn area(&self) -> f64 {
        (0..self.points.len())
            .map(|i| {
                let (a, b) = (self.points[i], self.points[self.next(i)]);
                (a[0] * b[1] - a[1] * b[0]) / 2.0
            })
            .sum()
    }

    pub(crate) fn reversed(&self) -> Self {
        let mut curves = self.curves.clone();
        curves.reverse();
        // The curve that led to the first point now leads away from it.
        curves.rotate_left(1);
        let mut points = self.points.clone();
        points.reverse();
        Self { points, curves }
    }
}

/// One step of a drawn outline.
pub enum Step {
    To(P),
    /// Through the first point to the second.
    Arc(P, P),
}

impl Sketch {
    fn one(points: Vec<P>, curve: Curve) -> Self {
        let curves = vec![curve; points.len()];
        Self {
            loops: vec![Loop { points, curves }],
        }
    }

    pub fn rect(size: P, r: f64, tolerance: f64) -> Result<Self> {
        let [x, y] = [size[0] / 2.0, size[1] / 2.0];
        if r == 0.0 {
            return Ok(Self::one(
                vec![[-x, -y], [x, -y], [x, y], [-x, y]],
                Curve::Line,
            ));
        }
        ensure!(
            r <= x.min(y) + 1e-9,
            "A corner radius of {r} does not fit a {} x {} rectangle.",
            size[0],
            size[1]
        );
        let r = r.min(x.min(y));
        let mut out = Loop::default();
        for (sx, sy, start) in [
            (1., -1., 270.),
            (1., 1., 0.),
            (-1., 1., 90.),
            (-1., -1., 180.),
        ] {
            let c = [sx * (x - r), sy * (y - r)];
            let (a, b) = (on_circle(c, r, start), on_circle(c, r, start + 90.0));
            out.arc(c, r, a, b, true, tolerance);
            out.push(b, Curve::Line);
        }
        Ok(Self { loops: vec![out] }.tidy())
    }

    pub fn circle(r: f64, tolerance: f64) -> Self {
        let n = segments(r, tolerance);
        Self::one(
            (0..n)
                .map(|i| on_circle([0.0; 2], r, 360.0 * i as f64 / n as f64))
                .collect(),
            Curve::Arc {
                center: [0.0; 2],
                r,
            },
        )
    }

    /// Corners on a circle of radius `r`, the first on +x.
    pub fn regular(sides: usize, r: f64) -> Self {
        Self::one(
            (0..sides)
                .map(|i| on_circle([0.0; 2], r, 360.0 * i as f64 / sides as f64))
                .collect(),
            Curve::Line,
        )
    }

    /// `length` over all, along x, with round ends.
    pub fn slot(length: f64, width: f64, tolerance: f64) -> Result<Self> {
        ensure!(length >= width, "A slot must be at least as long as wide.");
        Self::rect([length, width], width / 2.0, tolerance)
    }

    /// A closed outline. Crossing outlines are resolved, holes are cut with
    /// booleans.
    pub fn path(start: P, steps: &[Step], tolerance: f64) -> Result<Self> {
        let mut out = Loop::default();
        let mut at = start;
        for step in steps {
            match *step {
                Step::To(to) => {
                    out.push(at, Curve::Line);
                    at = to;
                }
                Step::Arc(via, to) => {
                    let (a, b) = (
                        [via[0] - at[0], via[1] - at[1]],
                        [to[0] - at[0], to[1] - at[1]],
                    );
                    let turn = a[0] * b[1] - a[1] * b[0];
                    ensure!(
                        turn.abs() > 1e-9 * (1.0 + distance(at, to).powi(2)),
                        "An arc's three points are on one line."
                    );
                    let (aa, bb) = (a[0] * a[0] + a[1] * a[1], b[0] * b[0] + b[1] * b[1]);
                    let c = [
                        (b[1] * aa - a[1] * bb) / (2.0 * turn),
                        (a[0] * bb - b[0] * aa) / (2.0 * turn),
                    ];
                    let r = c[0].hypot(c[1]);
                    ensure!(r < 1e5, "An arc is almost straight.");
                    let center = [at[0] + c[0], at[1] + c[1]];
                    out.arc(center, r, at, to, turn > 0.0, tolerance);
                    at = to;
                }
            }
        }
        if distance(at, start) > 1e-9 {
            out.push(at, Curve::Line);
        }
        ensure!(out.points.len() >= 3, "An outline needs at least 3 points.");
        if out.area() < 0.0 {
            out = out.reversed();
        }
        let out = Self { loops: vec![out] }.tidy();
        let clean = out.resolved()?;
        ensure!(clean.area() > 1e-9, "The outline encloses no area.");
        Ok(clean)
    }

    pub fn smooth(loops: Vec<Vec<P>>) -> Result<Self> {
        Self {
            loops: loops
                .into_iter()
                .map(|points| Loop {
                    curves: vec![Curve::Free; points.len()],
                    points,
                })
                .collect(),
        }
        .tidy()
        .resolved()
    }

    /// Drops repeated points and loops that enclose nothing.
    pub(crate) fn tidy(mut self) -> Self {
        for l in &mut self.loops {
            let mut i = 0;
            while l.points.len() > 1 && i < l.points.len() {
                let next = l.next(i);
                if distance(l.points[i], l.points[next]) < SHORT {
                    // Keep the point the following curve starts from.
                    l.points.remove(i);
                    l.curves.remove(i);
                } else {
                    i += 1;
                }
            }
        }
        self.loops
            .retain(|l| l.points.len() >= 3 && l.area().abs() > 1e-10);
        self
    }

    pub fn area(&self) -> f64 {
        self.loops.iter().map(Loop::area).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.loops.is_empty()
    }

    pub fn len(&self) -> usize {
        self.loops.iter().map(|l| l.points.len()).sum()
    }

    pub fn bounds(&self) -> Option<[P; 2]> {
        self.loops
            .iter()
            .flat_map(|l| &l.points)
            .fold(None, |b: Option<[P; 2]>, p| {
                let [a, z] = b.unwrap_or([*p, *p]);
                Some([
                    [a[0].min(p[0]), a[1].min(p[1])],
                    [z[0].max(p[0]), z[1].max(p[1])],
                ])
            })
    }

    /// Turned by `degrees`, mirrored across the y axis if asked, then moved.
    pub fn placed(&self, at: P, degrees: f64, mirror: bool) -> Self {
        let (sin, cos) = crate::mesh::sin_cos(degrees);
        let place = |p: P| {
            let x = if mirror { -p[0] } else { p[0] };
            [x * cos - p[1] * sin + at[0], x * sin + p[1] * cos + at[1]]
        };
        Self {
            loops: self
                .loops
                .iter()
                .map(|l| {
                    let moved = Loop {
                        points: l.points.iter().map(|&p| place(p)).collect(),
                        curves: l
                            .curves
                            .iter()
                            .map(|c| match *c {
                                Curve::Arc { center, r } => Curve::Arc {
                                    center: place(center),
                                    r,
                                },
                                other => other,
                            })
                            .collect(),
                    };
                    if mirror { moved.reversed() } else { moved }
                })
                .collect(),
        }
    }

    pub fn scaled(&self, s: f64) -> Self {
        let by = |p: P| [p[0] * s, p[1] * s];
        let mut out = self.clone();
        for l in &mut out.loops {
            for p in &mut l.points {
                *p = by(*p);
            }
            for c in &mut l.curves {
                if let Curve::Arc { center, r } = c {
                    (*center, *r) = (by(*center), *r * s);
                }
            }
        }
        out
    }

    fn section(&self) -> CrossSection {
        CrossSection::new(
            self.loops
                .iter()
                .map(|l| l.points.iter().map(|p| Vec2::new(p[0], p[1])).collect())
                .collect(),
        )
    }

    /// Overlapping loops merged and crossings resolved.
    pub(crate) fn resolved(&self) -> Result<Self> {
        recover(&self.section(), &[self])
    }

    pub fn combine(parts: &[Self], op: OpType) -> Result<Self> {
        let Some((first, rest)) = parts.split_first() else {
            return Ok(Self::default());
        };
        if rest.is_empty() {
            return Ok(first.clone());
        }
        let sections: Vec<_> = parts.iter().map(Self::section).collect();
        let out = match op {
            OpType::Subtract => {
                sections[0].difference(&CrossSection::batch_boolean(&sections[1..], OpType::Add))
            }
            _ => CrossSection::batch_boolean(&sections, op),
        };
        recover(&out, &parts.iter().collect::<Vec<_>>())
    }

    /// Grown by `d` (shrunk if negative). Corners become arcs, or stay sharp.
    pub fn offset(&self, d: f64, sharp: bool, tolerance: f64) -> Result<Self> {
        if d == 0.0 || self.is_empty() {
            return Ok(self.clone());
        }
        let mut raw = Self::default();
        for l in &self.loops {
            let n = l.points.len();
            // The outward normal at the start and end of each edge.
            let normal = |i: usize, end: bool| -> P {
                let (a, b) = (l.points[i], l.points[l.next(i)]);
                let chord = [b[0] - a[0], b[1] - a[1]];
                if let Curve::Arc { center, r } = l.curves[i] {
                    let p = if end { b } else { a };
                    let out = [(p[0] - center[0]) / r, (p[1] - center[1]) / r];
                    // Counter-clockwise around the center: outwards.
                    let mid = [a[0] - center[0], a[1] - center[1]];
                    let left = mid[0] * chord[1] - mid[1] * chord[0] > 0.0;
                    return if left { out } else { [-out[0], -out[1]] };
                }
                let len = chord[0].hypot(chord[1]);
                [chord[1] / len, -chord[0] / len]
            };
            let mut out = Loop::default();
            for i in 0..n {
                let (from, to) = (l.points[i], l.points[l.next(i)]);
                let (a, b) = (normal(i, false), normal(i, true));
                let curve = match l.curves[i] {
                    Curve::Arc { center, r } => {
                        let grown = r + d
                            * (a[0] * (from[0] - center[0]) + a[1] * (from[1] - center[1]))
                                .signum();
                        // An arc smaller than the offset turns inside out and
                        // the positive winding rule removes it.
                        if grown > 1e-9 {
                            Curve::Arc { center, r: grown }
                        } else {
                            Curve::Line
                        }
                    }
                    other => other,
                };
                out.push([from[0] + a[0] * d, from[1] + a[1] * d], curve);
                let end = [to[0] + b[0] * d, to[1] + b[1] * d];
                let next = normal(l.next(i), false);
                let turn = b[0] * next[1] - b[1] * next[0];
                let along = b[0] * next[0] + b[1] * next[1];
                if turn.abs() < 1e-9 && along > 0.0 {
                    continue;
                }
                let start = [to[0] + next[0] * d, to[1] + next[1] * d];
                if turn * d > 0.0 {
                    let sharpen = d / (1.0 + along);
                    if sharp && along > -0.9 {
                        out.push(end, Curve::Line);
                        out.push(
                            [
                                to[0] + (b[0] + next[0]) * sharpen,
                                to[1] + (b[1] + next[1]) * sharpen,
                            ],
                            Curve::Line,
                        );
                    } else {
                        out.arc(to, d.abs(), end, start, d > 0.0, tolerance);
                    }
                } else {
                    // Through the corner itself, so that what must vanish
                    // winds the other way.
                    out.push(end, Curve::Line);
                    out.push(to, Curve::Line);
                }
            }
            raw.loops.push(out);
        }
        ensure!(raw.len() <= POINTS * 4, "The outline is too detailed.");
        raw.resolved()
    }

    /// Convex corners rounded by `r`, and inner corners by `inner`.
    pub fn rounded(&self, r: f64, inner: f64, tolerance: f64) -> Result<Self> {
        let mut out = self.clone();
        for (d, sharp) in [(-r, true), (r, false), (inner, true), (-inner, false)] {
            out = out.offset(d, sharp, tolerance)?;
        }
        ensure!(
            !out.is_empty(),
            "A radius of {r} removes the whole outline."
        );
        Ok(out)
    }
}

/// Gives each edge of `section` the curve of the source edge it lies on.
fn recover(section: &CrossSection, sources: &[&Sketch]) -> Result<Sketch> {
    struct Segment {
        a: P,
        b: P,
        curve: Curve,
    }
    let segments: Vec<Segment> = sources
        .iter()
        .flat_map(|s| &s.loops)
        .flat_map(|l| {
            (0..l.points.len()).map(|i| Segment {
                a: l.points[i],
                b: l.points[l.next(i)],
                curve: l.curves[i],
            })
        })
        .collect();
    let polygons = section.to_polygons();
    let count: usize = polygons.iter().map(Vec::len).sum();
    ensure!(
        count <= POINTS && segments.len() <= POINTS * 4,
        "The outline is too detailed: over {POINTS} points."
    );
    let key = |p: P| [(p[0] / 1e-6).round() as i64, (p[1] / 1e-6).round() as i64];
    let mut corners: HashMap<[i64; 2], P> = HashMap::with_capacity(segments.len());
    for s in &segments {
        corners.entry(key(s.a)).or_insert(s.a);
    }
    let snap = |p: P| {
        let [x, y] = key(p);
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(c) = corners.get(&[x + dx, y + dy])
                    && distance(*c, p) < SNAP
                {
                    return *c;
                }
            }
        }
        p
    };
    // Straight sources need no lookup: an edge without a match is a line.
    let curved: Vec<&Segment> = segments.iter().filter(|s| s.curve != Curve::Line).collect();
    let mut out = Sketch::default();
    for polygon in polygons {
        let points: Vec<P> = polygon.iter().map(|p| snap([p.x, p.y])).collect();
        let curves = (0..points.len())
            .map(|i| {
                let (a, b) = (points[i], points[(i + 1) % points.len()]);
                let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
                let near = |s: &Segment, p: P, slack: f64| {
                    let d = [s.b[0] - s.a[0], s.b[1] - s.a[1]];
                    let len = d[0].hypot(d[1]).max(1e-12);
                    let q = [p[0] - s.a[0], p[1] - s.a[1]];
                    let along = (q[0] * d[0] + q[1] * d[1]) / len;
                    let off = (q[0] * d[1] - q[1] * d[0]) / len;
                    off.abs() < slack && along > -slack && along < len + slack
                };
                curved
                    .iter()
                    .find(|s| {
                        near(s, mid, SNAP) && near(s, a, SNAP * 2.0) && near(s, b, SNAP * 2.0)
                    })
                    .map_or(Curve::Line, |s| s.curve)
            })
            .collect();
        out.loops.push(Loop { points, curves });
    }
    Ok(out.tidy())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    const T: f64 = 0.001;

    fn exact_area(s: &Sketch) -> f64 {
        // Chords plus the circular segments the arcs add.
        s.loops
            .iter()
            .flat_map(|l| (0..l.points.len()).map(move |i| (l, i)))
            .map(|(l, i)| {
                let (a, b) = (l.points[i], l.points[l.next(i)]);
                let mut area = (a[0] * b[1] - a[1] * b[0]) / 2.0;
                if let Curve::Arc { center, r } = l.curves[i] {
                    let (p, q) = (
                        [a[0] - center[0], a[1] - center[1]],
                        [b[0] - center[0], b[1] - center[1]],
                    );
                    let turn = (p[0] * q[1] - p[1] * q[0]).atan2(p[0] * q[0] + p[1] * q[1]);
                    area += r * r * (turn - turn.sin()) / 2.0;
                }
                area
            })
            .sum()
    }

    fn arcs(s: &Sketch) -> Vec<f64> {
        let mut r: Vec<f64> = s
            .loops
            .iter()
            .flat_map(|l| &l.curves)
            .filter_map(|c| match c {
                Curve::Arc { r, .. } => Some((r * 1e6).round() / 1e6),
                _ => None,
            })
            .collect();
        r.sort_by(f64::total_cmp);
        r.dedup();
        r
    }

    #[test]
    fn keeps_circles_through_booleans() {
        let plate = Sketch::rect([40.0, 20.0], 3.0, T).unwrap();
        assert!((exact_area(&plate) - (800.0 - (4.0 - PI) * 9.0)).abs() < 1e-9);
        let hole = Sketch::circle(5.0, T).placed([10.0, 0.0], 0.0, false);
        let notch = Sketch::circle(4.0, T).placed([-20.0, 0.0], 0.0, false);
        let out = Sketch::combine(&[plate, hole, notch], OpType::Subtract).unwrap();
        assert_eq!(arcs(&out), [3.0, 4.0, 5.0]);
        assert_eq!(out.loops.len(), 2);
        let expected = 800.0 - (4.0 - PI) * 9.0 - 25.0 * PI - 8.0 * PI;
        assert!(
            (exact_area(&out) - expected).abs() < 2e-3,
            "{}",
            exact_area(&out) - expected
        );
    }

    #[test]
    fn offsets_exactly() {
        let l = Sketch::path(
            [0.0, 0.0],
            &[
                [30.0, 0.0],
                [30.0, 10.0],
                [10.0, 10.0],
                [10.0, 30.0],
                [0.0, 30.0],
            ]
            .map(Step::To),
            T,
        )
        .unwrap();
        let grown = l.offset(2.0, false, T).unwrap();
        // Five convex quarter arcs and one inner corner that stays sharp.
        let expected = 500.0 + 120.0 * 2.0 + 5.0 * PI - 4.0;
        assert!((exact_area(&grown) - expected).abs() < 1e-6);
        let back = grown.offset(-2.0, false, T).unwrap();
        // Shrinking leaves the inner corner round.
        assert!((exact_area(&back) - (500.0 + 4.0 - PI)).abs() < 1e-5);
        assert!((l.offset(1.0, true, T).unwrap().area() - (500.0 + 120.0 + 4.0)).abs() < 1e-6);
        assert!(l.offset(-6.0, false, T).unwrap().is_empty());
        let ring = Sketch::combine(
            &[Sketch::circle(10.0, T), Sketch::circle(6.0, T)],
            OpType::Subtract,
        )
        .unwrap();
        assert_eq!(arcs(&ring.offset(-1.0, false, T).unwrap()), [7.0, 9.0]);
        assert!(ring.offset(-2.5, false, T).unwrap().is_empty());
    }

    #[test]
    fn rounds_both_kinds_of_corner() {
        let l = Sketch::path(
            [0.0, 0.0],
            &[
                [30.0, 0.0],
                [30.0, 10.0],
                [10.0, 10.0],
                [10.0, 30.0],
                [0.0, 30.0],
            ]
            .map(Step::To),
            T,
        )
        .unwrap();
        for (inner, radii) in [(3.0, vec![2.0, 3.0]), (2.0, vec![2.0])] {
            let out = l.rounded(2.0, inner, T).unwrap();
            assert_eq!(arcs(&out), radii);
            let corner = 1.0 - PI / 4.0;
            let expected = 500.0 - 5.0 * corner * 4.0 + corner * inner * inner;
            let area = exact_area(&out);
            assert!((area - expected).abs() < 1e-5, "{area}");
        }
    }

    #[test]
    fn draws_arcs_and_mirrors() {
        // A half disc.
        let d = Sketch::path(
            [-5.0, 0.0],
            &[Step::To([5.0, 0.0]), Step::Arc([0.0, 5.0], [-5.0, 0.0])],
            T,
        )
        .unwrap();
        assert!((exact_area(&d) - 12.5 * PI).abs() < 1e-9);
        let m = d.placed([1.0, 2.0], 30.0, true);
        assert!((exact_area(&m) - 12.5 * PI).abs() < 1e-9);
        assert_eq!(arcs(&m), [5.0]);
        let crossed = [[10.0, 10.0], [10.0, 0.0], [0.0, 4.0]].map(Step::To);
        assert!(Sketch::path([0.0, 0.0], &crossed, T).is_ok());
        let flat = [[1.0, 1.0], [2.0, 2.0]].map(Step::To);
        assert!(Sketch::path([0.0, 0.0], &flat, T).is_err());
    }
}
