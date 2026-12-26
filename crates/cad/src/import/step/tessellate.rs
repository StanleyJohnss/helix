//! A face as triangles: its boundary in the surface's parameters, filled and
//! then divided where it bends.
use super::{Step, Value, geometry};
use crate::import::{Budget, Soup};
use crate::mesh::{V, dot, sub};
use anyhow::{Context, Result, bail, ensure};
use geometry::{Frame, Surface, segments};
use manifold_rust::{linalg::Vec2, polygon};
use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::f64::consts::TAU;

/// Boundary points and loops of one face.
const BOUNDARY: usize = 10_000;
const LOOPS: usize = 2_000;

#[derive(Clone, Copy)]
struct Corner {
    at: [f64; 2],
    id: u32,
}

type Contour = Vec<Corner>;
pub(super) type Edges = HashMap<u32, Vec<V>>;

impl Step {
    /// Adds the face's triangles to `soup` and names its surface.
    pub(super) fn face(
        &self,
        face: u32,
        flip: bool,
        soup: &mut Soup,
        number: usize,
        edges: &mut Edges,
        budget: &mut Budget,
    ) -> Result<meshbrep::Surface> {
        let kind = self.kind(face)?;
        ensure!(
            kind == "ADVANCED_FACE" || kind == "FACE_SURFACE",
            "This STEP file uses {kind}, which is not supported."
        );
        let (surface, frame) = self.surface(self.reference(face, 2)?)?;
        let same = !matches!(self.arg(face, 3)?, Value::Name(n) if n == "F");
        let bounds = self.arg(face, 1)?.list();
        ensure!(bounds.len() <= LOOPS, "A STEP face has too many loops.");
        let mut loops = vec![];
        let mut total = 0;
        for bound in bounds {
            let bound = bound.id().context("A broken STEP face.")?;
            let mut points = self.boundary(self.reference(bound, 1)?, edges, budget)?;
            // So that the face is on the loop's left in parameter space.
            let along = !matches!(self.arg(bound, 2)?, Value::Name(n) if n == "F");
            if along != same {
                points.reverse();
            }
            total += points.len();
            ensure!(total <= BOUNDARY, "A STEP face has too long a boundary.");
            budget.points(points.len())?;
            loops.push(points);
        }
        let contours = unwrap(surface, &frame, &loops, soup)?;
        budget.polygon(contours.iter().map(Vec::len).sum())?;
        self.fill(
            surface,
            &frame,
            contours,
            same != flip,
            soup,
            number,
            budget,
        )?;
        let (o, z) = (frame.origin, frame.z);
        Ok(match surface {
            Surface::Plane => meshbrep::Surface::Plane {
                origin: o,
                normal: z,
            },
            Surface::Cylinder(radius) => meshbrep::Surface::Cylinder {
                origin: o,
                axis: z,
                radius,
            },
            Surface::Cone(r, slope) => meshbrep::Surface::Cone {
                apex: frame.world([0.0, 0.0, -r / slope]),
                axis: z.map(|x| x * slope.signum()),
                slope: slope.abs(),
            },
            Surface::Sphere(radius) => meshbrep::Surface::Sphere { center: o, radius },
            Surface::Torus(major_radius, minor_radius) => meshbrep::Surface::Torus {
                center: o,
                axis: z,
                major_radius,
                minor_radius,
            },
        })
    }

