//! 3MF Core: the meshes the build places, through components and the
//! production extension's further model files.
use super::{Body, Budget, Soup, surface};
use crate::mesh::V;
use anyhow::{Context, Result, anyhow, bail, ensure};
use quick_xml::{Reader, events::Event};
use std::{
    collections::HashMap,
    io::{Cursor, Read},
};
use zip::ZipArchive;

type Matrix = [[f64; 4]; 3];
/// A model file and an object id in it.
type Key = (String, u32);
/// The name and colour of each entry of a property group.
type Group = Vec<(Option<String>, Option<V>)>;

#[derive(Default)]
struct Object {
    name: String,
    vertices: Vec<V>,
    triangles: Vec<[usize; 3]>,
    components: Vec<(Key, Matrix)>,
    /// Property group and index.
    property: Option<(u32, usize)>,
}

#[derive(Default)]
struct Scene {
    objects: HashMap<Key, Object>,
    groups: HashMap<Key, Group>,
    build: Vec<(Key, Matrix)>,
    /// Millimetres in one unit of the main file.
    unit: f64,
    /// Model files named by components, not all read yet.
    wanted: Vec<String>,
}

pub(super) fn read(bytes: &[u8], budget: &mut Budget) -> Result<Vec<Body>> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).context("This 3MF is not a ZIP file.")?;
    let mut left = budget.limits.unpacked;
    let mut entry = |name: &str| -> Result<Option<String>> {
        let Ok(file) = zip.by_name(name.trim_start_matches('/')) else {
            return Ok(None);
        };
        // The sizes a ZIP declares are not to be trusted.
        let mut data = vec![];
        file.take(left as u64 + 1)
            .read_to_end(&mut data)
            .context("The 3MF file is damaged.")?;
        left = left
            .checked_sub(data.len())
            .context("The 3MF unpacks to too much data.")?;
        String::from_utf8(data)
            .map(Some)
            .context("The 3MF has a model that is not UTF-8 text.")
    };
    let mut main = String::from("3D/3dmodel.model");
    if let Some(rels) = entry("_rels/.rels")? {
        walk(&rels, |name, attributes, _| {
            if name == "Relationship"
                && attributes
                    .get("Type")
                    .is_some_and(|t| t.ends_with("/3dmodel"))
                && let Some(target) = attributes.get("Target")
            {
                main = target.trim_start_matches('/').to_owned();
            }
            Ok(())
        })?;
    }
    let mut scene = Scene {
        unit: 1.0,
        wanted: vec![main.clone()],
        ..Scene::default()
    };
    let mut read: Vec<String> = vec![];
    while let Some(path) = scene.wanted.pop() {
        if read.contains(&path) {
            continue;
        }
        ensure!(read.len() < 1024, "The 3MF has too many model files.");
        let text = entry(&path)?.with_context(|| format!("The 3MF has no file {path}."))?;
        model(&text, &path, path == main, &mut scene, budget)?;
        read.push(path);
    }
    instances(&scene, budget)
}

type Attributes = HashMap<String, String>;

/// Calls `f` for the start and the end of every element, by local names.
fn walk(text: &str, mut f: impl FnMut(&str, &Attributes, bool) -> Result<()>) -> Result<()> {
    let mut reader = Reader::from_str(text);
    let mut depth = 0usize;
    let none = Attributes::new();
    loop {
        let event = reader
            .read_event()
            .map_err(|e| anyhow!("The 3MF has broken XML: {e}"))?;
        let (element, empty) = match &event {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(e) => {
                depth = depth.saturating_sub(1);
                f(
                    &String::from_utf8_lossy(e.local_name().as_ref()),
                    &none,
                    true,
                )?;
                continue;
            }
            Event::Eof => {
                ensure!(depth == 0, "The 3MF has a model that is cut short.");
                return Ok(());
            }
            _ => continue,
        };
        let mut attributes = Attributes::new();
        for a in element.attributes() {
            let a = a.map_err(|e| anyhow!("The 3MF has broken XML: {e}"))?;
            let value = a
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map_err(|e| anyhow!("The 3MF has broken XML: {e}"))?;
            attributes.insert(
                String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned(),
                value.into_owned(),
            );
            ensure!(attributes.len() <= 64, "The 3MF has too many attributes.");
        }
        let name = element.local_name();
        let name = String::from_utf8_lossy(name.as_ref());
        f(&name, &attributes, false)?;
        if empty {
            f(&name, &none, true)?;
        } else {
            depth += 1;
            ensure!(depth <= 64, "The 3MF nests too deeply.");
        }
    }
}

