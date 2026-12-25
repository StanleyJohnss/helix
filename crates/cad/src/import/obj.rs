//! Wavefront OBJ. It has no units (millimetres here) and keeps colours in a
//! second file, so only geometry and names are read. `o` starts a part, `g`
//! names a face of it.
use super::{Body, Budget, IDENTITY, Soup, point};
use crate::mesh::{V, cross, sub, unit};
use anyhow::{Context, Result, bail, ensure};
use manifold_rust::{linalg::Vec2, polygon};
use meshbrep::Surface;
use std::collections::HashMap;

/// Corners of one polygon.
const CORNERS: usize = 4096;

#[derive(Default)]
struct Part {
    name: String,
    soup: Soup,
    faces: Vec<(String, Surface)>,
    known: HashMap<String, u32>,
    material: Option<String>,
}

pub(super) fn read(bytes: &[u8], budget: &mut Budget) -> Result<Vec<Body>> {
    let text = std::str::from_utf8(bytes).context("This OBJ file is not text.")?;
    let mut points: Vec<V> = vec![];
    let mut bodies = vec![];
    let mut part = Part {
        name: "mesh".into(),
        ..Part::default()
    };
    let mut group = String::from("surface");
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let label = || rest.trim().chars().take(200).collect::<String>();
        match word {
            "v" => {
                let mut numbers = rest.split_whitespace().map(str::parse::<f64>);
                let mut next = || numbers.next().context("A vertex is missing a number.");
                budget.points(1)?;
                points.push(point([next()??, next()??, next()??])?);
            }
            "o" => {
                let next = Part {
                    name: label(),
                    ..Part::default()
                };
                finish(std::mem::replace(&mut part, next), &mut bodies, budget)?;
            }
            "g" => group = label(),
            "usemtl" => {
                part.material.get_or_insert_with(label);
            }
            "f" => {
                let mut corners = vec![];
                for word in rest.split_whitespace() {
                    let index = word.split('/').next().unwrap_or(word);
                    let index: i64 = index
                        .parse()
                        .with_context(|| format!("Line {}: not a face.", number + 1))?;
                    // Negative indices count back from the last vertex.
                    let at = if index < 0 {
                        points.len() as i64 + index
                    } else {
                        index - 1
                    };
                    let p = usize::try_from(at)
                        .ok()
                        .and_then(|at| points.get(at))
                        .with_context(|| {
                            format!("Line {}: there is no vertex {index}.", number + 1)
                        })?;
                    corners.push(*p);
                    ensure!(
                        corners.len() <= CORNERS,
                        "A face has over {CORNERS} corners."
                    );
                }
                if corners.len() < 3 {
                    bail!("Line {}: a face needs three corners.", number + 1);
                }
                budget.triangles(corners.len() - 2)?;
                budget.points(corners.len())?;
                if corners.len() > 4 {
                    budget.polygon(corners.len())?;
                }
                let face = *part.known.entry(group.clone()).or_insert_with(|| {
                    part.faces.push((group.clone(), Surface::Faceted));
                    part.faces.len() as u32 - 1
                });
                let ids = corners
                    .iter()
                    .map(|&p| part.soup.vertex(p))
                    .collect::<Result<Vec<_>>>()?;
                for [a, b, c] in split(&corners) {
                    part.soup.triangle([ids[a], ids[b], ids[c]], face);
                }
            }
            _ => {}
        }
    }
    finish(part, &mut bodies, budget)?;
    Ok(bodies)
}

fn finish(part: Part, bodies: &mut Vec<Body>, budget: &Budget) -> Result<()> {
    if part.soup.triangles.is_empty() {
        return Ok(());
    }
    budget.part(bodies)?;
    let mut body = part.soup.body(part.name, &IDENTITY, part.faces)?;
    body.material = part.material;
    bodies.push(body);
    Ok(())
}

/// A polygon, which may be concave, as triangles with its orientation.
fn split(corners: &[V]) -> Vec<[usize; 3]> {
    let n = corners.len();
    if n == 3 {
        return vec![[0, 1, 2]];
    }
    // Newell's normal, then the axes of the plane across it.
    let mut normal = [0.0; 3];
    for i in 0..n {
        let (a, b) = (
            sub(corners[i], corners[0]),
            sub(corners[(i + 1) % n], corners[0]),
        );
        normal = crate::mesh::add(normal, cross(a, b));
    }
    let normal = unit(normal);
    let other = if normal[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let u = unit(cross(other, normal));
    let v = cross(normal, u);
    let flat = corners
        .iter()
        .map(|&p| {
            let p = sub(p, corners[0]);
            Vec2 {
                x: crate::mesh::dot(p, u),
                y: crate::mesh::dot(p, v),
            }
        })
        .collect();
    polygon::triangulate(&vec![flat], -1.0, true)
        .into_iter()
        .map(|t| [t.x as usize, t.y as usize, t.z as usize])
        .filter(|t| t.iter().all(|&i| i < n))
        .collect()
}
