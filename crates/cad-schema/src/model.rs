//! The `.hcad` document: parameters, materials, parts, joints and load cases.
//! The file is plain JSON. Any number may be an expression over parameters.
use crate::{
    expr,
    fields::{Fields, REACH, Scope},
    mesh::{Pose, V, norm, unit},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub const SCHEMA: u64 = 1;
/// Bytes of one document.
pub const SOURCE_LIMIT: usize = 4 * 1024 * 1024;
const PARAMS: usize = 500;
const PARTS: usize = 200;
/// Formulas that need each other, and the brackets open in them, share one
/// stack.
const CHAIN: usize = 100;
const BRACKETS: usize = 512;

#[derive(Clone, Debug, Serialize)]
pub struct Param {
    pub name: String,
    pub value: f64,
    /// The number in the file, while `set` tries another one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved: Option<f64>,
    /// The formula of a parameter that follows others. It has no slider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    pub unit: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Material {
    pub name: String,
    /// sRGB, 0 to 1.
    pub color: [f64; 3],
    pub metallic: f64,
    pub roughness: f64,
    /// g/cm³
    pub density: f64,
    /// Young's modulus, MPa.
    pub young: f64,
    pub poisson: f64,
    /// Yield strength, MPa.
    pub strength: f64,
}

#[derive(Clone, Debug)]
pub struct Part {
    pub id: String,
    pub name: String,
    pub material: Material,
    /// From the part's own coordinates to the assembly at rest.
    pub pose: Pose,
    /// How far the part moves in a full exploded view.
    pub explode: V,
    /// Share of the volume that is printed, 0 to 1.
    pub infill: f64,
    /// Stays in place in simulations.
    pub fixed: bool,
    /// Bought rather than made: listed in the BOM, left out of print checks.
    pub bought: bool,
    /// The operation tree.
    pub shape: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JointKind {
    Fixed,
    Revolute,
    Prismatic,
    Free,
}

#[derive(Clone, Debug, Serialize)]
pub struct Joint {
    pub id: String,
    pub kind: JointKind,
    /// Index of the part that carries the other one.
    pub parent: usize,
    pub child: usize,
    /// In assembly coordinates, with every joint at 0.
    pub origin: V,
    pub axis: V,
    /// Degrees or millimetres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<[f64; 2]>,
    pub value: f64,
    /// Degrees or millimetres per second.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    /// What holds the joint still: N·mm, or N of a sliding one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub friction: Option<f64>,
    /// Index of the joint this one follows, and how much it moves per unit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follows: Option<(usize, f64)>,
}

/// Where a load or a support acts, in the part's own coordinates.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Region {
    Face(String),
    Box([V; 2]),
    Sphere(V, f64),
}

#[derive(Clone, Debug, Serialize)]
pub struct Load {
    pub at: Region,
    /// Newtons, spread over the region.
    pub force: V,
}

#[derive(Clone, Debug, Serialize)]
pub struct Stress {
    pub name: String,
    pub part: usize,
    pub fixed: Vec<Region>,
    pub loads: Vec<Load>,
    /// Elements along the part's longest side.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cells: Option<usize>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Push {
    pub part: usize,
    /// In assembly coordinates.
    pub at: V,
    /// Newton-seconds.
    pub impulse: V,
}

#[derive(Clone, Debug, Serialize)]
pub struct Motion {
    /// m/s²
    pub gravity: V,
    pub ground: bool,
    pub seconds: f64,
    pub pushes: Vec<Push>,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            gravity: [0.0, 0.0, -9.81],
            ground: true,
            seconds: 3.0,
            pushes: vec![],
        }
    }
}

pub struct Model {
    pub title: String,
    pub description: String,
    /// How far a curve may stray from its triangles, mm.
    pub tolerance: f64,
    pub params: Vec<Param>,
    pub parts: Vec<Part>,
    pub joints: Vec<Joint>,
    pub stress: Vec<Stress>,
    pub motion: Motion,
    pub scope: Scope,
}