    fn surface(&self, id: u32) -> Result<(Surface, Frame)> {
        let kind = self.kind(id)?;
        let length = |n| -> Result<f64> {
            let r = self.number(id, n)? * self.length;
            ensure!(r > 0.0 && r <= 1e9, "A STEP surface has a bad radius.");
            Ok(r)
        };
        let surface = match kind {
            "PLANE" => Surface::Plane,
            "CYLINDRICAL_SURFACE" => Surface::Cylinder(length(2)?),
            "CONICAL_SURFACE" => {
                let r = self.number(id, 2)? * self.length;
                let slope = libm::tan(self.number(id, 3)? * self.angle);
                ensure!(
                    (0.0..=1e9).contains(&r) && slope.abs() > 1e-9 && slope.abs() < 1e9,
                    "A STEP cone has a bad shape."
                );
                Surface::Cone(r, slope)
            }
            "SPHERICAL_SURFACE" => Surface::Sphere(length(2)?),
            "TOROIDAL_SURFACE" => {
                let (major, minor) = (length(2)?, length(3)?);
                ensure!(
                    major > minor,
                    "A STEP torus that crosses itself is not supported."
                );
                Surface::Torus(major, minor)
            }
            // The outside of a torus whose tube reaches over its axis, as a
            // rounded corner has.
            "DEGENERATE_TOROIDAL_SURFACE" => {
                ensure!(
                    !matches!(self.arg(id, 4)?, Value::Name(n) if n == "F"),
                    "The inside of a STEP torus that crosses itself is not supported."
                );
                Surface::Torus(length(2)?, length(3)?)
            }
            _ => {
                // A complex instance: name the record that says the most.
                let names = self.entity(id)?.iter().map(|r| r.0.as_str());
                let name = names
                    .filter(|n| n.contains("SURFACE"))
                    .max_by_key(|n| n.len())
                    .unwrap_or(kind);
                bail!(
                    "This STEP file uses {name}, which is not supported: planes, cylinders, cones, spheres and tori are."
                );
            }
        };
        Ok((surface, self.placement(self.reference(id, 1)?)?))
    }

    /// The closed polygon of a loop, without repeating its first point.
    fn boundary(&self, id: u32, edges: &mut Edges, budget: &mut Budget) -> Result<Vec<V>> {
        match self.kind(id)? {
            "POLY_LOOP" => {
                let list = self.arg(id, 1)?.list();
                ensure!(
                    list.len() <= BOUNDARY,
                    "A STEP face has too long a boundary."
                );
                list.iter()
                    .map(|p| self.point(p.id().context("A broken STEP loop.")?))
                    .collect()
            }
            "EDGE_LOOP" => {
                let mut points = vec![];
                for use_ in self.arg(id, 1)?.list() {
                    let oriented = use_.id().context("A broken STEP loop.")?;
                    let edge = self.reference(oriented, 3)?;
                    let forward = !matches!(self.arg(oriented, 4)?, Value::Name(n) if n == "F");
                    let sampled = match edges.entry(edge) {
                        Entry::Occupied(known) => known.into_mut(),
                        Entry::Vacant(new) => new.insert(self.edge(edge, budget)?),
                    };
                    let n = sampled.len() - 1;
                    // Each edge gives all but its last point to the loop.
                    points.extend((0..n).map(|i| sampled[if forward { i } else { n - i }]));
                    ensure!(
                        points.len() <= BOUNDARY,
                        "A STEP face has too long a boundary."
                    );
                }
                Ok(points)
            }
            kind => bail!("This STEP file uses {kind}, which is not supported."),
        }
    }

    /// Points along an edge from its first vertex to its second.
    fn edge(&self, id: u32, budget: &mut Budget) -> Result<Vec<V>> {
        ensure!(
            self.kind(id)? == "EDGE_CURVE",
            "A broken STEP loop: #{id} is not an edge."
        );
        let vertex = |n| -> Result<V> { self.point(self.reference(self.reference(id, n)?, 1)?) };
        let (start, end) = (vertex(1)?, vertex(2)?);
        let closed = self.reference(id, 1)? == self.reference(id, 2)?;
        let same = !matches!(self.arg(id, 4)?, Value::Name(n) if n == "F");
        let mut curve = self.reference(id, 3)?;
        if matches!(
            self.kind(curve)?,
            "SURFACE_CURVE" | "SEAM_CURVE" | "INTERSECTION_CURVE"
        ) {
            curve = self.reference(curve, 1)?;
        }
        let mut points = match self.kind(curve)? {
            "LINE" => vec![start, end],
            kind @ ("CIRCLE" | "ELLIPSE") => {
                let frame = self.placement(self.reference(curve, 1)?)?;
                let a = self.number(curve, 2)? * self.length;
                let b = if kind == "CIRCLE" {
                    a
                } else {
                    self.number(curve, 3)? * self.length
                };
                ensure!(
                    a > 0.0 && b > 0.0 && a <= 1e9 && b <= 1e9,
                    "A STEP curve has a bad radius."
                );
                let angle = |p| {
                    let [x, y, _] = frame.local(p);
                    libm::atan2(y / b, x / a)
                };
                let sense = if same { 1.0 } else { -1.0 };
                let from = angle(start);
                let mut turn = (sense * (angle(end) - from)).rem_euclid(TAU);
                if closed || turn < 1e-9 {
                    turn = TAU;
                }
                let full = segments(a.max(b));
                let n = ((turn / TAU * full as f64).ceil() as usize).max(1);
                (0..=n)
                    .map(|i| {
                        let t = from + sense * turn * i as f64 / n as f64;
                        frame.world([a * libm::cos(t), b * libm::sin(t), 0.0])
                    })
                    .collect()
            }
            "B_SPLINE_CURVE_WITH_KNOTS" => self.spline(curve, start, end, closed, same, budget)?,
            kind => bail!("This STEP file uses {kind} edges, which are not supported."),
        };
        let last = points.len() - 1;
        (points[0], points[last]) = (start, end);
        budget.points(points.len())?;
        Ok(points)
    }

