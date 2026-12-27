//! What a maker asks before printing: is each part closed, will it hang in
//! the air, are its walls thick enough, do the parts fit, what is needed.
use crate::{
    eval::Built,
    mesh::{Mesh, Pose, V, add, cross, dot, mul, norm, sub, unit},
    model::{JointKind, Model, Part},
    rays::{self, Rays},
};
use anyhow::Result;
use serde::Serialize;
use std::fmt::Write;

/// Printers lay walls of about this many mm solid whatever the infill.
const SKIN: f64 = 1.2;

#[derive(Clone, Debug)]
pub struct Limits {
    /// Degrees from vertical a printer can do without support.
    pub overhang: f64,
    pub wall: f64,
    /// Play two printed parts need to move or be put together.
    pub clearance: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            overhang: 45.0,
            wall: 0.8,
            clearance: 0.2,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Spot {
    pub face: String,
    pub at: V,
    /// mm² of an overhang, mm of a wall.
    pub value: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Print {
    pub part: String,
    /// The direction that points up on the printer.
    pub up: V,
    pub closed: bool,
    pub pieces: usize,
    pub size: V,
    pub volume_cm3: f64,
    pub area_cm2: f64,
    pub mass_g: f64,
    pub triangles: usize,
    /// Area that rests on the bed.
    pub bed_mm2: f64,
    pub overhang_mm2: f64,
    /// Largest first.
    pub overhangs: Vec<Spot>,
    /// Thinnest first, one for each face.
    pub thin: Vec<Spot>,
    pub warnings: Vec<String>,
    /// By triangle, for the viewer: 1 hangs, 2 is thin.
    #[serde(skip)]
    pub marks: Vec<u8>,
}

/// Grams, with a solid skin and the infill inside it.
pub fn mass(part: &Part, volume: f64, area: f64) -> f64 {
    let skin = (area * SKIN).min(volume);
    (skin + (volume - skin) * part.infill) / 1000.0 * part.material.density
}

fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0 + 0.0
}

/// Of the six ways to put a part on the bed, the one with the least hanging
/// area, then the most area on the bed; as drawn if that is as good.
pub fn best_up(mesh: &Mesh, limits: &Limits) -> V {
    let b = mesh.bounds();
    let hang = -(limits.overhang.to_radians().sin() + 1e-6);
    let mut best = ([0.0, 0.0, 1.0], f64::MAX);
    for (axis, sign) in [
        (2, 1.0),
        (2, -1.0),
        (0, 1.0),
        (0, -1.0),
        (1, 1.0),
        (1, -1.0),
    ] {
        let bed = if sign > 0.0 { b.min[axis] } else { b.max[axis] };
        let (mut hanging, mut resting) = (0.0, 0.0);
        for t in 0..mesh.triangles.len() {
            let span = mesh.span(t);
            let size = norm(span) / 2.0;
            if size == 0.0 || span[axis] * sign / (2.0 * size) >= hang {
                continue;
            }
            if mesh.corners(t).iter().all(|p| (p[axis] - bed).abs() < 0.02) {
                resting += size;
            } else {
                hanging += size;
            }
        }
        // Tall and thin prints wobble, so a wide foot counts for a little.
        let cost = hanging - 0.1 * resting;
        if cost < best.1 - 1.0 {
            let mut up = [0.0; 3];
            up[axis] = sign;
            best = (up, cost);
        }
    }
    best.0
}

/// Separate pieces of material. The surface of a closed hollow is a piece of
/// the mesh too, but faces inwards.
fn outsides(mesh: &Mesh) -> usize {
    let (piece, count) = mesh.pieces();
    if count < 2 {
        return count;
    }
    let mut volume = vec![0.0; count];
    for (t, piece) in piece.iter().enumerate() {
        let [a, b, c] = mesh.corners(t);
        volume[*piece as usize] += dot(a, cross(b, c));
    }
    volume.iter().filter(|v| **v > 0.0).count().max(1)
}

/// `up` points away from the bed, in the part's own coordinates.
pub fn print(part: &Part, mesh: &Mesh, up: V, limits: &Limits) -> Print {
    let up = unit(up);
    let solid = mesh.solid();
    let area = mesh.area();
    let pieces = outsides(mesh);
    let bed = (mesh.positions.iter())
        .map(|p| dot(*p, up))
        .fold(f64::MAX, f64::min);
    let hang = -(limits.overhang.to_radians().sin() + 1e-6);
    let mut marks = vec![0; mesh.triangles.len()];
    let mut hanging = vec![(0.0, [0.0; 3]); mesh.faces.len()];
    let mut resting = 0.0;
    for (t, mark) in marks.iter_mut().enumerate() {
        let span = mesh.span(t);
        let size = norm(span) / 2.0;
        if size == 0.0 || dot(unit(span), up) >= hang {
            continue;
        }
        let corners = mesh.corners(t);
        if corners.iter().all(|p| dot(*p, up) - bed < 0.02) {
            resting += size;
            continue;
        }
        *mark = 1;
        let center = mul(add(add(corners[0], corners[1]), corners[2]), 1.0 / 3.0);
        let (sum, at) = &mut hanging[mesh.face[t] as usize];
        *sum += size;
        *at = add(*at, mul(center, size));
    }
    let mut overhangs: Vec<Spot> = hanging
        .into_iter()
        .zip(&mesh.faces)
        .filter(|((size, _), _)| *size > 0.05)
        .map(|((size, at), face)| Spot {
            face: face.label.clone(),
            at: mul(at, 1.0 / size).map(round),
            value: round(size),
        })
        .collect();
    overhangs.sort_by(|a, b| b.value.total_cmp(&a.value).then(a.face.cmp(&b.face)));
    let thin = thin(mesh, limits.wall, &mut marks);
    let overhang = overhangs.iter().map(|s| s.value).sum::<f64>();
    let closed = mesh.open_edges() == 0;
    let mut warnings = vec![];
    if !closed {
        warnings.push(format!(
            "The surface is open or folded at {} edges.",
            mesh.open_edges()
        ));
    }
    if pieces > 1 {
        warnings.push(format!(
            "The part is in {pieces} separate pieces. Some may hang in the air."
        ));
    }
    if let Some(s) = overhangs.first().filter(|_| overhang > 1.0) {
        warnings.push(format!(
            "{overhang:.0} mm² hang more than {:.0}° over nothing, most at {}. Print it another way \
             up or with support.",
            limits.overhang, s.face
        ));
    }
    if let Some(s) = thin.first() {
        warnings.push(format!(
            "The wall at {} is {:.2} mm, thinner than {} mm.",
            s.face, s.value, limits.wall
        ));
    }
    if resting < 0.02 * area && resting < 30.0 {
        warnings.push(format!(
            "Only {resting:.0} mm² rest on the bed. The part may come loose."
        ));
    }
    Print {
        part: part.id.clone(),
        up: up.map(round),
        closed,
        pieces,
        size: mesh.bounds().size().map(round),
        volume_cm3: round(solid.volume / 1000.0),
        area_cm2: round(area / 100.0),
        mass_g: round(mass(part, solid.volume, area)),
        triangles: mesh.triangles.len(),
        bed_mm2: round(resting),
        overhang_mm2: round(overhang),
        overhangs,
        thin,
        warnings,
        marks,
    }
}

/// Rays from the surface straight inwards to the wall's other side.
fn thin(mesh: &Mesh, wall: f64, marks: &mut [u8]) -> Vec<Spot> {
    const SAMPLES: f64 = 20_000.0;
    let rays = Rays::new(mesh);
    let each = (mesh.area() / SAMPLES).max(wall * wall / 4.0);
    // Allow a micron of rounding before marking a triangle or reporting its face.
    let limit = wall - 1e-3;
    let mut worst: Vec<Option<(f64, V)>> = vec![None; mesh.faces.len()];
    for (t, mark) in marks.iter_mut().enumerate() {
        let [a, b, c] = mesh.corners(t);
        let n = unit(mesh.span(t));
        if n == [0.0; 3] {
            continue;
        }
        let inside = mul(n, -1.0);
        let k = ((norm(mesh.span(t)) / 2.0 / each).sqrt().ceil() as usize).clamp(1, 40);
        for i in 0..k {
            for j in 0..k - i {
                let (u, v) = (
                    (i as f64 + 1.0 / 3.0) / k as f64,
                    (j as f64 + 1.0 / 3.0) / k as f64,
                );
                let p = add(a, add(mul(sub(b, a), u), mul(sub(c, a), v)));
                let Some(hit) = rays.first(p, inside, 1e-4, limit) else {
                    continue;
                };
                // The two sides of a sharp edge are close too, but no wall.
                let other = unit(mesh.span(hit.triangle as usize));
                if dot(other, n) > -0.9 {
                    continue;
                }
                *mark = 2;
                let place = &mut worst[mesh.face[t] as usize];
                if place.is_none_or(|(d, _)| hit.distance < d) {
                    *place = Some((hit.distance, p));
                }
            }
        }
    }
    let mut out: Vec<Spot> = worst
        .into_iter()
        .zip(&mesh.faces)
        .filter_map(|(w, face)| {
            w.map(|(d, at)| Spot {
                face: face.label.clone(),
                at: at.map(round),
                value: round(d),
            })
        })
        .collect();
    out.sort_by(|a, b| a.value.total_cmp(&b.value).then(a.face.cmp(&b.face)));
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    Overlap,
    Touching,
    Tight,
    Clear,
}

#[derive(Clone, Debug, Serialize)]
pub struct Pair {
    pub a: String,
    pub b: String,
    pub fit: Fit,
    /// Up to [`FAR`]; missing when the parts are farther apart.
    pub gap_mm: Option<f64>,
    pub overlap_mm3: f64,
    pub warning: Option<String>,
}

/// Gaps beyond this are not measured.
pub const FAR: f64 = 5.0;

/// Every pair of parts at the poses given, the closest first. Imported parts
/// have no solid to intersect: where they touch, they count as touching.
pub fn clearance(
    model: &Model,
    built: &[Built],
    poses: &[Pose],
    limits: &Limits,
) -> Result<Vec<Pair>> {
    let placed = built
        .iter()
        .zip(poses)
        .map(|(b, p)| b.body.as_ref().map(|b| b.placed(p)).transpose())
        .collect::<Result<Vec<_>>>()?;
    let moved: Vec<_> = (built.iter().zip(poses))
        .map(|(b, p)| b.mesh.moved(p))
        .collect();
    let bounds: Vec<_> = moved.iter().map(Mesh::bounds).collect();
    let trees: Vec<_> = moved.iter().map(Rays::new).collect();
    let mut out = vec![];
    for i in 0..placed.len() {
        for j in i + 1..placed.len() {
            let (p, q) = (bounds[i], bounds[j]);
            let far = (0..3).any(|k| p.min[k] > q.max[k] + FAR || q.min[k] > p.max[k] + FAR);
            let (a, b) = (&model.parts[i], &model.parts[j]);
            let mut pair = Pair {
                a: a.id.clone(),
                b: b.id.clone(),
                fit: Fit::Clear,
                gap_mm: None,
                overlap_mm3: 0.0,
                warning: None,
            };
            if !far {
                let shared = match (&placed[i], &placed[j]) {
                    (Some(p), Some(q)) => p.intersection(q)?.volume(),
                    _ => 0.0,
                };
                let gap = if shared > 1e-6 {
                    0.0
                } else {
                    rays::gap(&trees[i], &trees[j], FAR)
                };
                pair.gap_mm = (gap < FAR).then(|| round(gap));
                pair.overlap_mm3 = round(shared);
                if shared > 1e-3 {
                    pair.fit = Fit::Overlap;
                    pair.warning = Some(format!(
                        "{} and {} cut into each other by {shared:.2} mm³.",
                        a.name, b.name
                    ));
                } else if gap < 1e-3 {
                    pair.fit = Fit::Touching;
                } else if gap < limits.clearance - 1e-3 {
                    pair.fit = Fit::Tight;
                    pair.warning = Some(format!(
                        "{} and {} are {gap:.2} mm apart, less than the {} mm printed parts need.",
                        a.name, b.name, limits.clearance
                    ));
                }
            }
            out.push(pair);
        }
    }
    let gap = |p: &Pair| p.gap_mm.unwrap_or(f64::MAX);
    out.sort_by(|a, b| {
        (b.overlap_mm3.total_cmp(&a.overlap_mm3))
            .then(gap(a).total_cmp(&gap(b)))
            .then_with(|| (&a.a, &a.b).cmp(&(&b.a, &b.b)))
    });
    Ok(out)
}

#[derive(Clone, Debug, Serialize)]
pub struct Row {
    pub name: String,
    pub parts: Vec<String>,
    pub count: usize,
    pub material: String,
    pub bought: bool,
    pub size: V,
    pub volume_cm3: f64,
    pub mass_g: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Bill {
    pub rows: Vec<Row>,
    pub mass_g: f64,
    pub steps: Vec<String>,
}

/// Equal parts share a row.
pub fn bill(model: &Model, built: &[Built]) -> Bill {
    let mut rows: Vec<(usize, Row)> = vec![];
    for (i, (part, b)) in model.parts.iter().zip(built).enumerate() {
        let same = |j: usize| {
            let p: &Part = &model.parts[j];
            p.shape == part.shape
                && p.material.name == part.material.name
                && p.infill == part.infill
                && p.bought == part.bought
        };
        if let Some((_, row)) = rows.iter_mut().find(|(j, _)| same(*j)) {
            row.count += 1;
            row.parts.push(part.id.clone());
            continue;
        }
        let volume = b.mesh.solid().volume;
        rows.push((
            i,
            Row {
                name: part.name.clone(),
                parts: vec![part.id.clone()],
                count: 1,
                material: part.material.name.clone(),
                bought: part.bought,
                size: b.mesh.bounds().size().map(round),
                volume_cm3: round(volume / 1000.0),
                mass_g: round(mass(part, volume, b.mesh.area())),
            },
        ));
    }
    let rows: Vec<Row> = rows.into_iter().map(|(_, r)| r).collect();
    Bill {
        mass_g: round(rows.iter().map(|r| r.mass_g * r.count as f64).sum()),
        steps: steps(model),
        rows,
    }
}

/// The part that stands still first, then each part after the one it joins.
fn steps(model: &Model) -> Vec<String> {
    let first = model.parts.iter().position(|p| p.fixed).unwrap_or(0);
    let mut placed = vec![first];
    let mut out = vec![format!("Start with {}.", model.parts[first].name)];
    // Parts that come apart less sit deeper inside.
    let mut rest: Vec<usize> = (0..model.parts.len()).filter(|i| *i != first).collect();
    rest.sort_by(|&a, &b| norm(model.parts[a].explode).total_cmp(&norm(model.parts[b].explode)));
    while !rest.is_empty() {
        let ready = |i: usize| {
            (model.joints.iter())
                .filter(|j| j.child == i)
                .all(|j| placed.contains(&j.parent))
        };
        let at = rest.iter().position(|&i| ready(i)).unwrap_or(0);
        let i = rest.remove(at);
        placed.push(i);
        let name = &model.parts[i].name;
        out.push(match model.joints.iter().find(|j| j.child == i) {
            Some(j) => {
                let how = match j.kind {
                    JointKind::Fixed => "fix it",
                    JointKind::Revolute => "it turns",
                    JointKind::Prismatic => "it slides",
                    JointKind::Free => "it stays loose",
                };
                format!("Put {name} on {}; {how}.", model.parts[j.parent].name)
            }
            None => format!("Add {name}."),
        });
    }
    out
}

impl Bill {
    pub fn markdown(&self) -> String {
        let mut out = String::from(
            "| Part | Count | Material | Size, mm | Volume, cm³ | Mass, g |\n\
             |---|---:|---|---|---:|---:|\n",
        );
        let cell = |s: &str| s.replace('|', "\\|").replace('\n', " ");
        for r in &self.rows {
            let [x, y, z] = r.size;
            let bought = if r.bought { " (bought)" } else { "" };
            let _ = writeln!(
                out,
                "| {}{bought} | {} | {} | {x:.1} × {y:.1} × {z:.1} | {:.2} | {:.1} |",
                cell(&r.name),
                r.count,
                cell(&r.material),
                r.volume_cm3,
                r.mass_g
            );
        }
        let _ = writeln!(out, "\nTotal mass: {:.1} g\n", self.mass_g);
        for (i, s) in self.steps.iter().enumerate() {
            let _ = writeln!(out, "{}. {}", i + 1, s.replace('\n', " "));
        }
        out
    }