pub fn materials() -> BTreeMap<&'static str, Material> {
    #[allow(clippy::type_complexity)]
    let table: [(&str, &str, [f64; 3], f64, f64, f64, f64, f64, f64); 10] = [
        (
            "pla",
            "PLA",
            [0.91, 0.45, 0.24],
            0.0,
            0.55,
            1.24,
            3500.0,
            0.36,
            50.0,
        ),
        (
            "petg",
            "PETG",
            [0.24, 0.55, 0.80],
            0.0,
            0.40,
            1.27,
            2100.0,
            0.38,
            47.0,
        ),
        (
            "abs",
            "ABS",
            [0.22, 0.23, 0.25],
            0.0,
            0.60,
            1.04,
            2200.0,
            0.35,
            40.0,
        ),
        (
            "nylon",
            "Nylon",
            [0.90, 0.89, 0.84],
            0.0,
            0.65,
            1.14,
            1700.0,
            0.39,
            45.0,
        ),
        (
            "tpu",
            "TPU",
            [0.20, 0.62, 0.55],
            0.0,
            0.75,
            1.21,
            60.0,
            0.45,
            10.0,
        ),
        (
            "aluminum",
            "Aluminum 6061",
            [0.80, 0.82, 0.84],
            1.0,
            0.35,
            2.70,
            68900.0,
            0.33,
            276.0,
        ),
        (
            "steel",
            "Steel",
            [0.62, 0.64, 0.67],
            1.0,
            0.30,
            7.85,
            200000.0,
            0.30,
            250.0,
        ),
        (
            "brass",
            "Brass",
            [0.85, 0.68, 0.33],
            1.0,
            0.30,
            8.50,
            100000.0,
            0.34,
            200.0,
        ),
        (
            "wood",
            "Wood",
            [0.72, 0.53, 0.34],
            0.0,
            0.80,
            0.65,
            10000.0,
            0.35,
            40.0,
        ),
        (
            "glass",
            "Glass",
            [0.75, 0.86, 0.88],
            0.0,
            0.10,
            2.50,
            70000.0,
            0.22,
            45.0,
        ),
    ];
    table
        .into_iter()
        .map(
            |(id, name, color, metallic, roughness, density, young, poisson, strength)| {
                (
                    id,
                    Material {
                        name: name.into(),
                        color,
                        metallic,
                        roughness,
                        density,
                        young,
                        poisson,
                        strength,
                    },
                )
            },
        )
        .collect()
}

/// Parameter order matters to the reader and `serde_json::Value` drops it.
fn order(source: &str) -> Result<Vec<String>> {
    struct Names(Vec<String>);
    impl<'de> serde::Deserialize<'de> for Names {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
            struct Visit;
            impl<'de> serde::de::Visitor<'de> for Visit {
                type Value = Names;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("an object")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(
                    self,
                    mut map: A,
                ) -> std::result::Result<Names, A::Error> {
                    let mut names = vec![];
                    while let Some((name, _)) = map.next_entry::<String, serde::de::IgnoredAny>()? {
                        names.push(name);
                    }
                    Ok(Names(names))
                }
            }
            d.deserialize_map(Visit)
        }
    }
    #[derive(serde::Deserialize)]
    struct Outer {
        params: Option<Names>,
    }
    // A duplicate params object is ambiguous. Value kept only the last one.
    let outer: Outer = serde_json::from_str(source).context("model.params")?;
    Ok(outer.params.map_or_else(Vec::new, |p| p.0))
}

impl Model {
    pub fn parse(source: &str) -> Result<Self> {
        Self::with(source, &BTreeMap::new())
    }