    fn spline(
        &self,
        id: u32,
        start: V,
        end: V,
        closed: bool,
        same: bool,
        budget: &mut Budget,
    ) -> Result<Vec<V>> {
        let broken = "A broken STEP spline.";
        let degree = self.number(id, 1)? as usize;
        let list = self.arg(id, 2)?.list();
        ensure!(
            (1..=10).contains(&degree) && list.len() > degree && list.len() <= 4096,
            broken
        );
        budget.points(list.len())?;
        let control = list
            .iter()
            .map(|p| self.point(p.id().context(broken)?))
            .collect::<Result<Vec<_>>>()?;
        let mut knots = vec![];
        for (times, knot) in self.arg(id, 6)?.list().iter().zip(self.arg(id, 7)?.list()) {
            let times = times.number().context(broken)? as usize;
            ensure!(times <= control.len() + degree + 1 - knots.len(), broken);
            knots.extend(std::iter::repeat_n(knot.number().context(broken)?, times));
        }
        ensure!(
            knots.len() == control.len() + degree + 1 && knots.is_sorted(),
            broken
        );
        let (low, high) = (knots[degree], knots[control.len()]);
        ensure!(high > low, broken);
        let n = (control.len() * 8).clamp(32, 512);
        let at = |a: f64, b: f64, i: usize| {
            geometry::spline(degree, &knots, &control, a + (b - a) * i as f64 / n as f64)
        };
        // The edge may use only part of the curve: find its ends.
        let (mut from, mut to) = if same { (low, high) } else { (high, low) };
        if !closed {
            let fine = n * 4;
            let nearest = |p: V| {
                let t = |i: usize| low + (high - low) * i as f64 / fine as f64;
                let far = |i| {
                    let d = sub(geometry::spline(degree, &knots, &control, t(i)), p);
                    dot(d, d)
                };
                t((0..=fine)
                    .min_by(|&a, &b| far(a).total_cmp(&far(b)))
                    .unwrap_or(0))
            };
            (from, to) = (nearest(start), nearest(end));
            ensure!(from != to, broken);
        }
        Ok((0..=n).map(|i| at(from, to, i)).collect())
    }

