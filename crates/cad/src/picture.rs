//! Pictures without a window: a sheet of parallel projections, drawn on the
//! processor, for a model to look at its own work.
use crate::{
    mesh::{Bounds, Pose, V, add, cross, dot, mul, sub, unit},
    model::Material,
    shade::Shaded,
    text::{self, Align},
};
use anyhow::{Result, ensure};
use std::collections::HashMap;

/// Samples per pixel along each side.
const FINE: usize = 2;
const SHOTS: usize = 12;
const NOTHING: u32 = u32::MAX;
const PAPER: V = [0.965, 0.97, 0.98];
const INK: V = [0.09, 0.1, 0.13];

pub struct Item<'a> {
    pub shaded: &'a Shaded,
    pub material: &'a Material,
    pub pose: Pose,
    /// How far the part moves in a full exploded view.
    pub explode: V,
}

/// Where the viewer stands: degrees around z from the front, towards the right
/// side, and degrees above the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub az: f64,
    pub el: f64,
}

impl Camera {
    pub const NAMES: [&'static str; 7] = ["iso", "front", "right", "back", "left", "top", "bottom"];

    /// A name, or `az,el` in degrees.
    pub fn parse(s: &str) -> Option<Self> {
        let (az, el) = match s {
            "iso" => (35.0, 30.0),
            "front" => (0.0, 0.0),
            "right" => (90.0, 0.0),
            "back" => (180.0, 0.0),
            "left" => (270.0, 0.0),
            "top" => (0.0, 90.0),
            "bottom" => (0.0, -90.0),
            _ => {
                let (az, el) = s.split_once(',')?;
                (az.trim().parse().ok()?, el.trim().parse().ok()?)
            }
        };
        (f64::is_finite(az) && (-90.0..=90.0).contains(&el)).then_some(Self { az, el })
    }

    /// Right, up and towards the viewer.
    pub fn axes(&self) -> [V; 3] {
        let (sa, ca) = crate::mesh::sin_cos(self.az);
        let (se, ce) = crate::mesh::sin_cos(self.el);
        let back = [sa * ce, -ca * ce, se];
        let right = [ca, sa, 0.0];
        [right, cross(back, right), back]
    }
}

#[derive(Clone, Debug, Default)]
pub enum Paint {
    #[default]
    Material,
    /// By part and triangle, as in `analyze::Print::marks`.
    Marks(Vec<Vec<u8>>),
    /// By part and vertex of the mesh; the scale runs from 0 to `max`.
    Heat {
        values: Vec<Vec<f32>>,
        max: f64,
        unit: String,
    },
}

#[derive(Clone, Debug)]
pub struct Shot {
    pub title: String,
    pub camera: Camera,
    /// The axis and the place of a cut; the half towards the viewer is left out.
    pub cut: Option<(usize, f64)>,
    /// 0 to 1.
    pub explode: f64,
    pub paint: Paint,
}

impl Shot {
    pub fn new(title: &str, camera: Camera) -> Self {
        Self {
            title: title.into(),
            camera,
            cut: None,
            explode: 0.0,
            paint: Paint::Material,
        }
    }

    /// A camera, `exploded` or a cut such as `section y=0`, which goes through
    /// `middle` when it does not say where.
    pub fn parse(s: &str, middle: V) -> Option<Self> {
        let s = s.trim();
        if s == "exploded" {
            let mut shot = Self::new(s, Camera::parse("iso")?);
            shot.explode = 1.0;
            return Some(shot);
        }
        if let Some(cut) = s.strip_prefix("section") {
            let (axis, at) = cut.split_once('=').unwrap_or((cut, ""));
            let axis = ["x", "y", "z"].iter().position(|a| *a == axis.trim())?;
            let at = match at.trim() {
                "" => middle[axis],
                at => at.parse().ok().filter(|v: &f64| v.is_finite())?,
            };
            return Some(Self::section(axis, at));
        }
        Camera::parse(s).map(|camera| Self::new(s, camera))
    }