    /// `set` replaces the values of parameters, as a slider does before the
    /// file is saved.
    pub fn with(source: &str, set: &BTreeMap<String, f64>) -> Result<Self> {
        ensure!(source.len() <= SOURCE_LIMIT, "The model is over 4 MB.");
        let source = source.trim_start_matches('\u{feff}');
        let root: Value = serde_json::from_str(source).context("The model is not valid JSON.")?;
        let empty = Scope::default();
        let top = Fields::new(&root, "model", &empty)?;
        let version = top.need("schema_version")?;
        ensure!(
            version.as_u64() == Some(SCHEMA),
            "This model uses schema version {version}. This version of Helix reads {SCHEMA}."
        );
        if let Some(units) = top.try_text("units")? {
            ensure!(units == "mm", "model.units: only \"mm\" is supported.");
        }
        let title = top.try_text("title")?.unwrap_or("Untitled").to_owned();
        let description = top.try_text("description")?.unwrap_or_default().to_owned();
        let (params, values) = params(top.get("params"), order(source)?, set)?;
        let shapes = match top.get("shapes") {
            None => BTreeMap::new(),
            Some(v) => v
                .as_object()
                .context("model.shapes: expected an object.")?
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        };
        let scope = Scope {
            values,
            shapes: shapes.into(),
        };
        let top_level = Fields::new(&root, "model", &scope)?;
        let tolerance = top_level.num_or("tolerance", 0.02)?;
        ensure!(
            (0.001..=1.0).contains(&tolerance),
            "model.tolerance: expected 0.001 to 1 mm."
        );
        let materials = custom(top.get("materials"), &scope)?;
        let (parts, joints) = assembly(&top, &scope, &materials)?;
        let (stress, motion) = simulation(top.get("simulation"), &scope, &parts)?;
        top.get("tolerance");
        top.finish()?;
        let model = Self {
            title,
            description,
            tolerance,
            params,
            parts,
            joints,
            stress,
            motion,
            scope,
        };
        // Ordinary coordinates are bounded by REACH. Slides can travel farther,
        // and finite distances may overflow when several of them add up.
        if model
            .joints
            .iter()
            .any(|j| j.kind == JointKind::Prismatic && j.value.abs() > REACH)
        {
            for (i, pose) in model.poses().iter().enumerate() {
                ensure!(
                    pose.0.iter().all(|row| row[3].is_finite()),
                    "model.parts[{i}]: the combined joint position must be finite."
                );
            }
        }
        Ok(model)
    }

    pub fn part(&self, id: &str) -> Result<usize> {
        part(&self.parts, id, "part")
    }

    /// Where each part stands with the joints at their values.
    pub fn poses(&self) -> Vec<Pose> {
        self.poses_at(&self.joints.iter().map(|j| j.value).collect::<Vec<_>>())
    }

    pub fn poses_at(&self, values: &[f64]) -> Vec<Pose> {
        // `assembly` checked that carriers form a forest.
        let mut moved: Vec<Option<Pose>> = vec![None; self.parts.len()];
        fn motion(i: usize, m: &Model, values: &[f64], done: &mut Vec<Option<Pose>>) -> Pose {
            if let Some(pose) = done[i] {
                return pose;
            }
            let pose = m
                .joints
                .iter()
                .position(|j| j.child == i && j.kind != JointKind::Free)
                .map_or(Pose::IDENTITY, |at| {
                    let joint = &m.joints[at];
                    let value = values.get(at).copied().unwrap_or(0.0);
                    let own = match joint.kind {
                        JointKind::Revolute => Pose::about(joint.origin, joint.axis, value),
                        JointKind::Prismatic => Pose::shift(crate::mesh::mul(joint.axis, value)),
                        JointKind::Fixed | JointKind::Free => Pose::IDENTITY,
                    };
                    motion(joint.parent, m, values, done).after(&own)
                });
            done[i] = Some(pose);
            pose
        }
        (0..self.parts.len())
            .map(|i| motion(i, self, values, &mut moved).after(&self.parts[i].pose))
            .collect()
    }
}

fn part(parts: &[Part], id: &str, path: &str) -> Result<usize> {
    parts.iter().position(|p| p.id == id).with_context(|| {
        let known: Vec<_> = parts.iter().map(|p| p.id.as_str()).collect();
        format!(
            "{path}: there is no part \"{id}\". Parts: {}.",
            known.join(", ")
        )
    })
}