    pub fn csv(&self) -> String {
        let quoted = |s: &str| {
            // A cell that starts like a formula would run in a spreadsheet.
            let lead = if s.starts_with(['=', '+', '-', '@']) {
                "'"
            } else {
                ""
            };
            format!("\"{lead}{}\"", s.replace('"', "\"\""))
        };
        let mut out = String::from("part,count,material,bought,x_mm,y_mm,z_mm,volume_cm3,mass_g\n");
        for r in &self.rows {
            let _ = writeln!(
                out,
                "{},{},{},{},{},{},{},{},{}",
                quoted(&r.name),
                r.count,
                quoted(&r.material),
                r.bought,
                r.size[0],
                r.size[1],
                r.size[2],
                r.volume_cm3,
                r.mass_g
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval::Cache;
    use serde_json::{Value, json};

    fn model(parts: Value) -> (Model, Vec<Built>) {
        let model =
            Model::parse(&json!({"schema_version": 1, "parts": parts}).to_string()).unwrap();
        let built = model.build(&Cache::default()).unwrap();
        (model, built)
    }

    fn check(shape: Value) -> Print {
        let (m, b) = model(json!([{"id": "p", "shape": shape}]));
        print(&m.parts[0], &b[0].mesh, [0.0, 0.0, 1.0], &Limits::default())
    }

    #[test]
    fn finds_overhangs_thin_walls_and_loose_pieces() {
        let table = check(json!({"op": "union", "of": [
            {"op": "box", "name": "leg", "size": [4, 4, 20]},
            {"op": "box", "name": "top", "size": [30, 20, 3], "at": [0, 0, 19]}]}));
        assert_eq!(table.overhangs.len(), 1);
        assert_eq!(table.overhangs[0].face, "top.bottom");
        assert!((table.overhang_mm2 - 584.0).abs() < 1e-6);
        assert!((table.bed_mm2 - 16.0).abs() < 1e-6 && table.thin.is_empty());
        // 45 degrees is still fine, a little more is not.
        let cone = |r2: f64| check(json!({"op": "cone", "r1": 5, "r2": r2, "h": 10}));
        assert_eq!(cone(14.9).overhang_mm2, 0.0);
        assert!(cone(16.0).overhang_mm2 > 100.0);
        let tube = |wall: f64| {
            check(json!({"op": "difference", "of": [
                {"op": "cylinder", "r": 10, "h": 20},
                {"op": "cylinder", "name": "bore", "r": 10.0 - wall, "h": 30, "at": [0, 0, -5]}]}))
        };
        let thin = tube(0.5);
        assert!((thin.thin[0].value - 0.5).abs() < 0.03, "{:?}", thin.thin);
        assert!(tube(1.0).thin.is_empty());
        let loose = check(
            json!({"op": "linear_pattern", "count": 2, "step": [0, 0, 20],
            "of": {"op": "box", "size": [5, 5, 5]}}),
        );
        assert_eq!((loose.pieces, loose.closed), (2, true));
        assert!(loose.warnings[0].contains("2 separate"));
        let hollow = check(json!({"op": "shell", "wall": 2, "at": [50, 0, 0],
            "of": {"op": "box", "size": [40, 40, 40]}}));
        assert_eq!((hollow.pieces, hollow.closed), (1, true));
    }

    #[test]
    fn the_print_overlay_uses_the_same_wall_tolerance_as_the_report() {
        let plate = |h| check(json!({"op": "box", "size": [20, 10, h]}));
        // The report allows a micron of rounding at the 0.8 mm wall limit.
        let accepted = plate(0.7995);
        assert!(accepted.thin.is_empty());
        assert!(!accepted.marks.contains(&2));

        let thin = plate(0.79);
        assert_eq!(thin.thin.len(), 2);
        assert!(thin.thin.iter().all(|spot| spot.value == 0.79));
        assert!(thin.marks.contains(&2));
    }

    #[test]
    fn measures_gaps_and_overlaps() {
        let cube = json!({"op": "box", "size": [10, 10, 10]});
        let (m, b) = model(json!([
            {"id": "a", "shape": cube}, {"id": "b", "shape": cube, "at": [10.1, 0, 0]},
            {"id": "c", "shape": cube, "at": [0, 9, 0]}, {"id": "d", "shape": cube, "at": [0, 0, 10]},
            {"id": "e", "shape": cube, "at": [0, 0, 60]}]));
        let pairs = clearance(&m, &b, &m.poses(), &Limits::default()).unwrap();
        let fit = |x: &str, y: &str| pairs.iter().find(|p| p.a == x && p.b == y).unwrap();
        assert_eq!(fit("a", "b").fit, Fit::Tight);
        assert_eq!(fit("a", "b").gap_mm, Some(0.1));
        assert_eq!(fit("a", "c").overlap_mm3, 100.0);
        assert_eq!(fit("a", "d").fit, Fit::Touching);
        assert_eq!(
            (fit("a", "e").fit, fit("a", "e").gap_mm),
            (Fit::Clear, None)
        );
        assert_eq!(pairs[0].fit, Fit::Overlap);
        let bill = bill(&m, &b);
        assert_eq!((bill.rows.len(), bill.rows[0].count), (1, 5));
        assert!(bill.markdown().contains("| a | 5 |"));
        assert!(bill.csv().lines().count() == 2);
    }
}