    /// Looks straight at a cut across the axis.
    pub fn section(axis: usize, at: f64) -> Self {
        let view = ["right", "front", "top"][axis.min(2)];
        let name = ["x", "y", "z"][axis.min(2)];
        Self {
            cut: Some((axis.min(2), at)),
            ..Self::new(
                &format!("section {name} = {}", short(at)),
                Camera::parse(view).expect("a known view"),
            )
        }
    }
}

/// Pixels in RGB, rows from the top.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

impl Image {
    pub fn png(&self) -> Result<Vec<u8>> {
        let mut out = vec![];
        let mut encoder = png::Encoder::new(&mut out, self.width as u32, self.height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&self.rgb)?;
        writer.finish()?;
        Ok(out)
    }
}

/// Every shot in a square of `side` pixels, up to three in a row.
pub fn sheet(items: &[Item], shots: &[Shot], side: usize) -> Result<Image> {
    ensure!(!items.is_empty(), "There is nothing to draw.");
    ensure!(
        (1..=SHOTS).contains(&shots.len()),
        "A picture can have 1 to {SHOTS} views."
    );
    let side = side.clamp(160, 1600);
    let tiles: Vec<Vec<u8>> = std::thread::scope(|scope| {
        let work: Vec<_> = (shots.iter())
            .map(|shot| scope.spawn(move || Tile::draw(items, shot, side)))
            .collect();
        (work.into_iter())
            .map(|w| w.join().map_err(|_| anyhow::anyhow!("A view failed.")))
            .collect::<Result<_>>()
    })?;
    let columns = match shots.len() {
        4 => 2,
        n => n.min(3),
    };
    let rows = shots.len().div_ceil(columns);
    let (width, height) = (columns * side, rows * side);
    let paper = PAPER.map(|c| (c * 255.0).round() as u8);
    let mut rgb = paper.repeat(width * height);
    for (i, tile) in tiles.iter().enumerate() {
        let (x, y) = (i % columns * side, i / columns * side);
        for (row, line) in tile.chunks_exact(side * 3).enumerate() {
            let at = ((y + row) * width + x) * 3;
            rgb[at..at + side * 3].copy_from_slice(line);
        }
    }
    Ok(Image { width, height, rgb })
}

/// Up to two decimals, without the zeros at the end.
fn short(v: f64) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

fn linear(c: V) -> V {
    c.map(|c| c.powf(2.2))
}

/// Blue over green and yellow to red.
pub fn heat(t: f64) -> V {
    const STOPS: [V; 5] = [
        [0.17, 0.28, 0.72],
        [0.12, 0.63, 0.75],
        [0.35, 0.75, 0.35],
        [0.98, 0.8, 0.2],
        [0.85, 0.15, 0.13],
    ];
    let t = if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) } * 4.0;
    let i = (t as usize).min(3);
    let f = t - i as f64;
    [0, 1, 2].map(|k| STOPS[i][k] * (1.0 - f) + STOPS[i + 1][k] * f)
}

#[derive(Clone, Copy)]
struct Sample {
    depth: f32,
    item: u32,
    triangle: u32,
    /// Weights of the second and the third corner.
    b: f32,
    c: f32,
    /// The inside of a part, seen through a cut.
    inner: bool,
}

struct Tile {
    /// Samples along each side.
    size: usize,
    samples: Vec<Sample>,
    color: Vec<V>,
    /// Samples per millimetre.
    scale: f64,
    middle: V,
    axes: [V; 3],
}