fn params(
    source: Option<&Value>,
    order: Vec<String>,
    set: &BTreeMap<String, f64>,
) -> Result<(Vec<Param>, BTreeMap<String, f64>)> {
    let Some(source) = source else {
        ensure!(set.is_empty(), "This model has no parameters.");
        return Ok((vec![], BTreeMap::new()));
    };
    let map = source
        .as_object()
        .context("model.params: expected an object.")?;
    ensure!(
        map.len() <= PARAMS,
        "model.params: at most {PARAMS} parameters."
    );
    for name in map.keys() {
        ensure!(
            expr::is_name(name),
            "model.params: \"{name}\" cannot be used in expressions. Use letters, digits and _."
        );
    }
    for (name, value) in set {
        ensure!(map.contains_key(name), "There is no parameter \"{name}\".");
        ensure!(value.is_finite(), "{name}: expected a finite number.");
    }
    fn value(v: &Value) -> Option<&Value> {
        if v.is_object() {
            v.get("value")
        } else {
            Some(v)
        }
    }
    /// Depth first, so that a formula may use parameters defined after it.
    fn solve(
        name: &str,
        map: &serde_json::Map<String, Value>,
        set: &BTreeMap<String, f64>,
        open: &mut BTreeSet<String>,
        brackets: usize,
        done: &mut BTreeMap<String, f64>,
    ) -> Result<f64> {
        if let Some(v) = done.get(name) {
            return Ok(*v);
        }
        let raw = map
            .get(name)
            .with_context(|| format!("There is no parameter \"{name}\"."))?;
        let out = if let Some(v) = set.get(name) {
            *v
        } else {
            match value(raw) {
                Some(Value::Number(n)) => n.as_f64().context("Not a finite number.")?,
                Some(Value::String(s)) => {
                    ensure!(
                        open.insert(name.into()),
                        "Parameter \"{name}\" depends on itself."
                    );
                    let brackets = brackets + s.matches(['(', '^']).count().min(64);
                    ensure!(
                        open.len() <= CHAIN && brackets <= BRACKETS,
                        "Parameter \"{name}\" is at the end of too long a chain of formulas."
                    );
                    let v = expr::eval(s, &mut |n| solve(n, map, set, open, brackets, done))
                        .with_context(|| format!("model.params.{name}"))?;
                    open.remove(name);
                    v
                }
                _ => bail!("model.params.{name}: \"value\" must be a number or an expression."),
            }
        };
        done.insert(name.into(), out);
        Ok(out)
    }
    let mut values = BTreeMap::new();
    for name in map.keys() {
        solve(name, map, set, &mut BTreeSet::new(), 0, &mut values)?;
    }
    let scope = Scope {
        values,
        ..Scope::default()
    };
    let mut seen = HashSet::new();
    let mut out = vec![];
    for name in order {
        if !seen.insert(name.clone()) {
            bail!("model.params: \"{name}\" is defined twice.");
        }
        let raw = &map[&name];
        let formula = value(raw)
            .and_then(Value::as_str)
            .filter(|_| !set.contains_key(&name))
            .map(str::to_owned);
        let mut param = Param {
            value: scope.values[&name],
            saved: (set.contains_key(&name).then(|| value(raw)).flatten()).and_then(Value::as_f64),
            formula,
            min: None,
            max: None,
            step: None,
            unit: "mm".into(),
            label: name.replace('_', " "),
            group: None,
            name,
        };
        if raw.is_object() {
            let f = Fields::new(raw, format!("model.params.{}", param.name), &scope)?;
            f.need("value")?;
            param.min = f.try_num("min")?;
            param.max = f.try_num("max")?;
            param.step = f.try_num("step")?;
            if let Some(unit) = f.try_text("unit")? {
                param.unit = unit.into();
            }
            if let Some(label) = f.try_text("label")? {
                param.label = label.into();
            }
            param.group = f.try_text("group")?.map(Into::into);
            f.finish()?;
            if let (Some(min), Some(max)) = (param.min, param.max) {
                ensure!(min <= max, "{}: \"min\" is above \"max\".", f.path);
            }
            ensure!(
                param.step.is_none_or(|s| s > 0.0),
                "{}: \"step\" must be above zero.",
                f.path
            );
            ensure!(
                param.min.is_none_or(|m| param.value >= m - 1e-9)
                    && param.max.is_none_or(|m| param.value <= m + 1e-9),
                "{}: {} is outside {} to {}.",
                f.path,
                param.value,
                param.min.map_or("-".into(), |v| v.to_string()),
                param.max.map_or("-".into(), |v| v.to_string()),
            );
        }
        out.push(param);
    }
    Ok((out, scope.values))
}

