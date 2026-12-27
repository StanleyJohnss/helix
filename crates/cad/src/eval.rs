//! Turns the tree of operations of each part into a solid. Every subtree is
//! kept under a hash of its text and of the parameters it reads, so a slider
//! only rebuilds what depends on it.
use crate::{
    blend::{self, Blend, Select},
    expr,
    features::{self, Gear, Hole, OVER, Thread},
    fields::{Fields, Scope},
    mesh::{Mesh, Pose, V, dot},
    model::{Model, placement},
    shapes::{self, Extrude},
    sketch::{P, Sketch, Step},
    solid::Body,
    text::{self, Align},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use manifold_rust::types::OpType;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const DEPTH: usize = 48;
const STACK: usize = 32 << 20;
const NODES: usize = 20_000;
/// Copies one pattern or loop may make.
const COPIES: usize = 2_000;
/// Triangles kept for later, about 100 MB.
const KEPT: usize = 1_500_000;
const PATIENCE: Duration = Duration::from_secs(30);

const FLAT: &str = "rect, circle, polygon, slot, path, text, gear, offset, round";
const SOLID: &str = "box, cylinder, cone, sphere, torus, extrude, revolve, loft, sweep, thread, \
                     gear, hole, fillet, chamfer, shell, hull";
const BOTH: &str = "union, difference, intersection, linear_pattern, circular_pattern, repeat, \
                    mirror, scale, move, use";

#[derive(Clone)]
enum Made {
    Body(Box<Body>),
    Sketch(Sketch),
}

impl Made {
    fn weight(&self) -> usize {
        match self {
            Self::Body(b) => b.triangles() + 50,
            Self::Sketch(s) => s.len() + 20,
        }
    }
}

struct Kept {
    made: Made,
    used: u64,
}

/// Finished subtrees, shared by evaluations of one document.
#[derive(Default)]
pub struct Cache {
    kept: Mutex<(HashMap<[u64; 2], Kept>, u64, usize)>,
    pub reused: AtomicUsize,
    pub built: AtomicUsize,
}

impl Cache {
    fn get(&self, key: [u64; 2]) -> Option<Made> {
        let mut kept = crate::lock_cache(&self.kept);
        kept.1 += 1;
        let now = kept.1;
        let entry = kept.0.get_mut(&key)?;
        entry.used = now;
        self.reused.fetch_add(1, Ordering::Relaxed);
        Some(entry.made.clone())
    }

    fn put(&self, key: [u64; 2], made: Made) {
        self.built.fetch_add(1, Ordering::Relaxed);
        let mut kept = crate::lock_cache(&self.kept);
        let (map, used, weight) = &mut *kept;
        *weight += made.weight();
        if let Some(old) = map.insert(key, Kept { made, used: *used }) {
            *weight -= old.made.weight();
        }
        if *weight > KEPT {
            let mut old: Vec<_> = map.iter().map(|(k, v)| (v.used, *k)).collect();
            old.sort_unstable();
            for (_, key) in old {
                if *weight <= KEPT / 2 {
                    break;
                }
                if let Some(gone) = map.remove(&key) {
                    *weight -= gone.made.weight();
                }
            }
        }
    }
}

pub struct Built {
    /// The exact solid; an imported part has only triangles.
    pub body: Option<Body>,
    pub mesh: Mesh,
}

impl helix_cad_schema::Builder for Cache {
    type Part = Built;
    fn build(&self, model: &Model) -> Result<Vec<Built>> {
        let until = Instant::now() + PATIENCE;
        let one = |i: usize| -> Result<Built> {
            let part = &model.parts[i];
            let path = format!("model.parts[{i}].shape");
            let eval = Eval {
                tolerance: model.tolerance,
                cache: self,
                nodes: AtomicUsize::new(0),
                until,
            };
            let body = eval.body(&model.scope, &part.shape, &path, None, 0)?;
            ensure!(!body.is_empty(), "{path}: nothing is left of this part.");
            Ok(Built {
                mesh: body.mesh()?,
                body: Some(body),
            })
        };
        let workers = std::thread::available_parallelism()
            .map_or(4, usize::from)
            .min(model.parts.len());
        let next = AtomicUsize::new(0);
        let mut out: Vec<Option<Result<Built>>> = (0..model.parts.len()).map(|_| None).collect();
        let slots = Mutex::new(&mut out);
        std::thread::scope(|s| {
            for _ in 0..workers {
                let work = || {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= model.parts.len() {
                            break;
                        }
                        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            one(i)
                        }))
                        .unwrap_or_else(|_| {
                            Err(anyhow!(
                                "model.parts[{i}].shape: the geometry library failed on this shape."
                            ))
                        });
                        // Each worker owns a distinct index. A failed write to a
                        // different slot cannot invalidate this worker's result.
                        let mut slots = slots.lock().unwrap_or_else(|e| e.into_inner());
                        slots[i] = Some(built);
                    }
                };
                // Deep trees need more stack than a thread usually has.
                std::thread::Builder::new()
                    .stack_size(STACK)
                    .spawn_scoped(s, work)?;
            }
            anyhow::Ok(())
        })?;
        out.into_iter().flatten().collect()
    }
}

struct Eval<'c> {
    tolerance: f64,
    cache: &'c Cache,
    nodes: AtomicUsize,
    until: Instant,
}

/// What a wall does to a shape: the shape moved inwards by `t` (outwards if
/// negative), going on through the faces that look towards `open`.
struct Wall<'a> {
    t: f64,
    open: &'a [V],
}

impl Wall<'_> {
    fn opens(&self, d: V) -> bool {
        self.open.iter().any(|o| dot(*o, d) > 1.0 - 1e-9)
    }

    /// From and to along an axis of a shape that reaches from `a` to `b`.
    fn span(&self, a: f64, b: f64, axis: V) -> [f64; 2] {
        let low = if self.opens(axis.map(|v| -v)) {
            a - OVER
        } else {
            a + self.t
        };
        let high = if self.opens(axis) {
            b + OVER
        } else {
            b - self.t
        };
        [low, high]
    }
}

const Z: V = [0.0, 0.0, 1.0];

fn side(word: &str, path: &str) -> Result<V> {
    Ok(match word {
        "top" => Z,
        "bottom" => [0.0, 0.0, -1.0],
        "right" => [1.0, 0.0, 0.0],
        "left" => [-1.0, 0.0, 0.0],
        "back" => [0.0, 1.0, 0.0],
        "front" => [0.0, -1.0, 0.0],
        _ => bail!("{path}: expected top, bottom, left, right, front or back, not \"{word}\"."),
    })
}

/// `x`, `y`, `z` or a direction.
fn direction(f: &Fields, key: &'static str, default: V) -> Result<V> {
    let d = match f.get(key) {
        None => default,
        Some(Value::String(s)) => match s.as_str() {
            "x" => [1.0, 0.0, 0.0],
            "y" => [0.0, 1.0, 0.0],
            "z" => Z,
            other => side(other, &f.at(key))?,
        },
        Some(v) => f.scope.numbers::<3>(v, &f.at(key))?,
    };
    let unit = crate::mesh::unit(d);
    ensure!(
        unit != [0.0; 3],
        "{}: expected a direction, not zero.",
        f.at(key)
    );
    Ok(unit)
}

