//! Threads, gears and holes.
use crate::{
    mesh::{Pose, V, add, cross, dot, mul, unit},
    shapes::{self, Extrude},
    sketch::{Curve, Loop, Sketch, Step, on_circle, segments},
    solid::{Body, Builder},
};
use anyhow::{Context, Result, ensure};
use meshbrep::Surface;
use std::f64::consts::PI;

/// How far cutters reach past the face they start from.
pub const OVER: f64 = 0.01;

/// ISO 261 coarse pitch and ISO 273 clearance holes: close, normal, loose.
const METRIC: [(&str, f64, f64, [f64; 3]); 19] = [
    ("M1.6", 1.6, 0.35, [1.7, 1.8, 2.0]),
    ("M2", 2.0, 0.4, [2.2, 2.4, 2.6]),
    ("M2.5", 2.5, 0.45, [2.7, 2.9, 3.1]),
    ("M3", 3.0, 0.5, [3.2, 3.4, 3.6]),
    ("M4", 4.0, 0.7, [4.3, 4.5, 4.8]),
    ("M5", 5.0, 0.8, [5.3, 5.5, 5.8]),
    ("M6", 6.0, 1.0, [6.4, 6.6, 7.0]),
    ("M8", 8.0, 1.25, [8.4, 9.0, 10.0]),
    ("M10", 10.0, 1.5, [10.5, 11.0, 12.0]),
    ("M12", 12.0, 1.75, [13.0, 13.5, 14.5]),
    ("M14", 14.0, 2.0, [15.0, 15.5, 16.5]),
    ("M16", 16.0, 2.0, [17.0, 17.5, 18.5]),
    ("M18", 18.0, 2.5, [19.0, 20.0, 21.0]),
    ("M20", 20.0, 2.5, [21.0, 22.0, 24.0]),
    ("M22", 22.0, 2.5, [23.0, 24.0, 26.0]),
    ("M24", 24.0, 3.0, [25.0, 26.0, 28.0]),
    ("M27", 27.0, 3.0, [28.0, 30.0, 32.0]),
    ("M30", 30.0, 3.5, [31.0, 33.0, 35.0]),
    ("M36", 36.0, 4.0, [37.0, 39.0, 42.0]),
];

/// Diameter, pitch and clearance holes of a metric size.
pub fn metric(size: &str) -> Result<(f64, f64, [f64; 3])> {
    METRIC
        .iter()
        .find(|m| m.0.eq_ignore_ascii_case(size))
        .map(|m| (m.1, m.2, m.3))
        .with_context(|| {
            let known: Vec<_> = METRIC.iter().map(|m| m.0).collect();
            format!(
                "Unknown size \"{size}\". Sizes: {}. Or give \"d\" and \"pitch\".",
                known.join(", ")
            )
        })
}

pub struct Thread {
    pub d: f64,
    pub pitch: f64,
    pub length: f64,
    /// The body to subtract for a nut, not the body of a bolt.
    pub internal: bool,
    /// Play on the diameter, taken from a bolt and added to a nut.
    pub clearance: f64,
    pub left: bool,
    pub chamfer: bool,
}