fn number<T: std::str::FromStr>(a: &Attributes, key: &str) -> Result<T> {
    a.get(key)
        .and_then(|v| v.trim().parse().ok())
        .with_context(|| format!("The 3MF has an element without a valid \"{key}\"."))
}

/// 3MF writes the images of the three axes and then the translation.
fn matrix(a: &Attributes) -> Result<Matrix> {
    let Some(text) = a.get("transform") else {
        return Ok(super::IDENTITY);
    };
    let n: Vec<f64> = text
        .split_whitespace()
        .take(13)
        .map(str::parse)
        .collect::<Result<_, _>>()
        .context("The 3MF has a transform that is not numbers.")?;
    ensure!(n.len() == 12, "A 3MF transform needs 12 numbers.");
    Ok([0, 1, 2].map(|i| [n[i], n[3 + i], n[6 + i], n[9 + i]]))
}

fn color(text: &str) -> Option<V> {
    let hex = text.strip_prefix('#')?;
    let channel = |i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    Some([0, 2, 4].map(channel))
        .filter(|c| c.iter().all(Option::is_some))
        .map(|c| c.map(|x| f64::from(x.unwrap_or(0)) / 255.0))
}

fn model(text: &str, path: &str, main: bool, scene: &mut Scene, budget: &mut Budget) -> Result<()> {
    let mut object: Option<(u32, Object)> = None;
    let mut group: Option<u32> = None;
    let key = |a: &Attributes, scene: &mut Scene| -> Result<Key> {
        let file = match a.get("path") {
            Some(p) => {
                let p = p.trim_start_matches('/').to_owned();
                ensure!(
                    scene.wanted.len() < 1 << 16,
                    "The 3MF names too many files."
                );
                if scene.wanted.last() != Some(&p) {
                    scene.wanted.push(p.clone());
                }
                p
            }
            None => path.to_owned(),
        };
        Ok((file, number(a, "objectid")?))
    };
    walk(text, |name, a, end| {
        if end {
            if name == "object"
                && let Some((id, done)) = object.take()
            {
                scene.objects.insert((path.to_owned(), id), done);
            }
            if name == "basematerials" || name == "colorgroup" {
                group = None;
            }
            return Ok(());
        }
        match name {
            "model" if main => {
                scene.unit = match a.get("unit").map_or("millimeter", String::as_str) {
                    "micron" => 0.001,
                    "millimeter" => 1.0,
                    "centimeter" => 10.0,
                    "inch" => 25.4,
                    "foot" => 304.8,
                    "meter" => 1000.0,
                    other => bail!("The 3MF uses an unknown unit \"{other}\"."),
                }
            }
            "basematerials" | "colorgroup" => {
                let id = number(a, "id")?;
                group = Some(id);
                scene.groups.entry((path.to_owned(), id)).or_default();
            }
            "base" | "color" => {
                if let Some(entries) = group.and_then(|g| scene.groups.get_mut(&(path.into(), g))) {
                    ensure!(entries.len() < 1 << 16, "The 3MF has too many materials.");
                    let shade = a.get("displaycolor").or_else(|| a.get("color"));
                    entries.push((a.get("name").cloned(), shade.and_then(|c| color(c))));
                }
            }
            "object" => {
                ensure!(
                    scene.objects.len() < 1 << 16,
                    "The 3MF has too many objects."
                );
                let property = a.contains_key("pid").then(|| -> Result<_> {
                    let index = a.get("pindex").map_or(Ok(0), |_| number(a, "pindex"))?;
                    Ok((number(a, "pid")?, index))
                });
                object = Some((
                    number(a, "id")?,
                    Object {
                        name: a.get("name").cloned().unwrap_or_default(),
                        property: property.transpose()?,
                        ..Object::default()
                    },
                ));
            }
            "vertex" => {
                if let Some((_, o)) = &mut object {
                    budget.points(1)?;
                    o.vertices
                        .push([number(a, "x")?, number(a, "y")?, number(a, "z")?]);
                }
            }
            "triangle" => {
                if let Some((_, o)) = &mut object {
                    budget.triangles(1)?;
                    let t = [number(a, "v1")?, number(a, "v2")?, number(a, "v3")?];
                    ensure!(
                        t.iter().all(|&i: &usize| i < o.vertices.len()),
                        "The 3MF has a triangle without its corners."
                    );
                    o.triangles.push(t);
                    if o.property.is_none() && a.contains_key("pid") && a.contains_key("p1") {
                        o.property = Some((number(a, "pid")?, number(a, "p1")?));
                    }
                }
            }
            "component" => {
                let part = (key(a, scene)?, matrix(a)?);
                if let Some((_, o)) = &mut object {
                    ensure!(
                        o.components.len() < 1 << 16,
                        "The 3MF has too many components."
                    );
                    o.components.push(part);
                }
            }
            "item" => {
                ensure!(
                    scene.build.len() < 1 << 16,
                    "The 3MF builds too many items."
                );
                let item = (key(a, scene)?, matrix(a)?);
                scene.build.push(item);
            }
            _ => {}
        }
        Ok(())
    })
}