impl Tile {
    fn draw(items: &[Item], shot: &Shot, side: usize) -> Vec<u8> {
        let size = side * FINE;
        let axes = shot.camera.axes();
        let poses: Vec<Pose> = (items.iter())
            .map(|i| Pose::shift(mul(i.explode, shot.explode)).after(&i.pose))
            .collect();
        let placed: Vec<Vec<V>> = (items.iter().zip(&poses))
            .map(|(i, pose)| {
                (i.shaded.positions.iter())
                    .map(|p| pose.point(p.map(f64::from)))
                    .collect()
            })
            .collect();
        let all = || placed.iter().flatten().copied();
        let world = Bounds::of(all()).unwrap_or_default();
        let view = |p: V| axes.map(|a| dot(p, a));
        let flat = Bounds::of(all().map(view)).unwrap_or_default();
        let extent = flat.size()[0].max(flat.size()[1]).max(1e-3);
        let c = flat.center();
        let mut tile = Self {
            size,
            samples: vec![
                Sample {
                    depth: f32::MIN,
                    item: NOTHING,
                    triangle: 0,
                    b: 0.0,
                    c: 0.0,
                    inner: false
                };
                size * size
            ],
            color: vec![linear(PAPER); size * size],
            scale: size as f64 * 0.74 / extent,
            middle: add(
                add(mul(axes[0], c[0]), mul(axes[1], c[1])),
                mul(axes[2], c[2]),
            ),
            axes,
        };
        // The half that goes is the one towards the viewer.
        let cut = shot.cut.map(|(axis, at)| {
            let sign = if axes[2][axis] >= 0.0 { 1.0 } else { -1.0 };
            (axis, at, sign)
        });
        let gone = |p: V| cut.is_some_and(|(axis, at, sign)| (p[axis] - at) * sign > 0.0);
        for (i, item) in items.iter().enumerate() {
            for (t, corners) in item.shaded.triangles.iter().enumerate() {
                let p = corners.map(|v| placed[i][v as usize]);
                if !p.iter().all(|p| gone(*p)) {
                    tile.triangle(i as u32, t as u32, p, &gone);
                }
            }
        }
        if let Some((axis, at, _)) = cut
            && axes[2][axis].abs() > 1e-6
        {
            tile.cap(axis, at);
        }
        if shot.camera.el > 5.0 && cut.is_none() && shot.explode == 0.0 {
            tile.ground(&world);
        }
        tile.shade(items, &poses, shot);
        tile.outline(extent);
        for (i, item) in items.iter().enumerate() {
            // Edges name vertices of the mesh.
            let mut first = HashMap::new();
            for (v, source) in item.shaded.source.iter().enumerate() {
                first.entry(*source).or_insert(v);
            }
            for edge in &item.shaded.edges {
                let [a, b] = edge.map(|v| first.get(&v).map(|v| placed[i][*v]));
                if let (Some(a), Some(b)) = (a, b) {
                    tile.edge(a, b, extent, &gone);
                }
            }
        }
        tile.captions(shot, flat.size(), &world);
        tile.finish(side)
    }

    /// Samples right and up from the lower left corner, and depth in mm.
    fn project(&self, p: V) -> V {
        let d = sub(p, self.middle);
        let half = self.size as f64 / 2.0;
        [
            half + dot(d, self.axes[0]) * self.scale,
            half + dot(d, self.axes[1]) * self.scale,
            dot(d, self.axes[2]),
        ]
    }

    fn triangle(&mut self, item: u32, index: u32, world: [V; 3], gone: &impl Fn(V) -> bool) {
        let [p, q, r] = world.map(|p| self.project(p));
        let area = (q[0] - p[0]) * (r[1] - p[1]) - (r[0] - p[0]) * (q[1] - p[1]);
        if area.abs() < 1e-12 {
            return;
        }
        let last = self.size as f64 - 1.0;
        let range = |i: usize| {
            let low = p[i].min(q[i]).min(r[i]) - 0.5;
            let high = p[i].max(q[i]).max(r[i]) - 0.5;
            (
                low.ceil().clamp(0.0, last) as usize,
                high.floor().clamp(-1.0, last),
            )
        };
        let ((x0, x1), (y0, y1)) = (range(0), range(1));
        if x1 < 0.0 || y1 < 0.0 {
            return;
        }
        let clip = world.iter().any(|p| gone(*p));
        for y in y0..=y1 as usize {
            let fy = y as f64 + 0.5;
            for x in x0..=x1 as usize {
                let fx = x as f64 + 0.5;
                let b = ((fx - p[0]) * (r[1] - p[1]) - (r[0] - p[0]) * (fy - p[1])) / area;
                let c = ((q[0] - p[0]) * (fy - p[1]) - (fx - p[0]) * (q[1] - p[1])) / area;
                let a = 1.0 - b - c;
                if a < -1e-9 || b < -1e-9 || c < -1e-9 {
                    continue;
                }
                let depth = (a * p[2] + b * q[2] + c * r[2]) as f32;
                let sample = &mut self.samples[y * self.size + x];
                if depth <= sample.depth {
                    continue;
                }
                if clip {
                    let at = add(add(mul(world[0], a), mul(world[1], b)), mul(world[2], c));
                    if gone(at) {
                        continue;
                    }
                }
                *sample = Sample {
                    depth,
                    item,
                    triangle: index,
                    b: b as f32,
                    c: c as f32,
                    inner: area < 0.0,
                };
            }
        }
    }

