//! Basic STEP: solids bounded by planes, cylinders, cones, spheres and tori,
//! tessellated within 0.02 mm, and their places in an assembly. Anything
//! else is refused by name.
mod geometry;
mod parse;
mod tessellate;

use super::{Body, Budget, Soup};
use crate::mesh::{Pose, V};
use anyhow::{Context, Result, bail, ensure};
use geometry::Frame;
use parse::{Entity, Value};
use std::collections::{BTreeMap, HashMap};

struct Step {
    entities: HashMap<u32, Entity>,
    /// Millimetres in one length unit.
    length: f64,
    /// Radians in one angle unit.
    angle: f64,
}

impl Step {
    fn entity(&self, id: u32) -> Result<&Entity> {
        self.entities
            .get(&id)
            .with_context(|| format!("The STEP file refers to a missing entity #{id}."))
    }

    fn kind(&self, id: u32) -> Result<&str> {
        Ok(&self.entity(id)?[0].0)
    }

    fn record(&self, id: u32, name: &str) -> Option<&[Value]> {
        let entity = self.entities.get(&id)?;
        entity.iter().find(|r| r.0 == name).map(|r| r.1.as_slice())
    }

    /// The arguments of the entity's first record.
    fn args(&self, id: u32) -> Result<&[Value]> {
        Ok(&self.entity(id)?[0].1)
    }

    fn arg(&self, id: u32, n: usize) -> Result<&Value> {
        self.args(id)?
            .get(n)
            .with_context(|| format!("The STEP entity #{id} is missing a value."))
    }

    fn reference(&self, id: u32, n: usize) -> Result<u32> {
        self.arg(id, n)?
            .id()
            .with_context(|| format!("The STEP entity #{id} is missing a reference."))
    }

    fn number(&self, id: u32, n: usize) -> Result<f64> {
        self.arg(id, n)?
            .number()
            .with_context(|| format!("The STEP entity #{id} is missing a number."))
    }

    fn triple(&self, id: u32) -> Result<V> {
        let list = self.arg(id, 1)?.list();
        let mut out = [0.0; 3];
        for (i, out) in out.iter_mut().enumerate().take(list.len()) {
            *out = list[i]
                .number()
                .with_context(|| format!("The STEP entity #{id} has a broken coordinate."))?;
        }
        Ok(out)
    }

    fn point(&self, id: u32) -> Result<V> {
        super::point(self.triple(id)?.map(|x| x * self.length))
    }

    fn placement(&self, id: u32) -> Result<Frame> {
        let origin = self.point(self.reference(id, 1)?)?;
        let direction = |n, or| match self.args(id)?.get(n).and_then(Value::id) {
            Some(d) => self.triple(d),
            None => Ok(or),
        };
        Ok(Frame::new(
            origin,
            direction(2, [0.0, 0.0, 1.0])?,
            direction(3, [1.0, 0.0, 0.0])?,
        ))
    }