fn custom(source: Option<&Value>, scope: &Scope) -> Result<BTreeMap<String, Material>> {
    let known = materials();
    let mut out: BTreeMap<String, Material> = known
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect();
    let Some(source) = source else {
        return Ok(out);
    };
    for (id, value) in source
        .as_object()
        .context("model.materials: expected an object.")?
    {
        let f = Fields::new(value, format!("model.materials.{id}"), scope)?;
        let base = f
            .try_text("base")?
            .unwrap_or(if known.contains_key(id.as_str()) {
                id
            } else {
                "pla"
            });
        let mut m = known
            .get(base)
            .cloned()
            .with_context(|| format!("{}: unknown base \"{base}\".", f.path))?;
        m.name = f.try_text("name")?.unwrap_or(id).to_owned();
        if let Some(color) = f.try_text("color")? {
            m.color = hex(color).with_context(|| format!("{}.color: use #rrggbb.", f.path))?;
        }
        for (key, slot, low, high) in [
            ("metallic", &mut m.metallic, 0.0, 1.0),
            ("roughness", &mut m.roughness, 0.0, 1.0),
            ("density", &mut m.density, 0.001, 30.0),
            ("young", &mut m.young, 0.01, 2e6),
            ("poisson", &mut m.poisson, 0.0, 0.49),
            ("strength", &mut m.strength, 0.001, 1e5),
        ] {
            if let Some(v) = f.try_num(key)? {
                ensure!(
                    (low..=high).contains(&v),
                    "{}: expected {low} to {high}.",
                    f.at(key)
                );
                *slot = v;
            }
        }
        f.finish()?;
        out.insert(id.clone(), m);
    }
    Ok(out)
}

fn hex(color: &str) -> Option<[f64; 3]> {
    let digits = color
        .strip_prefix('#')
        .filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let n = u32::from_str_radix(digits, 16).ok()?;
    Some([16, 8, 0].map(|s| f64::from(n >> s & 255) / 255.0))
}

/// Ids go into links and file names.
fn id(f: &Fields) -> Result<String> {
    let id = f.text("id")?;
    ensure!(
        !id.is_empty()
            && id.len() <= 64
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
        "{}.id: use up to 64 letters, digits, _ and -.",
        f.path
    );
    Ok(id.into())
}