    /// A ray that meets the inside of a part first went through the cut, so
    /// the sample belongs on the plane.
    fn cap(&mut self, axis: usize, at: f64) {
        let half = self.size as f64 / 2.0;
        let [right, up, back] = self.axes.map(|a| a[axis]);
        for (i, s) in self.samples.iter_mut().enumerate() {
            if s.inner {
                let u = ((i % self.size) as f64 + 0.5 - half) / self.scale;
                let v = ((i / self.size) as f64 + 0.5 - half) / self.scale;
                s.depth = ((at - self.middle[axis] - u * right - v * up) / back) as f32;
            }
        }
    }

    /// Lines every 10 mm (or 1, 100) on the ground around the model.
    fn ground(&mut self, world: &Bounds) {
        let size = world.size();
        let wide = size[0].max(size[1]).max(1e-3);
        let step = 10f64.powf((wide / 4.0).log10().floor().max(0.0));
        let back = self.axes[2];
        let half = self.size as f64 / 2.0;
        let thick = 0.6 / self.scale;
        for y in 0..self.size {
            for x in 0..self.size {
                let i = y * self.size + x;
                if self.samples[i].item != NOTHING {
                    continue;
                }
                let u = (x as f64 + 0.5 - half) / self.scale;
                let v = (y as f64 + 0.5 - half) / self.scale;
                let p = add(self.middle, add(mul(self.axes[0], u), mul(self.axes[1], v)));
                let p = add(p, mul(back, (world.min[2] - p[2]) / back[2]));
                let off = (0..2)
                    .map(|k| (world.min[k] - p[k]).max(p[k] - world.max[k]).max(0.0))
                    .fold(0.0, f64::max);
                let fade = 1.0 - off / (wide * 0.25);
                if fade <= 0.0 {
                    continue;
                }
                let near = (0..2)
                    .map(|k| (p[k] - (p[k] / step).round() * step).abs())
                    .fold(f64::MAX, f64::min);
                if near < thick {
                    let c = self.color[i];
                    self.color[i] = c.map(|c| c * (1.0 - 0.3 * fade));
                }
            }
        }
    }