    #[allow(clippy::too_many_arguments)]
    fn fill(
        &self,
        surface: Surface,
        frame: &Frame,
        contours: Vec<Contour>,
        outward: bool,
        soup: &mut Soup,
        number: usize,
        budget: &mut Budget,
    ) -> Result<()> {
        let [su, sv] = surface.scale();
        let mut corners: Vec<Corner> = vec![];
        let mut boundary = HashSet::new();
        let mut polygons = vec![];
        let origin = contours
            .first()
            .and_then(|c| c.first())
            .map_or([0.0; 2], |c| c.at);
        for contour in &contours {
            let base = corners.len();
            for i in 0..contour.len() {
                boundary.insert(edge(base + i, base + (i + 1) % contour.len()));
            }
            corners.extend(contour);
            polygons.push(
                contour
                    .iter()
                    .map(|c| Vec2 {
                        x: (c.at[0] - origin[0]) * su,
                        y: (c.at[1] - origin[1]) * sv,
                    })
                    .collect(),
            );
        }
        let mut work: Vec<[usize; 3]> = polygon::triangulate(&polygons, -1.0, true)
            .into_iter()
            .map(|t| [t.x as usize, t.y as usize, t.z as usize])
            .filter(|t| t.iter().all(|&i| i < corners.len()))
            .collect();
        // The widest step a triangle's edge may take across the surface.
        let mut step = match surface {
            Surface::Plane => [f64::INFINITY; 2],
            Surface::Sphere(_) | Surface::Torus(..) => [su, sv].map(|r| TAU / segments(r) as f64),
            _ => [TAU / segments(su) as f64, f64::INFINITY],
        };
        // The boundary is shared with the neighbour and stays as it is, so
        // no step may be narrower than its widest one.
        for &(a, b) in &boundary {
            if corners[a].id != corners[b].id {
                for (k, width) in step.iter_mut().enumerate() {
                    if width.is_finite() {
                        *width = width.max(1.2 * (corners[a].at[k] - corners[b].at[k]).abs());
                    }
                }
            }
        }
        // Edges already divided are reused by the triangle on the other side.
        let mut middles: HashMap<(usize, usize), usize> = HashMap::new();
        while let Some(t) = work.pop() {
            let longest = (0..3)
                .filter(|&k| !boundary.contains(&edge(t[k], t[(k + 1) % 3])))
                .map(|k| {
                    let (a, b) = (corners[t[k]].at, corners[t[(k + 1) % 3]].at);
                    let wide = ((a[0] - b[0]) / step[0]).abs();
                    (k, wide.max(((a[1] - b[1]) / step[1]).abs()))
                })
                .filter(|(_, width)| *width > 1.01)
                .max_by(|a, b| a.1.total_cmp(&b.1));
            let Some((k, _)) = longest else {
                budget.triangles(1)?;
                let [a, b, c] = t.map(|i| corners[i].id);
                let triangle = if outward { [a, b, c] } else { [a, c, b] };
                soup.triangle(triangle, number as u32);
                continue;
            };
            let [a, b, c] = [t[k], t[(k + 1) % 3], t[(k + 2) % 3]];
            let middle = match middles.get(&edge(a, b)) {
                Some(&m) => m,
                None => {
                    budget.points(1)?;
                    let at = [0, 1].map(|i| (corners[a].at[i] + corners[b].at[i]) / 2.0);
                    let id = soup.vertex(surface.point(frame, at))?;
                    corners.push(Corner { at, id });
                    middles.insert(edge(a, b), corners.len() - 1);
                    corners.len() - 1
                }
            };
            ensure!(
                work.len() <= budget.limits.triangles,
                "A STEP face is too large."
            );
            work.extend([[a, middle, c], [middle, b, c]]);
        }
        Ok(())
    }
}