fn points<const N: usize>(f: &Fields, key: &'static str) -> Result<Vec<[f64; N]>> {
    let list = f
        .need(key)?
        .as_array()
        .with_context(|| format!("{}: expected a list of points.", f.at(key)))?;
    ensure!(
        list.len() <= COPIES,
        "{}: at most {COPIES} points.",
        f.at(key)
    );
    list.iter()
        .enumerate()
        .map(|(i, v)| f.scope.numbers::<N>(v, &format!("{}[{i}]", f.at(key))))
        .collect()
}

/// Places of a pattern's copies.
fn places(f: &Fields, op: &str) -> Result<Vec<Pose>> {
    let count = f.count("count", COPIES)?;
    if op == "linear_pattern" {
        let step = f.vec_or("step", [0.0; 3])?;
        let count2 = f.try_count("count2", COPIES)?.unwrap_or(1);
        let step2 = f.vec_or("step2", [0.0; 3])?;
        ensure!(count * count2 <= COPIES, "{}: too many copies.", f.path);
        return Ok((0..count2)
            .flat_map(|j| (0..count).map(move |i| (i as f64, j as f64)))
            .map(|(i, j)| Pose::shift([0, 1, 2].map(|k| step[k] * i + step2[k] * j)))
            .collect());
    }
    let angle = f.num_or("angle", 360.0)?;
    let axis = direction(f, "axis", Z)?;
    let center = f.vec_or("center", [0.0; 3])?;
    let whole = (angle.abs() - 360.0).abs() < 1e-9;
    let gaps = if whole { count } else { (count - 1).max(1) };
    Ok((0..count)
        .map(|i| Pose::about(center, axis, angle * i as f64 / gaps as f64))
        .collect())
}

/// Matrix of a mirror through `center`, square to `n`.
fn mirrored(n: V, center: V) -> [[f64; 4]; 3] {
    let d = 2.0 * dot(n, center);
    [0, 1, 2].map(|i| {
        let mut row = [0.0; 4];
        for j in 0..3 {
            row[j] = f64::from(u8::from(i == j)) - 2.0 * n[i] * n[j];
        }
        row[3] = d * n[i];
        row
    })
}

/// A size such as "M5", or `d` and `pitch`.
fn thread_size(f: &Fields) -> Result<(f64, f64)> {
    let known = f.try_text("size")?.map(features::metric).transpose()?;
    let d = f.try_size("d")?.or(known.map(|k| k.0));
    let pitch = f.try_size("pitch")?.or(known.map(|k| k.1));
    match (d, pitch) {
        (Some(d), Some(p)) => Ok((d, p)),
        _ => bail!(
            "{}: give \"size\" (such as \"M10\") or \"d\" and \"pitch\".",
            f.path
        ),
    }
}

fn hole(f: &Fields) -> Result<Hole> {
    let fit = f.try_text("fit")?.unwrap_or("normal");
    let r = match f.try_text("size")? {
        Some(size) => {
            let (d, pitch, clear) = features::metric(size)?;
            let d = match fit {
                "close" => clear[0],
                "normal" => clear[1],
                "loose" => clear[2],
                "tap" => d - pitch,
                _ => bail!("{}: expected close, normal, loose or tap.", f.at("fit")),
            };
            f.try_radius()?.unwrap_or(d / 2.0)
        }
        None => f.radius()?,
    };
    let part = |key: &'static str| {
        f.get(key)
            .map(|v| Fields::new(v, f.at(key), f.scope))
            .transpose()
    };
    let mut out = Hole {
        r,
        depth: f.try_size("depth")?,
        counterbore: None,
        countersink: None,
    };
    if let Some(c) = part("counterbore")? {
        out.counterbore = Some([c.radius()?, c.size("depth")?]);
        c.finish()?;
    }
    if let Some(c) = part("countersink")? {
        out.countersink = Some([c.radius()?, c.num_or("angle", 90.0)?]);
        c.finish()?;
    }
    Ok(out)
}

fn gear(f: &Fields) -> Result<Gear> {
    Ok(Gear {
        module: f.size("module")?,
        teeth: f.count("teeth", 400)?,
        pressure: f.num_or("pressure_angle", 20.0)?,
        backlash: f.num_or("backlash", 0.0)?,
        shift: f.num_or("shift", 0.0)?,
    })
}

/// Two hashes with different starts: a clash would show a wrong shape.
struct Twice([DefaultHasher; 2]);

impl Hasher for Twice {
    fn write(&mut self, bytes: &[u8]) {
        self.0.iter_mut().for_each(|h| h.write(bytes));
    }

    fn finish(&self) -> u64 {
        self.0[0].finish()
    }
}