    fn shade(&mut self, items: &[Item], poses: &[Pose], shot: &Shot) {
        let [right, up, back] = self.axes;
        let from = |r: f64, u: f64, b: f64| unit(add(add(mul(right, r), mul(up, u)), mul(back, b)));
        let lights = [
            (from(-0.5, 0.75, 0.75), 0.95),
            (from(0.9, 0.15, 0.5), 0.35),
            (from(0.1, -0.6, 0.4), 0.15),
        ];
        let shine = unit(add(lights[0].0, back));
        for (i, s) in self.samples.iter().enumerate() {
            if s.item == NOTHING {
                continue;
            }
            let at = s.item as usize;
            let (item, t) = (&items[at], s.triangle as usize);
            let base = linear(item.material.color);
            if s.inner {
                // Cut material, hatched so that it cannot be taken for a face.
                let (x, y) = (i % self.size, i / self.size);
                let line = (x + y + at * 7) % (9 * FINE) < FINE;
                let c = base.map(|c| 0.25 * c + 0.75 * (0.35 + 0.65 * c));
                self.color[i] = if line { c.map(|c| c * 0.45) } else { c };
                continue;
            }
            let corners = item.shaded.triangles[t].map(|v| v as usize);
            let weights = [1.0 - s.b - s.c, s.b, s.c].map(f64::from);
            let mut n = [0.0; 3];
            for (v, w) in corners.iter().zip(weights) {
                n = add(n, mul(item.shaded.normals[*v].map(f64::from), w));
            }
            let n = unit(poses[at].direction(n));
            let (base, gloss) = match &shot.paint {
                Paint::Material => (base, 1.0 - item.material.roughness),
                Paint::Marks(marks) => {
                    let mark = marks.get(at).and_then(|m| m.get(t)).copied();
                    let c = match mark {
                        Some(1) => [0.86, 0.16, 0.12],
                        Some(2) => [0.95, 0.6, 0.08],
                        _ => [0.72, 0.75, 0.79],
                    };
                    (linear(c), 0.1)
                }
                Paint::Heat { values, max, .. } => {
                    let value = values.get(at).filter(|v| !v.is_empty()).map(|values| {
                        (corners.iter().zip(weights))
                            .map(|(v, w)| {
                                let source = item.shaded.source[*v] as usize;
                                values.get(source).map_or(0.0, |v| f64::from(*v)) * w
                            })
                            .sum::<f64>()
                    });
                    let c = value.map_or([0.8, 0.82, 0.85], |v| heat(v / max.max(1e-12)));
                    (linear(c), 0.05)
                }
            };
            let mut light = 0.26 + 0.1 * n[2];
            for (d, power) in lights {
                light += power * dot(n, d).max(0.0) * 0.72;
            }
            let glint = dot(n, shine).max(0.0).powi(40) * 0.35 * gloss.clamp(0.0, 1.0);
            self.color[i] = base.map(|c| (c * light + glint).min(1.0));
        }
    }

    /// Dark where one part or one depth ends and another begins.
    fn outline(&mut self, extent: f64) {
        let step = (extent * 0.012) as f32;
        let mut dark = vec![];
        for y in 1..self.size - 1 {
            for x in 1..self.size - 1 {
                let i = y * self.size + x;
                let s = self.samples[i];
                let edge = [(i - 1, i + 1), (i - self.size, i + self.size)]
                    .iter()
                    .any(|(a, b)| {
                        let (a, b) = (self.samples[*a], self.samples[*b]);
                        if a.item != b.item || a.inner != b.inner {
                            return true;
                        }
                        s.item != NOTHING
                            && s.item == a.item
                            && (a.depth + b.depth - 2.0 * s.depth).abs() > step
                    });
                if edge {
                    dark.push(i);
                }
            }
        }
        for i in dark {
            self.color[i] = line_on(self.color[i], 0.8);
        }
    }

    fn edge(&mut self, a: V, b: V, extent: f64, gone: &impl Fn(V) -> bool) {
        let (p, q) = (self.project(a), self.project(b));
        let d = sub(q, p);
        let steps = d[0].abs().max(d[1].abs()).ceil().max(1.0);
        let slack = extent * 0.004;
        for k in 0..=steps as usize {
            let f = k as f64 / steps;
            if gone(add(mul(a, 1.0 - f), mul(b, f))) {
                continue;
            }
            let at = add(p, mul(d, f));
            // Two samples wide across the direction of the line.
            let side = if d[0].abs() > d[1].abs() {
                [0, 1]
            } else {
                [1, 0]
            };
            for w in 0..2 {
                let (x, y) = (at[0] as isize + side[0] * w, at[1] as isize + side[1] * w);
                let inside = 0..self.size as isize;
                if !inside.contains(&x) || !inside.contains(&y) {
                    continue;
                }
                let i = y as usize * self.size + x as usize;
                let s = self.samples[i];
                if s.item != NOTHING && !s.inner && at[2] + slack >= f64::from(s.depth) {
                    self.color[i] = line_on(self.color[i], 0.55);
                }
            }
        }
    }