fn assembly(
    top: &Fields,
    scope: &Scope,
    materials: &BTreeMap<String, Material>,
) -> Result<(Vec<Part>, Vec<Joint>)> {
    let mut parts: Vec<Part> = vec![];
    let list = top.list("parts")?;
    ensure!(!list.is_empty(), "model.parts: add at least one part.");
    ensure!(list.len() <= PARTS, "model.parts: at most {PARTS} parts.");
    for (value, path) in list {
        let f = Fields::new(value, path, scope)?;
        let id = id(&f)?;
        ensure!(
            parts.iter().all(|p| p.id != id),
            "{}: another part is called \"{id}\".",
            f.path
        );
        let material = f.try_text("material")?.unwrap_or("pla");
        let material = materials.get(material).cloned().with_context(|| {
            let known: Vec<_> = materials.keys().map(String::as_str).collect();
            format!(
                "{}.material: unknown \"{material}\". Materials: {}.",
                f.path,
                known.join(", ")
            )
        })?;
        let infill = f.num_or("infill", 100.0)?;
        ensure!(
            (0.0..=100.0).contains(&infill),
            "{}.infill: expected 0 to 100 percent.",
            f.path
        );
        parts.push(Part {
            name: f.try_text("name")?.unwrap_or(&id).to_owned(),
            material,
            pose: placement(&f)?,
            explode: f.vec_or("explode", [0.0; 3])?,
            infill: infill / 100.0,
            fixed: f.flag("fixed", false)?,
            bought: f.flag("bought", false)?,
            shape: f.need("shape")?.clone(),
            id,
        });
        f.finish()?;
    }
    let mut joints: Vec<Joint> = vec![];
    let list = top.list("joints")?;
    for (value, path) in &list {
        let f = Fields::new(value, path.clone(), scope)?;
        let id = id(&f)?;
        ensure!(
            joints.iter().all(|j| j.id != id),
            "{path}: another joint is called \"{id}\"."
        );
        let kind = match f.text("type")? {
            "fixed" => JointKind::Fixed,
            "revolute" => JointKind::Revolute,
            "prismatic" => JointKind::Prismatic,
            "free" => JointKind::Free,
            other => {
                bail!("{path}.type: unknown \"{other}\". Use fixed, revolute, prismatic or free.")
            }
        };
        let moves = matches!(kind, JointKind::Revolute | JointKind::Prismatic);
        let axis = f.vec_or("axis", [0.0, 0.0, 1.0])?;
        ensure!(norm(axis) > 1e-6, "{path}.axis: the axis has no direction.");
        let limits = f.try_vec::<2>("limits")?;
        if let Some([low, high]) = limits {
            ensure!(
                low <= high,
                "{path}.limits: the first must not be above the second."
            );
        }
        let value = f.num_or("value", 0.0)?;
        let speed = f.try_num("speed")?;
        let friction = f.try_num("friction")?;
        ensure!(
            friction.is_none_or(|friction| friction >= 0.0),
            "{path}.friction: use 0 or more."
        );
        ensure!(
            moves || (value == 0.0 && speed.is_none() && limits.is_none() && friction.is_none()),
            "{path}: only revolute and prismatic joints have a value, limits, a speed or friction."
        );
        if let Some([low, high]) = limits {
            ensure!(
                (low - 1e-9..=high + 1e-9).contains(&value),
                "{path}.value: {value} is outside the limits {low} to {high}."
            );
        }
        // Checked with the followed joint below.
        f.get("follows");
        f.get("ratio");
        let child = part(&parts, f.text("child")?, &f.at("child"))?;
        joints.push(Joint {
            id,
            kind,
            parent: part(&parts, f.text("parent")?, &f.at("parent"))?,
            child,
            origin: match f.try_vec("origin")? {
                Some(o) => o,
                // Most joints turn about the place the part was put at.
                None => parts[child].pose.point([0.0; 3]),
            },
            axis: unit(axis),
            limits,
            value,
            speed,
            friction,
            follows: None,
        });
        f.finish()?;
    }
    for (i, (value, path)) in list.iter().enumerate() {
        let f = Fields::new(value, path.clone(), scope)?;
        let Some(leader) = f.try_text("follows")? else {
            ensure!(f.get("ratio").is_none(), "{path}.ratio needs \"follows\".");
            continue;
        };
        let at = joints
            .iter()
            .position(|j| j.id == leader)
            .with_context(|| format!("{path}.follows: there is no joint \"{leader}\"."))?;
        for j in [&joints[i], &joints[at]] {
            ensure!(
                matches!(j.kind, JointKind::Revolute | JointKind::Prismatic),
                "{path}.follows: \"{}\" does not move.",
                j.id
            );
        }
        let ratio = f.num_or("ratio", 1.0)?;
        joints[i].follows = Some((at, ratio));
    }
    // A train of gears: each one follows the first, by the product of ratios.
    let own: Vec<_> = joints.iter().map(|j| (j.value, j.follows)).collect();
    for (i, (_, path)) in list.iter().enumerate() {
        let (mut at, mut ratio, mut value) = (i, 1.0, own[i].0);
        for _ in 0..=own.len() {
            let Some((next, by)) = own[at].1 else { break };
            (at, ratio) = (next, ratio * by);
            value += own[at].0 * ratio;
        }
        ensure!(
            own[at].1.is_none(),
            "{path}.follows: these joints follow each other in a circle."
        );
        ensure!(
            ratio.is_finite() && value.is_finite(),
            "{path}.follows: the combined ratio and joint value must be finite."
        );
        if let Some([low, high]) = joints[i].limits.filter(|_| own[i].1.is_some()) {
            ensure!(
                (low - 1e-9..=high + 1e-9).contains(&value),
                "{path}: following \"{}\" puts it at {value}, outside the limits {low} to {high}.",
                joints[at].id
            );
        }
        joints[i].value = value;
        joints[i].follows = own[i].1.map(|_| (at, ratio));
    }
    for (i, joint) in joints.iter().enumerate() {
        if joint.kind == JointKind::Free {
            continue;
        }
        let path = format!("model.joints[{i}]");
        ensure!(
            joints
                .iter()
                .filter(|j| j.child == joint.child && j.kind != JointKind::Free)
                .count()
                == 1,
            "{path}: part \"{}\" is carried by two joints.",
            parts[joint.child].id
        );
        let mut at = joint.parent;
        for _ in 0..=parts.len() {
            ensure!(at != joint.child, "{path}: the joints form a loop.");
            match joints
                .iter()
                .find(|j| j.child == at && j.kind != JointKind::Free)
            {
                Some(next) => at = next.parent,
                None => break,
            }
        }
    }
    Ok((parts, joints))
}

/// `rotate` (degrees about x, then y, then z), then `at`.
pub fn placement(f: &Fields) -> Result<Pose> {
    let turn = f.vec_or("rotate", [0.0; 3])?;
    let at = f.vec_or("at", [0.0; 3])?;
    Ok(Pose::shift(at).after(&Pose::turn(turn)))
}