impl Eval<'_> {
    fn key(&self, kind: u8, scope: &Scope, value: &Value, name: Option<&str>) -> [u64; 2] {
        let mut h = Twice([DefaultHasher::new(), DefaultHasher::new()]);
        h.0[1].write_u8(1);
        (kind, self.tolerance.to_bits(), name).hash(&mut h);
        // Named shapes can form long chains before the evaluator checks depth.
        // Visit each definition once and hash each key just before its value.
        let mut shapes = HashSet::new();
        let mut pending = vec![(None::<&str>, value)];
        while let Some((key, v)) = pending.pop() {
            if let Some(key) = key {
                key.hash(&mut h);
            }
            match v {
                Value::Null => 0u8.hash(&mut h),
                Value::Bool(b) => (1u8, b).hash(&mut h),
                Value::Number(n) => (2u8, n.as_f64().map(f64::to_bits)).hash(&mut h),
                Value::String(s) => {
                    (3u8, s).hash(&mut h);
                    for word in expr::names(s) {
                        if let Some(v) = scope.values.get(word) {
                            v.to_bits().hash(&mut h);
                        }
                    }
                    if let Some(shape) = scope.shapes.get(s)
                        && shapes.insert(s)
                    {
                        pending.push((None, shape));
                    }
                }
                Value::Array(l) => {
                    (4u8, l.len()).hash(&mut h);
                    pending.extend(l.iter().rev().map(|v| (None, v)));
                }
                Value::Object(m) => {
                    (5u8, m.len()).hash(&mut h);
                    pending.extend(m.iter().rev().map(|(k, v)| (Some(k.as_str()), v)));
                }
            }
        }
        [h.0[0].finish(), h.0[1].finish()]
    }

    fn step(&self, path: &str, depth: usize) -> Result<()> {
        ensure!(
            depth <= DEPTH,
            "{path}: operations are nested over {DEPTH} deep. Does a shape use itself?"
        );
        ensure!(
            self.nodes.fetch_add(1, Ordering::Relaxed) < NODES,
            "{path}: the part has over {NODES} operations."
        );
        ensure!(
            Instant::now() < self.until,
            "{path}: the model takes over {} seconds to build. Use fewer copies, a coarser \
             \"tolerance\" or simpler shapes.",
            PATIENCE.as_secs()
        );
        Ok(())
    }

    fn body(
        &self,
        scope: &Scope,
        value: &Value,
        path: &str,
        name: Option<&str>,
        depth: usize,
    ) -> Result<Body> {
        self.step(path, depth)?;
        let key = self.key(0, scope, value, name);
        if let Some(Made::Body(b)) = self.cache.get(key) {
            return Ok(*b);
        }
        let body = self
            .solid(scope, value, path, name, depth)
            .map_err(|e| located(e, path))?;
        self.cache.put(key, Made::Body(Box::new(body.clone())));
        Ok(body)
    }

    fn sketch(&self, scope: &Scope, value: &Value, path: &str, depth: usize) -> Result<Sketch> {
        self.step(path, depth)?;
        let key = self.key(1, scope, value, None);
        if let Some(Made::Sketch(s)) = self.cache.get(key) {
            return Ok(s);
        }
        let sketch = self
            .flat(scope, value, path, depth)
            .map_err(|e| located(e, path))?;
        self.cache.put(key, Made::Sketch(sketch.clone()));
        Ok(sketch)
    }

    /// The nodes of `of`, a list or one, without those whose `when` is 0.
    fn of<'v>(&self, f: &Fields<'v>) -> Result<Vec<(&'v Value, String)>> {
        let value = f.need("of")?;
        let list = match value.as_array() {
            Some(l) => l
                .iter()
                .enumerate()
                .map(|(i, v)| (v, format!("{}[{i}]", f.at("of"))))
                .collect(),
            None => vec![(value, f.at("of"))],
        };
        let mut out = vec![];
        for (v, path) in list {
            let wanted = match v.get("when") {
                Some(w) => f.scope.number(w, &format!("{path}.when"))? != 0.0,
                None => true,
            };
            if wanted {
                out.push((v, path));
            }
        }
        Ok(out)
    }

    fn bodies(&self, f: &Fields, name: Option<&str>, depth: usize) -> Result<Vec<Body>> {
        self.of(f)?
            .into_iter()
            .map(|(v, path)| self.body(f.scope, v, &path, name, depth + 1))
            .collect()
    }

    /// `of`, joined when it is a list.
    fn one(&self, f: &Fields, name: Option<&str>, depth: usize) -> Result<Body> {
        let mut all = self.bodies(f, name, depth)?;
        if all.len() == 1 {
            return Ok(all.remove(0));
        }
        Body::union(&all)
    }

    fn flats(&self, f: &Fields, depth: usize) -> Result<Vec<Sketch>> {
        self.of(f)?
            .into_iter()
            .map(|(v, path)| self.sketch(f.scope, v, &path, depth + 1))
            .collect()
    }

    fn drawn(&self, f: &Fields, depth: usize) -> Result<Sketch> {
        self.sketch(f.scope, f.need("sketch")?, &f.at("sketch"), depth + 1)
    }

    fn shape<'v>(&self, f: &Fields<'v>) -> Result<(&'v Value, String)> {
        let name = f.text("shape")?;
        let shape = f.scope.shapes.get(name).with_context(|| {
            let known: Vec<_> = f.scope.shapes.keys().map(String::as_str).collect();
            format!(
                "{}: unknown shape \"{name}\". Shapes: {}.",
                f.at("shape"),
                known.join(", ")
            )
        })?;
        Ok((shape, format!("model.shapes.{name}")))
    }

    /// The scope of each turn of a loop.
    fn turns(&self, f: &Fields) -> Result<Vec<Scope>> {
        let count = f.count("count", COPIES)?;
        let var = f.try_text("var")?.unwrap_or("i");
        ensure!(
            expr::is_name(var) && !f.scope.values.contains_key(var),
            "{}: \"{var}\" cannot name the counter. Choose a name no parameter has.",
            f.at("var")
        );
        Ok((0..count)
            .map(|i| {
                let mut scope = f.scope.clone();
                scope.values.insert(var.to_owned(), i as f64);
                scope
            })
            .collect())
    }

    fn solid(
        &self,
        scope: &Scope,
        value: &Value,
        path: &str,
        given: Option<&str>,
        depth: usize,
    ) -> Result<Body> {
        let f = Fields::new(value, path, scope)?;
        let op = f.text("op")?;
        f.get("when");
        let own = f.try_text("name")?.or(given);
        if let Some(name) = own {
            ensure!(
                !name.is_empty() && !name.contains(['.', '~', ' ', '/', '&', '=']),
                "{}: a name cannot be empty or contain spaces or . ~ / & =.",
                f.at("name")
            );
        }
        let name = own.unwrap_or(op);
        let t = self.tolerance;
        let pose = placement(&f)?;
        let body = match op {
            "box" => {
                let size = f.need("size")?;
                let size = f.scope.numbers::<3>(size, &f.at("size"))?;
                for s in size {
                    crate::fields::check_size(s, &f.at("size"))?;
                }
                shapes::cuboid(name, size)?
            }
            "cylinder" => {
                let (r, h) = (f.radius()?, f.size("h")?);
                shapes::frustum(name, h, r, r, t)?
            }
            "cone" => {
                let (r1, r2) = cone(&f)?;
                shapes::frustum(name, f.size("h")?, r1, r2, t)?
            }
            "sphere" => shapes::sphere(name, f.radius()?, t)?,
            "torus" => shapes::torus(name, f.size("major")?, f.size("minor")?, t)?,
            "extrude" => {
                let how = extrusion(&f)?;
                shapes::extrude(name, &self.drawn(&f, depth)?, &how, t)?
            }
            "revolve" => {
                let angle = f.num_or("angle", 360.0)?;
                shapes::revolve(name, &self.drawn(&f, depth)?, angle, t)?
            }
            "loft" => {
                let mut sections = vec![];
                for (v, path) in f.list("sections")? {
                    let s = Fields::new(v, path, scope)?;
                    sections.push((self.drawn(&s, depth)?, placement(&s)?));
                    s.finish()?;
                }
                shapes::loft(name, &sections, f.flag("smooth", false)?)?
            }
            "sweep" => {
                let section = self.drawn(&f, depth)?;
                let path = self.path(&f)?;
                shapes::sweep(name, &section, &path)?
            }
            "thread" => {
                let (d, pitch) = thread_size(&f)?;
                let how = Thread {
                    d,
                    pitch,
                    length: f.size("length")?,
                    internal: f.flag("internal", false)?,
                    clearance: f.num_or("clearance", 0.0)?,
                    left: f.flag("left", false)?,
                    chamfer: f.flag("chamfer", true)?,
                };
                features::thread(name, &how, t)?
            }
            "gear" => {
                let how = gear(&f)?;
                let helix = f.num_or("helix_angle", 0.0)?;
                let h = f.size("h")?;
                let body = features::gear_body(name, &how, h, helix, t)?;
                match f.try_size("bore")? {
                    Some(d) => {
                        let bore = shapes::frustum(
                            &format!("{name}.bore"),
                            h + 2.0 * OVER,
                            d / 2.0,
                            d / 2.0,
                            t,
                        )?
                        .placed(&Pose::shift([0.0, 0.0, -OVER]))?;
                        body.difference(&bore)?
                    }
                    None => body,
                }
            }
            "union" => Body::union(&self.bodies(&f, own, depth)?)?,
            "difference" => {
                let mut all = self.bodies(&f, own, depth)?;
                ensure!(!all.is_empty(), "{}: nothing to cut from.", f.at("of"));
                let first = all.remove(0);
                first.difference(&Body::union(&all)?)?
            }
            "intersection" => {
                let mut all = self.bodies(&f, own, depth)?.into_iter();
                let first = all.next().unwrap_or_else(Body::empty);
                all.try_fold(first, |a, b| a.intersection(&b))?
            }
            "hull" => Body::hull(&self.bodies(&f, own, depth)?, name)?,
            "hole" => {
                let body = self.one(&f, None, depth)?;
                let (how, at) = (hole(&f)?, points::<3>(&f, "points")?);
                let d = direction(&f, "direction", [0.0, 0.0, -1.0])?;
                let far = features::through(&body, &at, d);
                let one = features::drill(name, &how, far, 0.0, t)?;
                body.difference(&features::drills(&one, &at, d)?)?
            }
            "fillet" | "chamfer" => {
                let body = self.one(&f, None, depth)?;
                let (size, select) = blended(&f, op)?;
                let how = Blend {
                    name,
                    size,
                    chamfer: op == "chamfer",
                    select: &select,
                    only: None,
                };
                blend::apply(&body, &how, t)?
            }
            "shell" => {
                let wall = f.size("wall")?;
                let open = f
                    .get("open")
                    .map(|v| opens(v, &f.at("open")))
                    .transpose()?
                    .unwrap_or_default();
                let of = self.of(&f)?;
                let [(node, path)] = &of[..] else {
                    bail!(
                        "{}: a shell needs one shape. Join several with union.",
                        f.path
                    );
                };
                let outer = self.body(scope, node, path, None, depth + 1)?;
                let wall = Wall {
                    t: wall,
                    open: &open,
                };
                let inner = self.walled(scope, node, path, None, &wall, depth + 1)?;
                ensure!(
                    !inner.is_empty(),
                    "{}: a wall of {} leaves no room inside.",
                    f.at("wall"),
                    wall.t
                );
                outer.difference(&inner.labelled("inner"))?
            }
            "linear_pattern" | "circular_pattern" => {
                let one = self.one(&f, own, depth)?;
                let all = places(&f, op)?
                    .iter()
                    .map(|p| one.placed(p))
                    .collect::<Result<Vec<_>>>()?;
                Body::union(&all)?
            }
            "repeat" => {
                let mut all = vec![];
                for scope in self.turns(&f)? {
                    for (v, path) in self.of(&f)? {
                        all.push(self.body(&scope, v, &path, own, depth + 1)?);
                    }
                }
                Body::union(&all)?
            }
            "mirror" => {
                let one = self.one(&f, own, depth)?;
                let n = direction(&f, "across", [1.0, 0.0, 0.0])?;
                let m = mirrored(n, f.vec_or("center", [0.0; 3])?);
                let other = one.transformed(&m)?;
                if f.flag("keep", true)? {
                    Body::union(&[one, other])?
                } else {
                    other
                }
            }
            "scale" => {
                let by = match f.need("by")? {
                    v @ Value::Array(_) => f.scope.numbers::<3>(v, &f.at("by"))?,
                    v => [f.scope.number(v, &f.at("by"))?; 3],
                };
                ensure!(
                    by.iter().all(|s| (1e-3..=1e3).contains(s)),
                    "{}: expected factors from 0.001 to 1000.",
                    f.at("by")
                );
                let mut m = Pose::IDENTITY.0;
                (0..3).for_each(|i| m[i][i] = by[i]);
                self.one(&f, own, depth)?.transformed(&m)?
            }
            "move" => self.one(&f, own, depth)?,
            "use" => {
                let (shape, path) = self.shape(&f)?;
                self.body(scope, shape, &path, own, depth + 1)?
            }
            _ if FLAT.split(", ").any(|o| o == op) => bail!(
                "{path}: \"{op}\" is flat. Give it as the \"sketch\" of extrude, revolve, loft or \
                 sweep."
            ),
            _ => {
                bail!("{path}: unknown operation \"{op}\". Solids: {SOLID}, {BOTH}. Flat: {FLAT}.")
            }
        };
        f.finish()?;
        body.placed(&pose)
    }

    fn path(&self, f: &Fields) -> Result<Vec<V>> {
        if let Some(v) = f.get("helix") {
            let h = Fields::new(v, f.at("helix"), f.scope)?;
            let (r, pitch, turns) = (h.radius()?, h.size("pitch")?, h.size("turns")?);
            h.finish()?;
            ensure!(turns <= 400.0, "{}: at most 400 turns.", h.at("turns"));
            return Ok(shapes::helix(r, pitch, turns, self.tolerance));
        }
        let path = points::<3>(f, "path")?;
        if f.flag("smooth", false)? {
            return Ok(shapes::smoothed(&path));
        }
        shapes::bent(&path, f.try_size("bend")?.unwrap_or(0.0), self.tolerance)
    }

    /// The shape of a node with its surface moved by a wall.
    fn walled(
        &self,
        scope: &Scope,
        value: &Value,
        path: &str,
        given: Option<&str>,
        wall: &Wall,
        depth: usize,
    ) -> Result<Body> {
        self.step(path, depth)?;
        let f = Fields::new(value, path, scope)?;
        let op = f.text("op")?;
        let own = f.try_text("name")?.or(given);
        let name = own.unwrap_or(op);
        let pose = placement(&f)?;
        let back = pose.inverse();
        let open: Vec<V> = wall.open.iter().map(|d| back.direction(*d)).collect();
        let wall = Wall {
            t: wall.t,
            open: &open,
        };
        let (w, t) = (wall.t, self.tolerance);
        let closed = Wall { t: w, open: &[] };
        let each = |wall: &Wall, skip: usize, take: usize| -> Result<Vec<Body>> {
            self.of(&f)?
                .into_iter()
                .skip(skip)
                .take(take)
                .map(|(v, path)| self.walled(scope, v, &path, own, wall, depth + 1))
                .collect()
        };
        let through = |body: Body| {
            open.iter()
                .try_fold(body, |b, d| features::opened(&b, *d, w + OVER))
        };
        let body = match op {
            "box" => {
                let size = f.scope.numbers::<3>(f.need("size")?, path)?;
                let spans = [0, 1, 2].map(|i| {
                    let mut axis = [0.0; 3];
                    axis[i] = 1.0;
                    let low = if i == 2 { 0.0 } else { -size[i] / 2.0 };
                    wall.span(low, low + size[i], axis)
                });
                if spans.iter().any(|[a, b]| b - a <= 1e-6) {
                    return Ok(Body::empty());
                }
                shapes::cuboid(name, spans.map(|[a, b]| b - a))?.placed(&Pose::shift([
                    (spans[0][0] + spans[0][1]) / 2.0,
                    (spans[1][0] + spans[1][1]) / 2.0,
                    spans[2][0],
                ]))?
            }
            "cylinder" | "cone" => {
                let h = f.size("h")?;
                let (r1, r2) = if op == "cone" {
                    cone(&f)?
                } else {
                    let r = f.radius()?;
                    (r, r)
                };
                let slope = (r2 - r1) / h;
                let inset = w * slope.hypot(1.0);
                let at = |z: f64| r1 + slope * z - inset;
                let [mut low, mut high] = wall.span(0.0, h, Z);
                // Up to the tip, where the radius is used up.
                let tip = (inset - r1) / slope;
                if slope < 0.0 {
                    high = high.min(tip);
                } else if slope > 0.0 {
                    low = low.max(tip);
                }
                if high - low <= 1e-6 || at(low).max(at(high)) <= 1e-6 {
                    return Ok(Body::empty());
                }
                shapes::frustum(name, high - low, at(low).max(0.0), at(high).max(0.0), t)?
                    .placed(&Pose::shift([0.0, 0.0, low]))?
            }
            "sphere" => {
                let r = f.radius()? - w;
                if r <= 1e-6 {
                    return Ok(Body::empty());
                }
                through(shapes::sphere(name, r, t)?)?
            }
            "extrude" if f.num_or("twist", 0.0)? == 0.0 => {
                let how = extrusion(&f)?;
                let [low, high] = wall.span(0.0, how.height, Z);
                let (sin, cos) = crate::mesh::sin_cos(how.draft);
                let inset = w / cos + low * sin / cos;
                let sketch = self.drawn(&f, depth)?.offset(-inset, true, t)?;
                if high - low <= 1e-6 || sketch.is_empty() {
                    return Ok(Body::empty());
                }
                let how = Extrude {
                    height: high - low,
                    ..how
                };
                let body = shapes::extrude(name, &sketch, &how, t)?
                    .placed(&Pose::shift([0.0, 0.0, low]))?;
                // Faces to the side open in a second step.
                open.iter()
                    .filter(|d| d[2].abs() < 1.0 - 1e-9)
                    .try_fold(body, |b, d| features::opened(&b, *d, w + OVER))?
            }
            "revolve" if (f.num_or("angle", 360.0)? - 360.0).abs() < 1e-9 => {
                let half = self.drawn(&f, depth)?;
                let both = Sketch::combine(&[half.placed([0.0; 2], 0.0, true), half], OpType::Add)?
                    .offset(-w, true, t)?;
                let Some([a, b]) = both.bounds() else {
                    return Ok(Body::empty());
                };
                let size = [b[0] + 1.0, b[1] - a[1] + 2.0];
                let right = Sketch::rect(size, 0.0, t)?.placed(
                    [size[0] / 2.0, (a[1] + b[1]) / 2.0],
                    0.0,
                    false,
                );
                let half = Sketch::combine(&[both, right], OpType::Intersect)?;
                through(shapes::revolve(name, &half, 360.0, t)?)?
            }
            "difference" => {
                let first = each(&wall, 0, 1)?.pop().unwrap_or_else(Body::empty);
                let grown = Wall { t: -w, open: &[] };
                first.difference(&Body::union(&each(&grown, 1, usize::MAX)?)?)?
            }
            "intersection" => {
                let mut all = each(&wall, 0, usize::MAX)?.into_iter();
                let first = all.next().unwrap_or_else(Body::empty);
                all.try_fold(first, |a, b| a.intersection(&b))?
            }
            "hole" if self.of(&f)?.len() == 1 => {
                let whole = self.one(&f, None, depth)?;
                let body = each(&wall, 0, 1)?.pop().unwrap_or_else(Body::empty);
                let (how, at) = (hole(&f)?, points::<3>(&f, "points")?);
                let d = direction(&f, "direction", [0.0, 0.0, -1.0])?;
                let far = features::through(&whole, &at, d);
                let one = features::drill(name, &how, far, w, t)?;
                body.difference(&features::drills(&one, &at, d)?)?
            }
            "fillet" | "chamfer" if self.of(&f)?.len() == 1 => {
                let mut body = each(&closed, 0, 1)?.pop().unwrap_or_else(Body::empty);
                let (size, select) = blended(&f, op)?;
                // A chamfer's flat moves by the wall too, on square edges.
                let less = if op == "chamfer" {
                    w * (2.0 - std::f64::consts::SQRT_2)
                } else {
                    w
                };
                for (convex, size) in [(true, size - less), (false, size + less)] {
                    if size > 1e-3 {
                        let how = Blend {
                            name,
                            size,
                            chamfer: op == "chamfer",
                            select: &select,
                            only: Some(convex),
                        };
                        body = blend::apply(&body, &how, t)?;
                    }
                }
                through(body)?
            }
            "move" if self.of(&f)?.len() == 1 => {
                each(&wall, 0, 1)?.pop().unwrap_or_else(Body::empty)
            }
            "use" => {
                let (shape, path) = self.shape(&f)?;
                self.walled(scope, shape, &path, own, &wall, depth + 1)?
            }
            _ => {
                let whole = self
                    .body(scope, value, path, given, depth + 1)?
                    .placed(&back)?;
                ensure!(
                    whole.triangles() <= 4_000,
                    "{path}: \"{op}\" is too detailed for a shell. Put the shell around simpler \
                     shapes and join them afterwards, or raise \"tolerance\"."
                );
                through(if w > 0.0 {
                    whole.eroded(w, name)?
                } else {
                    whole.grown(-w, name)?
                })?
            }
        };
        body.placed(&pose).map_err(|e| located(e, path))
    }

    fn flat(&self, scope: &Scope, value: &Value, path: &str, depth: usize) -> Result<Sketch> {
        let f = Fields::new(value, path, scope)?;
        let op = f.text("op")?;
        f.get("when");
        f.get("name");
        let t = self.tolerance;
        let at = f.vec_or("at", [0.0; 2])?;
        let turn = f.num_or("rotate", 0.0)?;
        let whole = |all: Vec<Sketch>| Sketch::combine(&all, OpType::Add);
        let sketch = match op {
            "rect" => {
                let size = f.scope.numbers::<2>(f.need("size")?, &f.at("size"))?;
                for s in size {
                    crate::fields::check_size(s, &f.at("size"))?;
                }
                Sketch::rect(size, f.num_or("r", 0.0)?, t)?
            }
            "circle" => Sketch::circle(f.radius()?, t),
            "slot" => Sketch::slot(f.size("length")?, f.size("width")?, t)?,
            "polygon" => {
                let out = match f.try_count("sides", 360)? {
                    Some(n) => {
                        ensure!(n >= 3, "{}: a polygon has at least 3 sides.", f.path);
                        // Across the flats is how nuts and bars are measured.
                        let r = match f.try_size("flats")? {
                            Some(w) => w / 2.0 / (std::f64::consts::PI / n as f64).cos(),
                            None => f.radius()?,
                        };
                        Sketch::regular(n, r)
                    }
                    None => {
                        let all = points::<2>(&f, "points")?;
                        ensure!(all.len() >= 3, "{}: give 3 or more.", f.at("points"));
                        let steps: Vec<_> = all[1..].iter().map(|p| Step::To(*p)).collect();
                        Sketch::path(all[0], &steps, t)?
                    }
                };
                match f.try_size("round")? {
                    Some(r) => out.rounded(r, r, t)?,
                    None => out,
                }
            }
            "path" => {
                let mut steps = vec![];
                let start: P = f
                    .try_vec("start")?
                    .with_context(|| format!("{path}: \"start\" is missing."))?;
                for (v, path) in f.list("steps")? {
                    if v.is_array() {
                        steps.push(Step::To(scope.numbers::<2>(v, &path)?));
                        continue;
                    }
                    let s = Fields::new(v, path, scope)?;
                    let to: P = s
                        .try_vec("to")?
                        .with_context(|| format!("{}: \"to\" is missing.", s.path))?;
                    steps.push(match s.try_vec("through")? {
                        Some(via) => Step::Arc(via, to),
                        None => Step::To(to),
                    });
                    s.finish()?;
                }
                Sketch::path(start, &steps, t)?
            }
            "text" => {
                let align = match f.try_text("align")?.unwrap_or("center") {
                    "left" => Align::Left,
                    "center" => Align::Center,
                    "right" => Align::Right,
                    _ => bail!("{}: expected left, center or right.", f.at("align")),
                };
                let font = f.try_text("font")?.unwrap_or("Helvetica");
                text::text(f.text("text")?, f.size("size")?, font, align, t)?
            }
            "gear" => features::gear(&gear(&f)?, t)?,
            "offset" => {
                let by = f.num_or("by", 0.0)?;
                let sharp = f.flag("sharp", false)?;
                whole(self.flats(&f, depth)?)?.offset(by, sharp, t)?
            }
            "round" => {
                let r = f.size("r")?;
                let inner = f.try_num("inner")?.unwrap_or(r);
                whole(self.flats(&f, depth)?)?.rounded(r, inner, t)?
            }
            "union" => whole(self.flats(&f, depth)?)?,
            "difference" => Sketch::combine(&self.flats(&f, depth)?, OpType::Subtract)?,
            "intersection" => Sketch::combine(&self.flats(&f, depth)?, OpType::Intersect)?,
            "linear_pattern" | "circular_pattern" => {
                let one = whole(self.flats(&f, depth)?)?;
                let all = places(&f, op)?
                    .iter()
                    .map(|p| {
                        let x = p.direction([1.0, 0.0, 0.0]);
                        let o = p.point([0.0; 3]);
                        one.placed([o[0], o[1]], x[1].atan2(x[0]).to_degrees(), false)
                    })
                    .collect();
                whole(all)?
            }
            "repeat" => {
                let mut all = vec![];
                for scope in self.turns(&f)? {
                    for (v, path) in self.of(&f)? {
                        all.push(self.sketch(&scope, v, &path, depth + 1)?);
                    }
                }
                whole(all)?
            }
            "mirror" => {
                let one = whole(self.flats(&f, depth)?)?;
                let turn = match f.try_text("across")?.unwrap_or("x") {
                    "x" => 0.0,
                    "y" => 180.0,
                    _ => bail!("{}: expected x or y.", f.at("across")),
                };
                let other = one.placed([0.0; 2], turn, true);
                if f.flag("keep", true)? {
                    whole(vec![one, other])?
                } else {
                    other
                }
            }
            "scale" => {
                let by = f.size("by")?;
                whole(self.flats(&f, depth)?)?.scaled(by)
            }
            "move" => whole(self.flats(&f, depth)?)?,
            "use" => {
                let (shape, path) = self.shape(&f)?;
                self.sketch(scope, shape, &path, depth + 1)?
            }
            _ if SOLID.split(", ").any(|o| o == op) => {
                bail!("{path}: \"{op}\" is a solid. A sketch is made of: {FLAT}, {BOTH}.")
            }
            _ => bail!("{path}: unknown sketch \"{op}\". Sketches: {FLAT}, {BOTH}."),
        };
        f.finish()?;
        if turn == 0.0 && at == [0.0; 2] {
            return Ok(sketch);
        }
        Ok(sketch.placed(at, turn, false))
    }
}