    /// The name of the view, its size, a scale and the axes.
    fn captions(&mut self, shot: &Shot, size: V, world: &Bounds) {
        let full = self.size as f64;
        let letters = full * 0.028;
        let pad = full * 0.035;
        self.write(
            &shot.title,
            [pad, full - pad - letters / 2.0],
            letters,
            Align::Left,
            INK,
        );
        let straight = self.axes.iter().all(|a| a.iter().any(|c| c.abs() == 1.0));
        let sizes = if straight {
            format!("{} × {} mm", short(size[0]), short(size[1]))
        } else {
            let s = world.size();
            format!("{} × {} × {} mm", short(s[0]), short(s[1]), short(s[2]))
        };
        self.write(
            &sizes,
            [full - pad, full - pad - letters / 2.0],
            letters * 0.85,
            Align::Right,
            INK,
        );

        // The longest round length that fits a quarter of the picture.
        let room = full * 0.25 / self.scale;
        let ten = 10f64.powf(room.log10().floor());
        let bar = [5.0, 2.0, 1.0].iter().map(|m| m * ten).find(|b| *b <= room);
        let bar = bar.unwrap_or(ten);
        let (x1, y) = (full - pad, pad);
        let x0 = x1 - bar * self.scale;
        self.fill([x0, y, x1, y + full * 0.004], INK);
        for x in [x0, x1 - full * 0.003] {
            self.fill([x, y, x + full * 0.003, y + full * 0.014], INK);
        }
        let text = format!("{} mm", short(bar));
        self.write(
            &text,
            [x1, y + full * 0.034],
            letters * 0.8,
            Align::Right,
            INK,
        );

        if let Paint::Heat { max, unit, .. } = &shot.paint {
            let (x, wide, high) = (full - pad - full * 0.02, full * 0.02, full * 0.4);
            for k in 0..60 {
                let y = full * 0.3 + high * k as f64 / 60.0;
                self.fill(
                    [x, y, x + wide, y + high / 60.0 + 1.0],
                    heat(k as f64 / 59.0),
                );
            }
            for (value, y) in [(0.0, 0.3), (*max, 0.7)] {
                let text = format!("{} {unit}", short(value));
                self.write(
                    &text,
                    [x - pad * 0.3, full * y],
                    letters * 0.75,
                    Align::Right,
                    INK,
                );
            }
        }

        let origin = [pad * 2.0, pad * 2.0];
        let colors = [[0.8, 0.2, 0.18], [0.2, 0.58, 0.24], [0.2, 0.36, 0.82]];
        for (k, name) in ["x", "y", "z"].iter().enumerate() {
            let d = [self.axes[0][k], self.axes[1][k]];
            let long = d[0].hypot(d[1]);
            if long < 0.1 {
                continue;
            }
            let reach = full * 0.055;
            let steps = (reach * long) as usize;
            for s in 0..=steps {
                let f = reach * s as f64 / steps.max(1) as f64;
                let (x, y) = (origin[0] + d[0] * f, origin[1] + d[1] * f);
                self.fill([x, y, x + full * 0.004, y + full * 0.004], colors[k]);
            }
            let f = reach + letters * 0.7 / long;
            let at = [origin[0] + d[0] * f, origin[1] + d[1] * f];
            self.write(name, at, letters * 0.7, Align::Center, colors[k]);
        }
    }

    /// `x0, y0, x1, y1` in samples from the lower left corner.
    fn fill(&mut self, r: [f64; 4], color: V) {
        let clamp = |v: f64| v.round().clamp(0.0, self.size as f64) as usize;
        let [x0, y0, x1, y1] = r.map(clamp);
        for y in y0..y1 {
            self.color[y * self.size + x0..y * self.size + x1.max(x0)].fill(linear(color));
        }
    }