fn region(value: &Value, path: String, scope: &Scope) -> Result<Region> {
    let f = Fields::new(value, path, scope)?;
    let face = f.try_text("face")?;
    let corners = f.get("box");
    let sphere = f.try_vec::<4>("sphere")?;
    f.finish()?;
    match (face, corners, sphere) {
        (Some(face), None, None) => Ok(Region::Face(face.into())),
        (None, Some(b), None) => {
            let list = b
                .as_array()
                .filter(|l| l.len() == 2)
                .with_context(|| format!("{}.box: expected two corners.", f.path))?;
            let (a, b) = (
                scope.numbers::<3>(&list[0], &f.at("box"))?,
                scope.numbers::<3>(&list[1], &f.at("box"))?,
            );
            Ok(Region::Box([
                [0, 1, 2].map(|i| a[i].min(b[i])),
                [0, 1, 2].map(|i| a[i].max(b[i])),
            ]))
        }
        (None, None, Some([x, y, z, r])) => {
            ensure!(r > 0.0, "{}.sphere: the radius must be above zero.", f.path);
            Ok(Region::Sphere([x, y, z], r))
        }
        _ => bail!(
            "{}: use one of {{\"face\": label}}, {{\"box\": [corner, corner]}} or \
             {{\"sphere\": [x, y, z, r]}}.",
            f.path
        ),
    }
}