/// Errors of the geometry get the place in the document once.
fn located(e: anyhow::Error, path: &str) -> anyhow::Error {
    if e.to_string().starts_with("model.") {
        e
    } else {
        e.context(path.to_owned())
    }
}

fn cone(f: &Fields) -> Result<(f64, f64)> {
    let r1 = f.num_or("r1", 0.0)?;
    let r2 = f.num_or("r2", 0.0)?;
    ensure!(
        r1 >= 0.0 && r2 >= 0.0 && r1.max(r2) >= 1e-3,
        "{}: give \"r1\" (bottom) and \"r2\" (top), at least one above zero.",
        f.path
    );
    Ok((r1, r2))
}

fn extrusion(f: &Fields) -> Result<Extrude> {
    Ok(Extrude {
        height: f.size("h")?,
        draft: f.num_or("draft", 0.0)?,
        twist: f.num_or("twist", 0.0)?,
    })
}

fn blended(f: &Fields, op: &str) -> Result<(f64, Vec<Select>)> {
    let size = f.size(if op == "fillet" { "r" } else { "size" })?;
    let select = match f.get("edges") {
        Some(v) => Select::parse(v, &f.at("edges"), f.scope)?,
        None => vec![Select::All],
    };
    Ok((size, select))
}

fn opens(v: &Value, path: &str) -> Result<Vec<V>> {
    let list = match v {
        Value::Array(l) => l.iter().collect(),
        one => vec![one],
    };
    list.into_iter()
        .map(|v| {
            let word = v
                .as_str()
                .with_context(|| format!("{path}: expected a side or a list of sides."))?;
            side(word, path)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{collections::BTreeMap, f64::consts::PI};

    fn source(shape: Value) -> String {
        json!({
            "schema_version": 1,
            "params": {"w": 30, "hole": 5, "n": 4},
            "shapes": {"peg": {"op": "cylinder", "d": "hole", "h": 20}},
            "parts": [{"id": "p", "shape": shape}],
        })
        .to_string()
    }

    fn build(shape: Value) -> Result<Built> {
        let model = Model::parse(&source(shape))?;
        Ok(model.build(&Cache::default())?.remove(0))
    }

    /// Closed, one piece, exact as STEP; returns the exact volume.
    fn volume(shape: Value) -> f64 {
        let built = build(shape.clone()).unwrap_or_else(|e| panic!("{shape}: {e:#}"));
        assert_eq!(built.mesh.open_edges(), 0, "{shape}");
        assert_eq!(built.mesh.pieces().1, 1, "{shape}");
        let brep = meshbrep::reconstruct(
            &built.body.as_ref().unwrap().exact().unwrap(),
            &Default::default(),
        )
        .unwrap_or_else(|e| panic!("{shape}: {e}"));
        assert!(meshbrep::validate(&brep, 1e-6).is_valid(), "{shape}");
        meshbrep::measure(&brep).unwrap().volume
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-5 * b.abs().max(1.0), "{a} is not {b}");
    }

    #[test]
    fn builds_a_tree_with_patterns_and_shared_shapes() {
        let plate = json!({"op": "box", "size": ["w", "w", 4]});
        let ring = PI * 6.25 * 4.0;
        close(
            volume(json!({"op": "difference", "of": [plate, {
                "op": "circular_pattern", "count": "n", "of":
                    {"op": "use", "shape": "peg", "at": [10, 0, -5]}}]})),
            3600.0 - 4.0 * ring,
        );
        close(
            volume(json!({"op": "difference", "of": [plate, {
                "op": "linear_pattern", "count": 2, "step": [12, 0, 0], "count2": 2,
                "step2": [0, 12, 0], "at": [-6, -6, -1], "of": {"op": "use", "shape": "peg"}}]})),
            3600.0 - 4.0 * ring,
        );
        // Steps, each wider than the one above.
        close(
            volume(json!({"op": "repeat", "count": 3, "of":
                {"op": "box", "size": ["10 - 2 * i", 10, 2], "at": [0, 0, "2 * i"]}})),
            2.0 * 10.0 * (10.0 + 8.0 + 6.0),
        );
        close(
            volume(json!({"op": "mirror", "across": "x", "of":
                {"op": "box", "size": [10, 10, 10], "at": [4, 0, 0]}})),
            1800.0,
        );
        close(
            volume(json!({"op": "union", "of": [plate,
                {"op": "box", "size": [1, 1, 50], "when": "n > 10"}]})),
            3600.0,
        );
        close(
            volume(json!({"op": "scale", "by": [1, 2, 1], "of": plate})),
            7200.0,
        );
    }

    #[test]
    fn builds_from_sketches() {
        close(
            volume(
                json!({"op": "extrude", "h": 5, "sketch": {"op": "difference", "of": [
                {"op": "rect", "size": [40, 20], "r": 5},
                {"op": "linear_pattern", "count": 2, "step": [20, 0, 0], "at": [-10, 0],
                 "of": {"op": "circle", "d": 6}}]}}),
            ),
            5.0 * (800.0 - (4.0 - PI) * 25.0 - 18.0 * PI),
        );
        close(
            volume(json!({"op": "extrude", "h": 2, "sketch":
                {"op": "path", "start": [-10, 0], "steps":
                    [[10, 0], {"through": [0, 10], "to": [-10, 0]}]}})),
            100.0 * PI,
        );
        close(
            volume(json!({"op": "extrude", "h": 6, "sketch":
                {"op": "polygon", "sides": 6, "flats": 17}})),
            6.0 * 17.0 * 17.0 * 3.0_f64.sqrt() / 2.0,
        );
        // Raised letters on a plate.
        let sign = json!({"op": "union", "of": [{"op": "box", "size": [60, 14, 2]},
            {"op": "extrude", "h": 1.5, "at": [0, 0, 1.5], "sketch":
                {"op": "text", "text": "Helix 3", "size": 8}}]});
        assert!(volume(sign) > 1690.0);
        assert!(
            volume(
                json!({"op": "sweep", "bend": 5, "path": [[0,0,0],[0,0,20],[20,0,20]],
                "sketch": {"op": "circle", "r": 2}})
            ) > 400.0
        );
        assert!(
            volume(json!({"op": "loft", "sections": [
                {"sketch": {"op": "rect", "size": [20, 20]}},
                {"sketch": {"op": "circle", "r": 6}, "at": [0, 0, 15]}]}))
                > 1696.0
        );
    }

    #[test]
    fn shells_keep_an_even_wall() {
        let size = [40.0, 30.0, 20.0];
        let block = json!({"op": "box", "name": "case", "size": size});
        let solid = 24_000.0;
        close(
            volume(json!({"op": "shell", "wall": 2, "open": "top", "of": block})),
            solid - 36.0 * 26.0 * 18.0,
        );
        close(
            volume(json!({"op": "shell", "wall": 2, "open": ["left", "right"], "of": block})),
            solid - 40.0 * 26.0 * 16.0,
        );
        // A rounded case: the inner radius is smaller by the wall.
        let round = json!({"op": "fillet", "r": 5, "edges": "vertical", "of": block});
        let cut = |r: f64| (4.0 - PI) * r * r;
        close(
            volume(json!({"op": "shell", "wall": 2, "open": "top", "of": round})),
            (1200.0 - cut(5.0)) * 20.0 - (936.0 - cut(3.0)) * 18.0,
        );
        // Walls also go around a hole through the body.
        close(
            volume(json!({"op": "shell", "wall": 2, "open": "top", "of":
                {"op": "hole", "d": 6, "points": [[0, 0, 20]], "of": block}})),
            solid - 180.0 * PI - 36.0 * 26.0 * 18.0 + 25.0 * PI * 18.0,
        );
        close(
            volume(json!({"op": "shell", "wall": 1, "open": "top", "of":
                {"op": "cylinder", "r": 10, "h": 20}})),
            PI * (2000.0 - 81.0 * 19.0),
        );
        let vase = json!({"op": "shell", "wall": 2, "open": "top", "of":
            {"op": "extrude", "h": 20, "draft": -10, "sketch": {"op": "rect", "size": [20, 20]}}});
        let built = build(vase).unwrap();
        let wall = built.mesh.find("inner.extrude.bottom").unwrap();
        assert!((built.mesh.faces[wall as usize].center[2] - 2.0).abs() < 1e-9);
        let joined = json!({"op": "shell", "wall": 1, "open": "top", "of": {"op": "union", "of": [
            {"op": "box", "size": [20, 10, 10]}, {"op": "box", "size": [10, 20, 10]}]}});
        let left = build(joined).unwrap().mesh.solid().volume;
        // Both boxes less their inside, 1 mm in from every wall.
        let inside = (18.0 * 8.0 * 2.0 - 64.0) * 9.0;
        assert!((left - (3000.0 - inside)).abs() < 25.0, "{left}");
    }

    #[test]
    fn linked_shapes_reach_the_geometry_depth_check() -> Result<()> {
        let mut model = Model::parse(&source(json!({"op": "use", "shape": "s0"})))?;
        let shapes = std::sync::Arc::make_mut(&mut model.scope.shapes);
        for i in 0..8192 {
            shapes.insert(
                format!("s{i}"),
                json!({"op": "use", "shape": format!("s{}", i + 1)}),
            );
        }
        shapes.insert("s8192".into(), json!({"op": "sphere", "r": "hole"}));
        let cache = Cache::default();
        let eval = Eval {
            tolerance: model.tolerance,
            cache: &cache,
            nodes: AtomicUsize::new(0),
            until: Instant::now() + PATIENCE,
        };
        let root = &model.parts[0].shape;
        let before = eval.key(0, &model.scope, root, None);
        model.scope.values.insert("hole".into(), 7.0);
        assert_ne!(before, eval.key(0, &model.scope, root, None));
        let error = model.build(&cache).err().expect("excessive depth");
        assert!(format!("{error:#}").contains("operations are nested"));
        Ok(())
    }

    #[test]
    fn an_interrupted_cache_update_does_not_break_later_builds() -> Result<()> {
        let cache = Cache::default();
        let model = Model::parse(&source(json!({"op":"box", "size":[20, 30, 4]})))?;
        // Simulate a part unwinding while updating the document's shared cache.
        let _ = std::panic::catch_unwind(|| {
            let _guard = cache.kept.lock().unwrap();
            panic!("interrupted geometry update");
        });
        assert!(cache.kept.is_poisoned());
        let built = model.build(&cache)?;
        close(built[0].mesh.solid().volume, 2400.0);
        model.build(&cache)?;
        assert_eq!(cache.reused.load(Ordering::Relaxed), 1);
        Ok(())
    }

    #[test]
    fn rebuilds_only_what_changed() {
        let shape = json!({"op": "union", "of": [
            {"op": "fillet", "r": 1, "of": {"op": "box", "size": [20, 20, 20]}},
            {"op": "use", "shape": "peg", "at": [0, 0, 10]}]});
        let cache = Cache::default();
        let source = source(shape);
        Model::parse(&source).unwrap().build(&cache).unwrap();
        let first = cache.built.swap(0, Ordering::Relaxed);
        let set = BTreeMap::from([("hole".to_owned(), 7.0)]);
        let changed = Model::with(&source, &set).unwrap();
        let mesh = changed.build(&cache).unwrap().remove(0).mesh;
        assert_eq!((first, cache.built.swap(0, Ordering::Relaxed)), (5, 3));
        let fresh = changed.build(&Cache::default()).unwrap().remove(0).mesh;
        assert_eq!(
            mesh.solid().volume.to_bits() >> 12,
            fresh.solid().volume.to_bits() >> 12
        );
        Model::parse(&source).unwrap().build(&cache).unwrap();
        assert_eq!(cache.built.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn mistakes_name_their_place() {
        for (shape, expected) in [
            (
                json!({"op": "union", "of": [{"op": "bxo"}]}),
                "model.parts[0].shape.of[0]: unknown operation \"bxo\"",
            ),
            (
                json!({"op": "box", "size": [1, 1, "wdth"]}),
                "shape.size[2]",
            ),
            (json!({"op": "rect", "size": [1, 1]}), "is flat"),
            (
                json!({"op": "extrude", "h": 1, "sketch": {"op": "sphere", "r": 1}}),
                "is a solid",
            ),
            (
                json!({"op": "extrude", "h": 0, "sketch": {"op": "rect", "size": [2, 3]}}),
                "shape.h: expected a length",
            ),
            (
                // The crossed outline has two lobes of opposite signed area.
                json!({"op": "extrude", "h": 1, "sketch": {"op": "polygon",
                       "points": [[0, 0], [3, 3], [0, 3], [3, 0]]}}),
                "shape.sketch: The outline encloses no area",
            ),
            (json!({"op": "use", "shape": "pin"}), "Shapes: peg"),
            (
                json!({"op": "box", "size": [1, 1, 1], "colour": 1}),
                "unknown field \"colour\"",
            ),
            (
                json!({"op": "shell", "wall": 9, "of": {"op": "box", "size": [9, 9, 9]}}),
                "no room",
            ),
            (
                json!({"op": "difference", "of": [{"op": "box", "size": [1, 1, 1]},
                {"op": "box", "size": [9, 9, 9], "at": [0, 0, -1]}]}),
                "nothing is left",
            ),
            (
                json!({"op": "fillet", "r": 9, "of": {"op": "box", "size": [9, 9, 9]}}),
                "model.parts[0].shape: A fillet of 9 is too large",
            ),
            (
                json!({"op": "chamfer", "size": 1, "edges": "concave",
                       "of": {"op": "box", "size": [4, 4, 4]}}),
                "No edges match for the chamfer",
            ),
        ] {
            let e = build(shape.clone()).err().map(|e| format!("{e:#}"));
            let e = e.unwrap_or_default();
            assert!(e.contains(expected), "{shape}: {e}");
        }
        let looped = source(json!({"op": "use", "shape": "peg"})).replace(
            r#"{"d":"hole","h":20,"op":"cylinder"}"#,
            r#"{"op":"use","shape":"peg"}"#,
        );
        let e = Model::parse(&looped).unwrap().build(&Cache::default());
        assert!(format!("{:#}", e.err().unwrap()).contains("use itself"));
    }

    #[test]
    fn half_overlapping_cubes_stay_closed_at_both_size_limits() {
        for side in [0.001, crate::fields::REACH] {
            let cubes = json!([
                {"op": "box", "size": [side, side, side]},
                {"op": "box", "size": [side, side, side], "at": [side / 2.0, 0, 0]},
            ]);
            for (op, volume, center_x) in [
                ("union", 1.5, 0.25),
                ("intersection", 0.5, 0.25),
                ("difference", 0.5, -0.25),
            ] {
                let mesh = build(json!({"op": op, "of": cubes})).unwrap().mesh;
                assert_eq!(mesh.open_edges(), 0, "{op} at {side} mm");
                let solid = mesh.solid();
                // Normalize before comparing, including volumes below 10⁻⁹ mm³.
                close(solid.volume / side.powi(3), volume);
                close(solid.center[0] / side, center_x);
            }
        }
    }

    #[test]
    fn cuts_that_end_at_a_face_open_it() {
        let plate = r#"{"op":"box","size":[20,20,4]}"#;
        let turned = r#"{"op":"box","size":[20,20,4],"rotate":[10,20,30]}"#;
        for (what, base, cut) in [
            ("same", plate, r#"{"op":"cylinder","r":5,"h":4}"#),
            (
                "spun",
                plate,
                r#"{"op":"cylinder","r":5,"h":4,"rotate":[0,0,33]}"#,
            ),
            (
                "flipped",
                plate,
                r#"{"op":"cylinder","r":5,"h":4,"rotate":[180,0,0],"at":[0,0,4]}"#,
            ),
            (
                "thread",
                plate,
                r#"{"op":"thread","size":"M10","length":4,"internal":true}"#,
            ),
            (
                "bare thread",
                plate,
                r#"{"op":"thread","size":"M10","length":4,"internal":true,"chamfer":false}"#,
            ),
            (
                "turned",
                turned,
                r#"{"op":"cylinder","r":5,"h":4,"rotate":[10,20,30]}"#,
            ),
            (
                "text",
                plate,
                r#"{"op":"extrude","h":4,"sketch":{"op":"text","text":"abc","size":4}}"#,
            ),
        ] {
            let source = format!(
                r#"{{"schema_version":1,"parts":[{{"id":"p","shape":{{"op":"difference","of":[{base},{cut}]}}}}]}}"#
            );
            let built = Model::parse(&source)
                .unwrap()
                .build(&Cache::default())
                .unwrap();
            let left: Vec<_> = (built[0].mesh.faces.iter())
                .filter(|f| !f.label.starts_with("box"))
                .filter(|f| f.label.contains(".top") || f.label.contains(".bottom"))
                .map(|f| (&f.label, f.area))
                .collect();
            assert!(left.is_empty(), "{what}: {left:?}");
        }
    }
}