fn compose(a: &Matrix, b: &Matrix) -> Matrix {
    crate::mesh::Pose(*a).after(&crate::mesh::Pose(*b)).0
}

fn instances(scene: &Scene, budget: &mut Budget) -> Result<Vec<Body>> {
    // The triangles read were counted once; count what is placed instead.
    budget.triangles = 0;
    budget.points = 0;
    let unit = scene.unit;
    let scale = [
        [unit, 0.0, 0.0, 0.0],
        [0.0, unit, 0.0, 0.0],
        [0.0, 0.0, unit, 0.0],
    ];
    let mut bodies = vec![];
    let mut stack: Vec<(&Key, Matrix, usize)> = scene
        .build
        .iter()
        .rev()
        .map(|(key, m)| (key, compose(&scale, m), 0))
        .collect();
    // Components that share components grow exponentially.
    let mut visits = 0;
    while let Some((key, m, depth)) = stack.pop() {
        visits += 1;
        ensure!(visits <= 1 << 16, "The 3MF places too many objects.");
        let o = scene
            .objects
            .get(key)
            .with_context(|| format!("The 3MF refers to a missing object {}.", key.1))?;
        ensure!(
            depth < budget.limits.depth || o.components.is_empty(),
            "The 3MF nests components too deeply."
        );
        for (child, part) in o.components.iter().rev() {
            ensure!(stack.len() < 1 << 16, "The 3MF places too many objects.");
            stack.push((child, compose(&m, part), depth + 1));
        }
        if o.triangles.is_empty() {
            continue;
        }
        budget.part(&bodies)?;
        budget.triangles(o.triangles.len())?;
        budget.points(o.vertices.len())?;
        let mut soup = Soup::default();
        let ids = o
            .vertices
            .iter()
            .map(|&p| soup.vertex(p))
            .collect::<Result<Vec<_>>>()?;
        for t in &o.triangles {
            soup.triangle(t.map(|i| ids[i]), 0);
        }
        if soup.triangles.is_empty() {
            continue;
        }
        let name = if o.name.is_empty() {
            format!("object {}", key.1)
        } else {
            o.name.clone()
        };
        let mut body = soup.body(name, &m, vec![surface()])?;
        let property = o
            .property
            .and_then(|(group, index)| scene.groups.get(&(key.0.clone(), group))?.get(index));
        if let Some((material, color)) = property {
            body.material = material.clone();
            body.color = *color;
        }
        bodies.push(body);
    }
    Ok(bodies)
}