    /// The colour a style list leads to.
    fn color(&self, styles: &Value) -> Option<V> {
        let mut stack: Vec<&Value> = vec![styles];
        let mut visits = 0;
        while let Some(value) = stack.pop() {
            visits += 1;
            if visits > 64 {
                break;
            }
            match value {
                Value::List(l) => stack.extend(l.iter().take(16)),
                Value::Ref(id) => {
                    if let Some([_, r, g, b]) = self.record(*id, "COLOUR_RGB") {
                        return Some([r.number()?, g.number()?, b.number()?]);
                    }
                    if let Some([name]) = self.record(*id, "DRAUGHTING_PRE_DEFINED_COLOUR") {
                        return named(name.text()?);
                    }
                    for (_, args) in self.entities.get(id)?.iter().take(16) {
                        stack.extend(args.iter().take(16));
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// What a unit of `kind` is worth: millimetres or radians.
    fn unit(&self, ids: &[u32], kind: &str) -> Option<f64> {
        let context = ids
            .iter()
            .find_map(|&i| self.record(i, "GLOBAL_UNIT_ASSIGNED_CONTEXT"))?;
        let unit = context
            .first()?
            .list()
            .iter()
            .filter_map(Value::id)
            .find(|&u| self.record(u, kind).is_some())?;
        if let Some(args) = self.record(unit, "CONVERSION_BASED_UNIT") {
            return match args.first()?.text()?.to_ascii_uppercase().as_str() {
                "INCH" => Some(25.4),
                "FOOT" => Some(304.8),
                "DEGREE" => Some(std::f64::consts::PI / 180.0),
                _ => None,
            };
        }
        let si = self.record(unit, "SI_UNIT")?;
        if kind != "LENGTH_UNIT" {
            return Some(1.0);
        }
        Some(match si.first()? {
            Value::Name(p) if p == "MILLI" => 1.0,
            Value::Name(p) if p == "CENTI" => 10.0,
            Value::Name(p) if p == "DECI" => 100.0,
            Value::Name(p) if p == "MICRO" => 0.001,
            _ => 1000.0,
        })
    }
}

fn named(name: &str) -> Option<V> {
    Some(match name {
        "red" => [1.0, 0.0, 0.0],
        "green" => [0.0, 1.0, 0.0],
        "blue" => [0.0, 0.0, 1.0],
        "yellow" => [1.0, 1.0, 0.0],
        "magenta" => [1.0, 0.0, 1.0],
        "cyan" => [0.0, 1.0, 1.0],
        "black" => [0.0; 3],
        "white" => [1.0; 3],
        _ => return None,
    })
}

const SOLIDS: [&str; 4] = [
    "MANIFOLD_SOLID_BREP",
    "BREP_WITH_VOIDS",
    "FACETED_BREP",
    "SHELL_BASED_SURFACE_MODEL",
];

pub(super) fn read(bytes: &[u8], budget: &mut Budget) -> Result<Vec<Body>> {
    ensure!(
        bytes.len() <= 64 << 20,
        "STEP files over 64 MB are not read."
    );
    let entities = parse::parse(bytes)?;
    let mut ids: Vec<u32> = entities.keys().copied().collect();
    ids.sort_unstable();
    let mut step = Step {
        entities,
        length: 1.0,
        angle: 1.0,
    };
    step.length = step
        .unit(&ids, "LENGTH_UNIT")
        .context("The STEP file does not give a length unit that is understood.")?;
    step.angle = step.unit(&ids, "PLANE_ANGLE_UNIT").unwrap_or(1.0);
    ensure!(
        !ids.iter().any(|&i| step.record(i, "MAPPED_ITEM").is_some()),
        "This STEP file places parts with MAPPED_ITEM, which is not supported."
    );
    let assembly = Assembly::new(&step, &ids)?;
    let mut bodies = vec![];
    let mut edges = HashMap::new();
    for &solid in &ids {
        if !SOLIDS.contains(&step.kind(solid)?) {
            continue;
        }
        let mut soup = Soup::default();
        let mut faces = vec![];
        let mut first_face = None;
        for (shell, flip) in step.shells(solid)? {
            for face in step.arg(shell, 1)?.list() {
                let face = face.id().context("A STEP shell lists a non-face.")?;
                first_face.get_or_insert(face);
                let surface = step.face(face, flip, &mut soup, faces.len(), &mut edges, budget)?;
                faces.push((format!("face{}", faces.len() + 1), surface));
            }
        }
        if soup.triangles.is_empty() {
            continue;
        }
        let part = assembly.part(solid);
        let color = assembly
            .colors
            .get(&solid)
            .or_else(|| assembly.colors.get(&first_face?))
            .copied();
        let name = part
            .name
            .unwrap_or_else(|| format!("solid {}", bodies.len() + 1));
        let mesh = soup.body(name, &super::IDENTITY, faces)?;
        for pose in assembly.poses(part.representation, budget)? {
            budget.part(&bodies)?;
            budget.triangles(mesh.mesh.triangles.len())?;
            bodies.push(Body {
                pose,
                color,
                material: part.material.clone(),
                ..mesh.clone()
            });
        }
    }
    if bodies.is_empty() {
        bail!("The STEP file has no solids that can be read.");
    }
    Ok(bodies)
}

impl Step {
    /// The solid's shells, and whether each is turned over.
    fn shells(&self, solid: u32) -> Result<Vec<(u32, bool)>> {
        let mut shells = vec![];
        match self.kind(solid)? {
            "SHELL_BASED_SURFACE_MODEL" => {
                for s in self.arg(solid, 1)?.list() {
                    shells.push(s.id().context("A broken STEP shell list.")?);
                }
            }
            kind => {
                shells.push(self.reference(solid, 1)?);
                if kind == "BREP_WITH_VOIDS" {
                    for s in self.arg(solid, 2)?.list() {
                        shells.push(s.id().context("A broken STEP shell list.")?);
                    }
                }
            }
        }
        ensure!(shells.len() <= 4096, "A STEP solid has too many shells.");
        shells
            .into_iter()
            .map(|s| {
                Ok(if self.kind(s)? == "ORIENTED_CLOSED_SHELL" {
                    let turned = matches!(self.arg(s, 3)?, Value::Name(n) if n == "F");
                    (self.reference(s, 2)?, turned)
                } else {
                    (s, false)
                })
            })
            .collect()
    }
}

/// How representations, products and styles hang together.
#[derive(Default)]
struct Assembly {
    /// Solid → the representation that lists it.
    homes: HashMap<u32, u32>,
    /// Representations that are one and the same shape.
    same: HashMap<u32, Vec<u32>>,
    /// Child representation → parent and the child's place in it.
    placed: HashMap<u32, Vec<(u32, Pose)>>,
    /// Representation → product name and material.
    products: BTreeMap<u32, (String, Option<String>)>,
    colors: HashMap<u32, V>,
}

struct Part {
    representation: Option<u32>,
    name: Option<String>,
    material: Option<String>,
}

const LINKS: usize = 1 << 16;

impl Assembly {
    fn new(step: &Step, ids: &[u32]) -> Result<Self> {
        let mut a = Assembly::default();
        // The product definition of each representation.
        let mut definitions = HashMap::new();
        for &id in ids {
            let kind = step.kind(id)?;
            if kind.ends_with("REPRESENTATION") && step.args(id)?.len() == 3 {
                for item in step.arg(id, 1)?.list().iter().filter_map(Value::id) {
                    if step.kind(item).is_ok_and(|k| SOLIDS.contains(&k)) {
                        a.homes.entry(item).or_insert(id);
                    }
                }
            }
            if kind == "SHAPE_DEFINITION_REPRESENTATION" {
                let shape = step.reference(id, 0)?;
                if let Ok(definition) = step.reference(shape, 2)
                    && step.kind(definition)? == "PRODUCT_DEFINITION"
                {
                    let representation = step.reference(id, 1)?;
                    definitions.insert(representation, definition);
                    let product = step.reference(step.reference(definition, 2)?, 2)?;
                    let text = |n| step.arg(product, n).ok().and_then(Value::text);
                    let name = text(1).filter(|t| !t.is_empty()).or_else(|| text(0));
                    a.products.insert(
                        representation,
                        (
                            name.unwrap_or_default().to_owned(),
                            text(2).filter(|t| !t.is_empty()).map(str::to_owned),
                        ),
                    );
                }
            }
            if kind == "SHAPE_REPRESENTATION_RELATIONSHIP" {
                let (x, y) = (step.reference(id, 2)?, step.reference(id, 3)?);
                for (from, to) in [(x, y), (y, x)] {
                    let same = a.same.entry(from).or_default();
                    ensure!(same.len() < 64, "Too many linked STEP representations.");
                    same.push(to);
                }
            }
            if (kind == "STYLED_ITEM" || kind == "OVER_RIDING_STYLED_ITEM")
                && let Some(color) = step.color(step.arg(id, 1)?)
            {
                a.colors.insert(step.reference(id, 2)?, color);
            }
        }
        // Which definition each occurrence's relationship moves.
        let mut children = HashMap::new();
        for &id in ids {
            if step.kind(id)? != "CONTEXT_DEPENDENT_SHAPE_REPRESENTATION" {
                continue;
            }
            let usage = step.reference(step.reference(id, 1)?, 2)?;
            children.insert(step.reference(id, 0)?, step.reference(usage, 4)?);
        }
        for &id in ids {
            let (Some(relation), Some(with)) = (
                step.record(id, "REPRESENTATION_RELATIONSHIP"),
                step.record(id, "REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION"),
            ) else {
                continue;
            };
            let broken = "A broken STEP assembly relationship.";
            let mut child = relation.get(2).and_then(Value::id).context(broken)?;
            let mut parent = relation.get(3).and_then(Value::id).context(broken)?;
            let transform = with.first().and_then(Value::id).context(broken)?;
            let mut from = step.placement(step.reference(transform, 2)?)?;
            let mut to = step.placement(step.reference(transform, 3)?)?;
            // Some writers name the assembly first.
            if let Some(&moved) = children.get(&id)
                && definitions.get(&parent) == Some(&moved)
            {
                std::mem::swap(&mut child, &mut parent);
                std::mem::swap(&mut from, &mut to);
            }
            let place = to.pose().after(&from.pose().inverse());
            a.placed.entry(child).or_default().push((parent, place));
        }
        Ok(a)
    }

    /// The representations that are the same shape as `start`.
    fn class(&self, start: u32) -> Result<Vec<u32>> {
        let mut class = vec![start];
        let mut next = 0;
        while let Some(&r) = class.get(next) {
            next += 1;
            for &other in self.same.get(&r).into_iter().flatten() {
                if !class.contains(&other) {
                    ensure!(class.len() < 64, "Too many linked STEP representations.");
                    class.push(other);
                }
            }
        }
        Ok(class)
    }

    fn part(&self, solid: u32) -> Part {
        let representation = self.homes.get(&solid).copied();
        let product = representation
            .and_then(|r| self.class(r).ok())
            .and_then(|class| class.into_iter().find_map(|r| self.products.get(&r)));
        Part {
            representation,
            name: product.map(|p| p.0.clone()).filter(|n| !n.is_empty()),
            material: product.and_then(|p| p.1.clone()),
        }
    }

    /// Every place a representation's contents appear at.
    fn poses(&self, representation: Option<u32>, budget: &Budget) -> Result<Vec<Pose>> {
        let Some(start) = representation else {
            return Ok(vec![Pose::IDENTITY]);
        };
        let mut found = vec![];
        let mut stack = vec![(start, Pose::IDENTITY, 0)];
        let mut visits = 0;
        while let Some((representation, pose, depth)) = stack.pop() {
            visits += 1;
            ensure!(
                visits <= LINKS && stack.len() <= LINKS,
                "The STEP assembly places too many parts."
            );
            ensure!(
                depth <= budget.limits.depth,
                "The STEP assembly nests too deeply."
            );
            let mut top = true;
            for r in self.class(representation)? {
                for (parent, place) in self.placed.get(&r).into_iter().flatten() {
                    ensure!(
                        stack.len() < LINKS,
                        "The STEP assembly places too many parts."
                    );
                    stack.push((*parent, place.after(&pose), depth + 1));
                    top = false;
                }
            }
            if top {
                ensure!(
                    found.len() < budget.limits.parts,
                    "The file has over {} parts.",
                    budget.limits.parts
                );
                found.push(pose);
            }
        }
        Ok(found)
    }
}