/// An ISO 68-1 thread standing on z = 0.
pub fn thread(name: &str, how: &Thread, tolerance: f64) -> Result<Body> {
    let (p, l) = (how.pitch, how.length);
    let play = how.clearance / 2.0 * if how.internal { 1.0 } else { -1.0 };
    let major = how.d / 2.0 + play;
    // 5/8 of the height of the full triangle.
    let deep = 0.625 * 0.75_f64.sqrt() * p;
    let minor = major - deep;
    ensure!(
        minor > 0.1 * major,
        "A pitch of {p} is too coarse for a thread of diameter {}.",
        how.d
    );
    ensure!(
        l / p <= 400.0,
        "A thread can have 400 turns, this one has {:.0}.",
        l / p
    );
    // The ridge is a little taller than the thread; a cylinder cuts it.
    let extra = 0.05 * p;
    let half = p / 16.0 - extra * (PI / 6.0).tan();
    let rows = [
        (-half, major + extra),
        (half, major + extra),
        (p * 0.375, minor),
        (p * 0.625, minor),
    ];
    let n = segments(major, tolerance);
    let turns = (l / p).ceil() as usize + 3;
    let m = rows.len() * turns;
    let start = -1.5 * p;
    let mut b = Builder::default();
    let mut column = vec![];
    for j in 0..n {
        column.push(b.positions.len() as u32);
        let angle = 360.0 * j as f64 / n as f64;
        // The first column also closes the last one, a turn higher.
        for i in 0..if j == 0 { m + rows.len() } else { m } {
            let (z, r) = rows[i % rows.len()];
            let [x, y] = on_circle([0.0; 2], r, angle);
            let turn = (i / rows.len()) as f64 + j as f64 / n as f64;
            b.vertex([x, y, start + z + p * turn]);
        }
    }
    let at = |j: usize, i: usize| {
        if j == n {
            column[0] + (i + rows.len()) as u32
        } else {
            column[j] + i as u32
        }
    };
    let skin = b.tag(&format!("{name}.thread"), Surface::Faceted);
    for j in 0..n {
        for i in 0..m - 1 {
            b.quad(at(j, i), at(j + 1, i), at(j + 1, i + 1), at(j, i + 1), skin);
        }
    }
    let low = b.vertex([0.0, 0.0, start - 2.0 * p]);
    let high = b.vertex([0.0, 0.0, start + (turns + 3) as f64 * p]);
    for j in 0..n {
        b.triangle(low, at(j + 1, 0), at(j, 0), skin);
        b.triangle(high, at(j, m - 1), at(j + 1, m - 1), skin);
    }
    for i in 0..rows.len() {
        b.triangle(low, at(0, i), at(0, i + 1), skin);
        b.triangle(high, at(0, m + i), at(0, m + i - 1), skin);
    }
    let mut ridge = b.build()?;
    if how.left {
        ridge = ridge.transformed(&[
            [-1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ])?;
    }
    let bevel = how.chamfer && l > 2.5 * deep;
    // A thread to cut with reaches past the faces it opens.
    let over = if how.internal { OVER } else { 0.0 };
    let outline = if bevel && !how.internal {
        vec![
            [minor, 0.0],
            [major, deep],
            [major, l - deep],
            [minor, l],
            [0.0, l],
        ]
    } else {
        vec![[major, -over], [major, l + over], [0.0, l + over]]
    };
    let steps: Vec<_> = outline.into_iter().map(Step::To).collect();
    let outline = Sketch::path([0.0, -over], &steps, tolerance)?;
    // An exact crest would meet the flanks' facets in arcs that bulge across
    // slivers, which no STEP reader accepts.
    let out = shapes::revolve(name, &outline, 360.0, tolerance)?
        .faceted()
        .intersection(&ridge)?;
    if !(bevel && how.internal) {
        return Ok(out);
    }
    // The mouth of a nut opens to a little more than the full diameter, so
    // that its rim stays clear of the thread's.
    let mouth = format!("{name}.mouth");
    let wide = major + 0.02 * p + over;
    let high = wide - minor;
    let low = shapes::frustum(&mouth, high, wide, minor, tolerance)?;
    let top = shapes::frustum(&mouth, high, minor, wide, tolerance)?;
    let at = |z: f64| Pose::shift([0.0, 0.0, z]);
    Body::union(&[
        out,
        low.faceted().placed(&at(-over))?,
        top.faceted().placed(&at(l + over - high))?,
    ])
}

pub struct Gear {
    pub module: f64,
    pub teeth: usize,
    /// Pressure angle in degrees.
    pub pressure: f64,
    /// Taken from the thickness of each tooth at the pitch circle.
    pub backlash: f64,
    /// Profile shift, in modules.
    pub shift: f64,
}

/// An involute gear's outline; the first tooth points along x.
pub fn gear(how: &Gear, tolerance: f64) -> Result<Sketch> {
    let (m, z) = (how.module, how.teeth as f64);
    ensure!(how.teeth >= 4, "A gear needs at least 4 teeth.");
    ensure!(
        (10.0..=35.0).contains(&how.pressure),
        "The pressure angle must be from 10 to 35 degrees."
    );
    let alpha = how.pressure.to_radians();
    let r = m * z / 2.0;
    let base = r * alpha.cos();
    let tip = r + m * (1.0 + how.shift);
    let root = r - m * (1.25 - how.shift);
    ensure!(root > 0.0, "The gear has no body left inside its teeth.");
    let thick = m * (PI / 2.0 + 2.0 * how.shift * alpha.tan()) - how.backlash;
    // Half of the tooth's angle at the point where the involute's angle is u.
    let involute = |u: f64| u - u.atan();
    let half = |u: f64| (thick / (2.0 * r) + involute(alpha.tan()) - involute(u)).to_degrees();
    let u_at = |radius: f64| ((radius / base).powi(2) - 1.0).max(0.0).sqrt();
    let (low, high) = (u_at(root.max(base)), u_at(tip));
    ensure!(
        half(high) > 0.0 && half(low) < 180.0 / z,
        "These teeth come to a point or run into each other. Change the backlash, the shift or \
         the pressure angle."
    );
    let steps = ((m / tolerance).sqrt() as usize).clamp(5, 16);
    let flank: Vec<(f64, f64)> = (0..=steps)
        .map(|k| {
            let u = low + (high - low) * k as f64 / steps as f64;
            (base * (1.0 + u * u).sqrt(), half(u))
        })
        .collect();
    let o = [0.0; 2];
    let mut out = Loop::default();
    for tooth in 0..how.teeth {
        let middle = 360.0 * tooth as f64 / z;
        let at = |(r, a): (f64, f64)| on_circle(o, r, (middle + a).rem_euclid(360.0));
        let foot = flank[0];
        if root < foot.0 - 1e-9 {
            out.push(at((root, -foot.1)), Curve::Line);
        }
        for &(r, a) in &flank[..steps] {
            out.push(at((r, -a)), Curve::Free);
        }
        let end = flank[steps];
        out.arc(o, end.0, at((end.0, -end.1)), at(end), true, tolerance);
        for &p in flank[1..].iter().rev() {
            out.push(at(p), Curve::Free);
        }
        let mut last = foot;
        if root < foot.0 - 1e-9 {
            out.push(at(foot), Curve::Line);
            last = (root, foot.1);
        }
        let next = 360.0 / z - foot.1;
        out.arc(o, last.0, at(last), at((last.0, next)), true, tolerance);
    }
    Sketch { loops: vec![out] }.tidy().resolved()
}

/// A gear's body; `helix` is the angle of the teeth at the pitch circle.
pub fn gear_body(name: &str, how: &Gear, h: f64, helix: f64, tolerance: f64) -> Result<Body> {
    ensure!(
        helix.abs() <= 45.0,
        "The helix angle can be up to 45 degrees."
    );
    let r = how.module * how.teeth as f64 / 2.0;
    let twist = (h * helix.to_radians().tan() / r).to_degrees();
    let how_far = Extrude {
        height: h,
        draft: 0.0,
        twist,
    };
    shapes::extrude(name, &gear(how, tolerance)?, &how_far, tolerance)
}

pub struct Hole {
    pub r: f64,
    /// Through everything when missing.
    pub depth: Option<f64>,
    /// Radius and depth.
    pub counterbore: Option<[f64; 2]>,
    /// Radius at the face and the whole angle in degrees.
    pub countersink: Option<[f64; 2]>,
}

/// Turns z towards `d`.
pub fn facing(d: V) -> Pose {
    let z = unit(d);
    let x = unit(if z[0].abs() < 0.9 {
        cross([0.0, 1.0, 0.0], z)
    } else {
        cross([0.0, 0.0, 1.0], z)
    });
    let x = if x == [0.0; 3] { [1.0, 0.0, 0.0] } else { x };
    let y = cross(z, x);
    Pose([0, 1, 2].map(|i| [x[i], y[i], z[i], 0.0]))
}

/// The body of a hole that starts at the origin and goes along z, with
/// `wall` more material around it.
pub fn drill(name: &str, how: &Hole, through: f64, wall: f64, tolerance: f64) -> Result<Body> {
    let over = OVER + wall;
    let bore = |label: &str, r: f64, depth: f64| {
        shapes::frustum(label, depth + over, r, r, tolerance)?
            .placed(&Pose::shift([0.0, 0.0, -over]))
    };
    let mut parts = vec![bore(
        name,
        how.r + wall,
        how.depth.map_or(through, |d| d + wall),
    )?];
    if let Some([r, depth]) = how.counterbore {
        ensure!(r > how.r, "The counterbore must be wider than the hole.");
        parts.push(bore(
            &format!("{name}.counterbore"),
            r + wall,
            depth + wall,
        )?);
    }
    if let Some([r, angle]) = how.countersink {
        ensure!(r > how.r, "The countersink must be wider than the hole.");
        ensure!(
            (30.0..=150.0).contains(&angle),
            "The countersink's angle must be from 30 to 150 degrees."
        );
        let label = format!("{name}.countersink");
        let slope = (angle / 2.0).to_radians().tan();
        // The cone moved outwards by the wall.
        let r = r + wall / (angle / 2.0).to_radians().cos();
        parts.push(shapes::frustum(&label, r / slope, r, 0.0, tolerance)?);
        parts.push(bore(&label, r, 0.0)?);
    }
    Body::union(&parts)
}

/// Every hole of one kind.
pub fn drills(one: &Body, points: &[V], direction: V) -> Result<Body> {
    let turn = facing(direction);
    let all = points
        .iter()
        .map(|&p| one.placed(&Pose::shift(p).after(&turn)))
        .collect::<Result<Vec<_>>>()?;
    Body::union(&all)
}

/// Far enough to leave a body from any of the points.
pub fn through(body: &Body, points: &[V], direction: V) -> f64 {
    let b = body.bounds();
    let d = unit(direction);
    let corners = (0..8).map(|i| {
        let pick = |axis: usize| {
            if i >> axis & 1 == 0 {
                b.min[axis]
            } else {
                b.max[axis]
            }
        };
        dot([pick(0), pick(1), pick(2)], d)
    });
    let far = corners.fold(f64::MIN, f64::max);
    let near = points.iter().map(|p| dot(*p, d)).fold(f64::MAX, f64::min);
    (far - near).max(OVER) + 1.0
}

/// `body` and everything it sweeps when its outermost part along `d` moves
/// on by `by`: a cavity that opens on that side.
pub fn opened(body: &Body, d: V, by: f64) -> Result<Body> {
    let turn = facing(d);
    let flat = body.placed(&turn.inverse())?;
    let b = flat.bounds();
    let size = b.size();
    let cap = shapes::cuboid(
        "open",
        [size[0] + 2.0, size[1] + 2.0, by + 2.0 * OVER + 1.0],
    )?
    .placed(&Pose::shift(add(
        mul(add(b.min, b.max), 0.5),
        [0.0, 0.0, size[2] / 2.0 - OVER],
    )))?;
    let moved = flat.placed(&Pose::shift([0.0, 0.0, by]))?;
    Body::union(&[flat, moved.intersection(&cap)?])?.placed(&turn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rays::{self, Rays};

    const T: f64 = 0.02;

    fn valid(body: &Body) -> f64 {
        let mesh = body.mesh().unwrap();
        assert_eq!((mesh.open_edges(), mesh.pieces().1), (0, 1));
        let brep = meshbrep::reconstruct(&body.exact().unwrap(), &Default::default()).unwrap();
        assert!(meshbrep::validate(&brep, 1e-6).is_valid());
        meshbrep::measure(&brep).unwrap().volume
    }

    #[test]
    fn a_nut_fits_its_bolt() {
        let (d, pitch, _) = metric("m10").unwrap();
        let mut how = Thread {
            d,
            pitch,
            length: 12.0,
            internal: false,
            clearance: 0.3,
            left: false,
            chamfer: true,
        };
        let bolt = thread("bolt", &how, T).unwrap();
        let b = bolt.bounds();
        assert!((b.max[0] - 4.85).abs() < 1e-9 && (b.max[2] - 12.0).abs() < 1e-9);
        let volume = valid(&bolt);
        // Between the core and the full rod.
        assert!(volume > PI * 3.9_f64.powi(2) * 12.0 * 0.95);
        assert!(volume < PI * 4.85_f64.powi(2) * 12.0);
        how.internal = true;
        let cut = thread("nut", &how, T).unwrap();
        let block = shapes::cuboid("nut", [16.0, 16.0, 12.0]).unwrap();
        let nut = block.difference(&cut).unwrap();
        valid(&nut);
        assert!(nut.intersection(&bolt).unwrap().volume() < 1e-6);
        // Half a turn without its rise, the ridges meet.
        let turned = bolt.placed(&Pose::turn([0.0, 0.0, 180.0])).unwrap();
        assert!(nut.intersection(&turned).unwrap().volume() > 10.0);
        how.left = true;
        valid(&thread("left", &how, T).unwrap());
    }

    #[test]
    fn meshing_gears_do_not_cut_into_each_other() {
        let how = |teeth| Gear {
            module: 2.0,
            teeth,
            pressure: 20.0,
            backlash: 0.1,
            shift: 0.0,
        };
        let (a, b) = (how(20), how(30));
        let one = gear_body("a", &a, 8.0, 0.0, T).unwrap();
        assert!((one.bounds().max[0] - 22.0).abs() < 1e-6);
        valid(&one);
        let two = gear_body("b", &b, 8.0, 0.0, T).unwrap();
        // A gap of the second gear faces the first gear's tooth.
        for step in 0..5 {
            let turn = 18.0 * f64::from(step) / 5.0;
            let first = one.placed(&Pose::turn([0.0, 0.0, turn])).unwrap();
            let second = two
                .placed(&Pose::shift([50.0, 0.0, 0.0]).after(&Pose::turn([
                    0.0,
                    0.0,
                    180.0 + 6.0 - turn * 20.0 / 30.0,
                ])))
                .unwrap();
            let shared = first.intersection(&second).unwrap().volume();
            assert!(shared < 0.02, "{turn}: {shared}");
            let trees = [first, second].map(|b| Rays::new(&b.mesh().unwrap()));
            assert!(rays::gap(&trees[0], &trees[1], 1.0) < 0.15);
        }
        valid(&gear_body("helical", &a, 8.0, 20.0, T).unwrap());
    }

    #[test]
    fn drills_holes_with_exact_seats() {
        let block = shapes::cuboid("block", [40.0, 20.0, 10.0]).unwrap();
        let hole = Hole {
            r: 1.7,
            depth: None,
            counterbore: Some([3.0, 3.0]),
            countersink: None,
        };
        let points = [[-10.0, 0.0, 10.0], [10.0, 0.0, 10.0]];
        let down = [0.0, 0.0, -1.0];
        let far = through(&block, &points, down);
        let cut = drills(&drill("hole", &hole, far, 0.0, T).unwrap(), &points, down).unwrap();
        let volume = valid(&block.difference(&cut).unwrap());
        let one = PI * (9.0 * 3.0 + 1.7 * 1.7 * 7.0);
        assert!((volume - (8000.0 - 2.0 * one)).abs() < 1e-3, "{volume}");
        for d in [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.6, 0.0, 0.8]] {
            let z = facing(d).direction([0.0, 0.0, 1.0]);
            assert!((0..3).all(|i| (z[i] - d[i]).abs() < 1e-12));
        }
    }
}