    /// `at` is the start, the middle or the end of the line, half way up a
    /// capital. Without the font the picture has no captions.
    fn write(&mut self, line: &str, at: [f64; 2], size: f64, align: Align, color: V) {
        let Ok(sketch) = text::text(line, size, "Helvetica", align, 0.3) else {
            return;
        };
        let Some([low, high]) = sketch.bounds() else {
            return;
        };
        let y0 = (at[1] + low[1]).floor().max(0.0) as usize;
        let y1 = ((at[1] + high[1]).ceil().max(0.0) as usize).min(self.size);
        for y in y0..y1 {
            let line = y as f64 + 0.5 - at[1];
            let mut turns = vec![];
            for l in &sketch.loops {
                for i in 0..l.points.len() {
                    let (p, q) = (l.points[i], l.points[l.next(i)]);
                    if (p[1] <= line) != (q[1] <= line) {
                        turns.push(p[0] + (q[0] - p[0]) * (line - p[1]) / (q[1] - p[1]));
                    }
                }
            }
            turns.sort_by(f64::total_cmp);
            for pair in turns.as_chunks::<2>().0 {
                let [a, b] = pair.map(|x| x + at[0]);
                self.fill([a, y as f64, b, y as f64 + 1.0], color);
            }
        }
    }

    fn finish(self, side: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(side * side * 3);
        for y in (0..side).rev() {
            for x in 0..side {
                let mut sum = [0.0; 3];
                for dy in 0..FINE {
                    for dx in 0..FINE {
                        sum = add(sum, self.color[(y * FINE + dy) * self.size + x * FINE + dx]);
                    }
                }
                let c = mul(sum, 1.0 / (FINE * FINE) as f64);
                out.extend(c.map(|c| (c.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8));
            }
        }
        out
    }
}

/// Dark on light material and light on dark.
fn line_on(c: V, t: f64) -> V {
    let bright = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    mix(c, if bright < 0.07 { [0.3; 3] } else { linear(INK) }, t)
}

fn mix(a: V, b: V, t: f64) -> V {
    add(mul(a, 1.0 - t), mul(b, t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::materials, shapes};

    fn pixel(image: &Image, x: f64, y: f64) -> [u8; 3] {
        let (x, y) = (
            (x * image.width as f64) as usize,
            (y * image.height as f64) as usize,
        );
        let at = (y * image.width + x) * 3;
        [image.rgb[at], image.rgb[at + 1], image.rgb[at + 2]]
    }

    #[test]
    fn shows_the_cavity_of_a_cut_box() {
        let outer = shapes::cuboid("box", [20.0, 20.0, 20.0]).unwrap();
        let room = shapes::cuboid("room", [12.0, 12.0, 12.0])
            .unwrap()
            .placed(&Pose::shift([0.0, 0.0, 4.0]))
            .unwrap();
        let mesh = outer.difference(&room).unwrap().mesh().unwrap();
        let shaded = Shaded::new(&mesh);
        let list = materials();
        let item = Item {
            shaded: &shaded,
            material: list.values().next().unwrap(),
            pose: Pose::IDENTITY,
            explode: [0.0; 3],
        };
        let whole = Shot::new("front", Camera::parse("front").unwrap());
        let image = sheet(&[item], &[whole, Shot::section(1, 0.0)], 300).unwrap();
        assert_eq!((image.width, image.height), (600, 300));
        let paper = pixel(&image, 0.02, 0.5);
        // The front is one flat face; the cut has a wall around a far face.
        assert_eq!(pixel(&image, 0.25, 0.5), pixel(&image, 0.12, 0.5));
        assert_ne!(pixel(&image, 0.25, 0.5), paper);
        let far = pixel(&image, 0.75, 0.5);
        assert_ne!(far, paper);
        let wall: Vec<_> = (0..20)
            .map(|k| pixel(&image, 0.5 + 0.075 + 0.002 * f64::from(k), 0.5))
            .collect();
        assert!(wall.iter().any(|c| *c != far && *c != paper));
        assert!(image.png().unwrap().starts_with(b"\x89PNG"));
    }

    #[test]
    fn views_look_where_they_say() {
        let axes = |s| Camera::parse(s).unwrap().axes();
        assert_eq!(axes("front"), [[1., 0., 0.], [0., 0., 1.], [0., -1., 0.]]);
        assert_eq!(axes("top"), [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]);
        assert_eq!(axes("right")[2], [1., 0., 0.]);
        assert!(Camera::parse("45, 20").is_some());
        assert!(Camera::parse("45,120").is_none() && Camera::parse("side").is_none());
    }
}