fn edge(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

/// Signed, counter-clockwise positive.
fn area(c: &[Corner]) -> f64 {
    let Some(first) = c.first() else { return 0.0 };
    (0..c.len())
        .map(|i| {
            let [ax, ay] = [0, 1].map(|k| c[i].at[k] - first.at[k]);
            let [bx, by] = [0, 1].map(|k| c[(i + 1) % c.len()].at[k] - first.at[k]);
            ax * by - ay * bx
        })
        .sum::<f64>()
        / 2.0
}

/// The turn of `from` that brings it nearest to `to`.
fn near(from: f64, to: f64) -> f64 {
    from + ((to - from) / TAU).round() * TAU
}

/// A loop's points in parameter space, each near the one before. At a pole or
/// an apex u is free: the boundary runs along that line of parameter space,
/// the way that keeps the face on its left.
fn parameters(
    surface: Surface,
    frame: &Frame,
    points: &[V],
    periodic: [bool; 2],
    soup: &mut Soup,
) -> Result<Contour> {
    let n = points.len();
    let start = (0..n)
        .find(|&i| !surface.singular(frame, points[i]))
        .context("A STEP loop lies on a pole.")?;
    let mut contour: Contour = vec![];
    for i in 0..n {
        let p = points[(start + i) % n];
        let mut at = surface.parameters(frame, p);
        let id = soup.vertex(p)?;
        let Some(last) = contour.last().copied() else {
            contour.push(Corner { at, id });
            continue;
        };
        if !surface.singular(frame, p) {
            for k in 0..2 {
                if periodic[k] {
                    at[k] = near(at[k], last.at[k]);
                }
            }
            contour.push(Corner { at, id });
            continue;
        }
        if last.id == id {
            continue;
        }
        let next = (i + 1..=n)
            .map(|j| points[(start + j) % n])
            .find(|&q| !surface.singular(frame, q))
            .context("A STEP loop lies on a pole.")?;
        // A lower end is crossed towards greater u, an upper one back.
        let way = match surface {
            Surface::Cone(_, slope) => slope.signum(),
            _ => -at[1].signum(),
        };
        let mut across = (way * (surface.parameters(frame, next)[0] - last.at[0])).rem_euclid(TAU);
        if across < 1e-9 {
            across = TAU;
        }
        let pieces = (across / TAU * 24.0).ceil() as usize;
        contour.extend((0..=pieces).map(|k| Corner {
            at: [last.at[0] + way * across * k as f64 / pieces as f64, at[1]],
            id,
        }));
    }
    Ok(contour)
}

/// The loops in parameter space, the outer one first and counter-clockwise,
/// the holes clockwise inside it.
fn unwrap(
    surface: Surface,
    frame: &Frame,
    loops: &[Vec<V>],
    soup: &mut Soup,
) -> Result<Vec<Contour>> {
    const WRAPS: &str =
        "This STEP file has a face that wraps its surface without a seam, which is not supported.";
    let periodic = [
        !matches!(surface, Surface::Plane),
        matches!(surface, Surface::Torus(..)),
    ];
    let mut flat: Vec<Contour> = vec![];
    // Loops that go once round the axis, with the way they go.
    let mut round: Vec<(Contour, f64)> = vec![];
    for points in loops.iter().filter(|l| l.len() >= 2) {
        let contour = parameters(surface, frame, points, periodic, soup)?;
        let (first, last) = (contour[0].at, contour[contour.len() - 1].at);
        let turns = [0, 1].map(|k| {
            if periodic[k] {
                ((near(first[k], last[k]) - first[k]) / TAU).round()
            } else {
                0.0
            }
        });
        match turns {
            [0.0, 0.0] => flat.push(contour),
            [u, 0.0] if u.abs() == 1.0 => round.push((contour, u)),
            _ => bail!(WRAPS),
        }
    }
    if !round.is_empty() {
        // Two rings of a tube without a seam: cut it open between them.
        let straight = matches!(surface, Surface::Cylinder(_) | Surface::Cone(..));
        ensure!(
            straight && round.len() == 2 && round[0].1 == -round[1].1,
            WRAPS
        );
        let (mut second, turn) = round.pop().context(WRAPS)?;
        let (mut first, other) = round.pop().context(WRAPS)?;
        let mut end = first[0];
        end.at[0] += other * TAU;
        first.push(end);
        let gap = |c: &Corner| (near(c.at[0], end.at[0]) - end.at[0]).abs();
        let start = (0..second.len())
            .min_by(|&a, &b| gap(&second[a]).total_cmp(&gap(&second[b])))
            .unwrap_or(0);
        second.rotate_left(start);
        let mut last = end.at[0];
        for c in &mut second {
            c.at[0] = near(c.at[0], last);
            last = c.at[0];
        }
        let mut close = second[0];
        close.at[0] += turn * TAU;
        second.push(close);
        first.extend(second);
        flat.push(first);
    }
    let outer = (0..flat.len())
        .max_by(|&a, &b| area(&flat[a]).abs().total_cmp(&area(&flat[b]).abs()))
        .context("A STEP face has no boundary; whole spheres and tori are not supported.")?;
    flat.swap(0, outer);
    let low = |c: &Contour, k: usize| c.iter().map(|c| c.at[k]).fold(f64::INFINITY, f64::min);
    let from = [low(&flat[0], 0), low(&flat[0], 1)];
    for (i, contour) in flat.iter_mut().enumerate() {
        if i > 0 {
            // A hole may have been unwrapped a turn away from its face.
            for k in 0..2 {
                if periodic[k] {
                    let middle =
                        contour.iter().map(|c| c.at[k]).sum::<f64>() / contour.len() as f64;
                    let turns = ((middle - from[k]) / TAU).floor() * TAU;
                    contour.iter_mut().for_each(|c| c.at[k] -= turns);
                }
            }
        }
        if (area(contour) > 0.0) != (i == 0) {
            contour.reverse();
        }
    }
    Ok(flat)
}