fn simulation(
    source: Option<&Value>,
    scope: &Scope,
    parts: &[Part],
) -> Result<(Vec<Stress>, Motion)> {
    let Some(source) = source else {
        return Ok((vec![], Motion::default()));
    };
    let f = Fields::new(source, "model.simulation", scope)?;
    let mut cases = vec![];
    for (value, path) in f.list("stress")? {
        let c = Fields::new(value, path, scope)?;
        let regions = |key| -> Result<Vec<Region>> {
            c.list(key)?
                .into_iter()
                .map(|(v, p)| region(v, p, scope))
                .collect()
        };
        let fixed = regions("fixed")?;
        ensure!(
            !fixed.is_empty(),
            "{}.fixed: hold the part somewhere.",
            c.path
        );
        let mut loads = vec![];
        for (value, path) in c.list("loads")? {
            let l = Fields::new(value, path, scope)?;
            loads.push(Load {
                at: region(l.need("at")?, l.at("at"), scope)?,
                force: l.vec_or("force", [0.0; 3])?,
            });
            l.finish()?;
        }
        ensure!(!loads.is_empty(), "{}.loads: add a load.", c.path);
        cases.push(Stress {
            name: c.try_text("name")?.unwrap_or("Load").into(),
            part: part(parts, c.text("part")?, &c.at("part"))?,
            fixed,
            loads,
            cells: c.try_count("cells", 400)?,
        });
        c.finish()?;
    }
    let mut motion = Motion::default();
    if let Some(value) = f.get("motion") {
        let m = Fields::new(value, "model.simulation.motion", scope)?;
        motion.gravity = m.vec_or("gravity", motion.gravity)?;
        motion.ground = m.flag("ground", true)?;
        motion.seconds = m.num_or("seconds", motion.seconds)?;
        ensure!(
            (0.1..=60.0).contains(&motion.seconds),
            "{}: expected 0.1 to 60.",
            m.at("seconds")
        );
        for (value, path) in m.list("pushes")? {
            let p = Fields::new(value, path, scope)?;
            motion.pushes.push(Push {
                part: part(parts, p.text("part")?, &p.at("part"))?,
                at: p
                    .try_vec("at")?
                    .with_context(|| format!("{}: \"at\" is missing.", p.path))?,
                impulse: p
                    .try_vec("impulse")?
                    .with_context(|| format!("{}: \"impulse\" is missing.", p.path))?,
            });
            p.finish()?;
        }
        m.finish()?;
    }
    f.finish()?;
    Ok((cases, motion))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HINGE: &str = r##"{
      "schema_version": 1, "units": "mm", "title": "Hinge",
      "params": {
        "width": {"value": 40, "min": 20, "max": 90, "step": 1, "label": "Width"},
        "inner": "width - 2 * wall",
        "angle": {"value": 90, "unit": "°"},
        "wall": 2
      },
      "materials": {"red": {"base": "petg", "color": "#ff0000"}},
      "parts": [
        {"id": "base", "shape": {"op": "box", "size": ["width", 10, 4]}},
        {"id": "lid", "at": [10, 0, 0], "material": "red", "shape": {"op": "box", "size": [1, 1, 1]}}
      ],
      "joints": [{"id": "h", "type": "revolute", "parent": "base", "child": "lid", "origin": [0, 0, 0],
        "axis": [0, 0, 2], "limits": [0, 180], "value": "angle"}],
      "simulation": {"stress": [{"part": "base", "fixed": [{"face": "box.bottom"}],
        "loads": [{"at": {"box": [[1,1,1],[0,0,0]]}, "force": [0, 0, -20]}]}]}
    }"##;

    #[test]
    fn reads_parameters_in_order_and_moves_joints() {
        let model = Model::parse(HINGE).unwrap();
        let names: Vec<_> = model.params.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["width", "inner", "angle", "wall"]);
        assert_eq!(model.params[1].value, 36.0);
        assert_eq!(model.params[1].formula.as_deref(), Some("width - 2 * wall"));
        assert_eq!(model.parts[1].material.color, [1.0, 0.0, 0.0]);
        let at = model.poses()[1].point([0.0; 3]);
        assert!(norm(crate::mesh::sub(at, [0.0, 10.0, 0.0])) < 1e-12);
        let set = BTreeMap::from([("width".to_owned(), 50.0)]);
        assert_eq!(Model::with(HINGE, &set).unwrap().params[1].value, 46.0);
    }

    #[test]
    fn names_the_place_of_a_mistake() {
        for (from, to, expected) in [
            ("\"wall\": 2", "\"wall\": \"inner\"", "depends on itself"),
            ("\"value\": 40", "\"value\": 400", "outside 20 to 90"),
            ("\"title\"", "\"titel\"", "unknown field \"titel\""),
            (
                "\"material\": \"red\"",
                "\"material\": \"gold\"",
                "parts[1].material",
            ),
            ("\"child\": \"lid\"", "\"child\": \"base\"", "loop"),
            (
                "\"value\": \"angle\"",
                "\"value\": 200",
                "outside the limits",
            ),
            (
                "\"schema_version\": 1",
                "\"schema_version\": 9",
                "schema version 9",
            ),
            (
                "\"part\": \"base\"",
                "\"part\": \"bas\"",
                "Parts: base, lid",
            ),
            ("\"inner\": \"width", "\"inner\": \"widht", "widht"),
        ] {
            assert!(HINGE.contains(from), "{from}");
            let error = Model::parse(&HINGE.replace(from, to))
                .err()
                .map(|e| format!("{e:#}"))
                .unwrap_or_default();
            assert!(error.contains(expected), "{to}: {error}");
        }
    }

    #[test]
    fn long_chains_of_nested_formulas_are_refused() {
        let model = |count: usize, deep: usize| {
            let mut params = serde_json::Map::new();
            for i in 0..count {
                let formula = format!("{}p{} + 1{}", "(".repeat(deep), i + 1, ")".repeat(deep));
                params.insert(format!("p{i}"), formula.into());
            }
            params.insert(format!("p{count}"), 1.into());
            let parts =
                serde_json::json!([{"id": "a", "shape": {"op": "box", "size": ["p0", 1, 1]}}]);
            Model::parse(
                &serde_json::json!({"schema_version": 1, "params": params, "parts": parts})
                    .to_string(),
            )
        };
        assert_eq!(model(100, 5).unwrap().params[0].value, 101.0);
        assert_eq!(model(8, 60).unwrap().params[0].value, 9.0);
        let error = format!("{:#}", model(98, 40).err().unwrap());
        assert!(error.contains("too long a chain"), "{error}");
    }

    #[test]
    fn a_follower_stays_within_its_own_limits() {
        let model = |ratio: f64| {
            let part =
                |id| serde_json::json!({"id": id, "shape": {"op": "box", "size": [1, 1, 1]}});
            Model::parse(
                &serde_json::json!({"schema_version": 1, "parts": [part("a"), part("b"), part("c")],
                "joints": [
                    {"id": "lead", "type": "revolute", "parent": "a", "child": "b", "axis": [0, 0, 1], "value": 90},
                    {"id": "tail", "type": "revolute", "parent": "a", "child": "c", "axis": [0, 0, 1],
                     "follows": "lead", "ratio": ratio, "limits": [0, 45]}]})
                .to_string(),
            )
        };
        assert_eq!(model(0.5).unwrap().joints[1].value, 45.0);
        let error = format!("{:#}", model(2.0).err().unwrap());
        assert!(
            error.contains("at 180, outside the limits 0 to 45"),
            "{error}"
        );
    }
}
