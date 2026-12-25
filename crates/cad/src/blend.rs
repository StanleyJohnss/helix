//! Fillets and chamfers on the edges of any solid. The solid's exact faces
//! and edges are found first; `meshbrep` then makes one tool per edge that is
//! cut away or filled in.
use crate::{
    fields::{Fields, Scope},
    mesh::{Mesh, V, add, cross, dot, mul, norm, sub, unit},
    sketch,
    solid::{Body, Builder, normal_at},
};
use anyhow::{Context, Result, bail, ensure};
use meshbrep::{
    Brep, Curve, Options, Surface,
    blend::{self, BlendEdge, BlendError, BlendFace, BlendSpec, Corner, End, Path, Profile},
};
use serde_json::Value;

/// Edges one operation may round.
const EDGES: usize = 400;

pub enum Select {
    All,
    Convex,
    Concave,
    /// Straight edges along this direction.
    Along(V),
    /// Edges in the highest (1) or lowest (-1) plane.
    Level(f64),
    Face(String),
    Between(String, String),
    Box([V; 2]),
    Near(V),
}

impl Select {
    pub fn parse(value: &Value, path: &str, scope: &Scope) -> Result<Vec<Self>> {
        if let Some(list) = value.as_array() {
            let mut out = vec![];
            for (i, v) in list.iter().enumerate() {
                out.extend(Self::parse(v, &format!("{path}[{i}]"), scope)?);
            }
            ensure!(!out.is_empty(), "{path}: name at least one edge.");
            return Ok(out);
        }
        if let Some(word) = value.as_str() {
            return Ok(vec![match word {
                "all" => Self::All,
                "convex" => Self::Convex,
                "concave" => Self::Concave,
                "vertical" => Self::Along([0.0, 0.0, 1.0]),
                "top" => Self::Level(1.0),
                "bottom" => Self::Level(-1.0),
                "x" => Self::Along([1.0, 0.0, 0.0]),
                "y" => Self::Along([0.0, 1.0, 0.0]),
                "z" => Self::Along([0.0, 0.0, 1.0]),
                _ => bail!(
                    "{path}: unknown edges \"{word}\". Use all, convex, concave, vertical, top, \
                     bottom, x, y, z, {{\"face\": label}}, {{\"between\": [label, label]}}, \
                     {{\"box\": [corner, corner]}} or {{\"near\": [x, y, z]}}."
                ),
            }]);
        }
        let f = Fields::new(value, path, scope)?;
        let mut out = vec![];
        if let Some(face) = f.try_text("face")? {
            out.push(Self::Face(face.into()));
        }
        if let Some(pair) = f.get("between") {
            let names: Vec<_> = pair
                .as_array()
                .map(|l| l.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let [a, b] = names[..] else {
                bail!("{path}.between: expected two face labels.");
            };
            out.push(Self::Between(a.into(), b.into()));
        }
        if let Some(corners) = f.get("box") {
            let list = corners
                .as_array()
                .filter(|l| l.len() == 2)
                .with_context(|| format!("{path}.box: expected two corners."))?;
            let a = scope.numbers::<3>(&list[0], path)?;
            let b = scope.numbers::<3>(&list[1], path)?;
            out.push(Self::Box([
                [0, 1, 2].map(|i| a[i].min(b[i]) - 1e-6),
                [0, 1, 2].map(|i| a[i].max(b[i]) + 1e-6),
            ]));
        }
        if let Some(p) = f.try_vec::<3>("near")? {
            out.push(Self::Near(p));
        }
        f.finish()?;
        ensure!(out.len() == 1, "{path}: name edges in one way.");
        Ok(out)
    }
}

/// `hook` and `hook.top` both name `hook.top~2`.
pub fn names(label: &str, pattern: &str) -> bool {
    label.strip_prefix(pattern).is_some_and(|rest| {
        rest.is_empty()
            || rest.starts_with('.')
            || (rest.starts_with('~') && !pattern.contains('~'))
    })
}

struct Edge {
    index: usize,
    faces: [usize; 2],
    convex: bool,
    /// The faces meet without a corner between them.
    smooth: bool,
    ends: [u32; 2],
    /// Unit directions pointing out of the edge at its start and its end.
    out: [V; 2],
    points: Vec<V>,
}

/// Points along the curve, both ends included.
fn sample(brep: &Brep, i: usize, n: usize) -> Vec<V> {
    let e = &brep.edges[i];
    let [a, b] = e.range;
    (0..=n)
        .map(|k| at(&e.curve, a + (b - a) * k as f64 / n as f64))
        .collect()
}

fn at(curve: &Curve, t: f64) -> V {
    let conic = |center: &V, normal: &V, x: &V, a: f64, b: f64| {
        let y = cross(*normal, *x);
        add(*center, add(mul(*x, a * t.cos()), mul(y, b * t.sin())))
    };
    match curve {
        Curve::Line { origin, direction } => add(*origin, mul(*direction, t)),
        Curve::Circle {
            center,
            normal,
            x_axis,
            radius,
        } => conic(center, normal, x_axis, *radius, *radius),
        Curve::Ellipse {
            center,
            normal,
            x_axis,
            major,
            minor,
        } => conic(center, normal, x_axis, *major, *minor),
        Curve::BSpline(s) => de_boor(s.degree as usize, &s.knots, &s.control, t),
    }
}

fn de_boor(degree: usize, knots: &[f64], points: &[V], t: f64) -> V {
    let last = points.len() - 1;
    let span = knots
        .partition_point(|k| *k <= t)
        .saturating_sub(1)
        .clamp(degree, last);
    let mut d: Vec<V> = (0..=degree).map(|j| points[span - degree + j]).collect();
    for r in 1..=degree {
        for j in (r..=degree).rev() {
            let (low, high) = (knots[j + span - degree], knots[j + 1 + span - r]);
            let a = if high > low {
                (t - low) / (high - low)
            } else {
                0.0
            };
            d[j] = add(mul(d[j - 1], 1.0 - a), mul(d[j], a));
        }
    }
    d[degree]
}

fn edges(brep: &Brep) -> Vec<Edge> {
    let mut uses: Vec<Vec<(usize, bool)>> = vec![vec![]; brep.edges.len()];
    for (f, face) in brep.faces.iter().enumerate() {
        for c in face.loops.iter().flat_map(|l| &l.coedges) {
            uses[c.edge as usize].push((f, c.forward));
        }
    }
    let normal = |f: usize, p: V| {
        let face = &brep.faces[f];
        normal_at(&face.surface, p).map(|n| {
            // A cone's own normal points away from its axis, as do the others.
            if face.same_sense { n } else { mul(n, -1.0) }
        })
    };
    uses.iter()
        .enumerate()
        .filter_map(|(index, used)| {
            let &[(a, forward), (b, _)] = &used[..] else {
                return None;
            };
            let e = &brep.edges[index];
            if e.seam || a == b || brep.faces[a].faceted || brep.faces[b].faceted {
                return None;
            }
            let points = sample(brep, index, 24);
            let along = |i: usize, j: usize| unit(sub(points[j], points[i]));
            let run = along(12, 13);
            let run = if forward { run } else { mul(run, -1.0) };
            let (n, m) = (normal(a, points[12])?, normal(b, points[12])?);
            // Into the first face, square to the edge.
            let into = cross(n, run);
            let bend = dot(into, m);
            Some(Edge {
                index,
                faces: [a, b],
                convex: bend < 0.0,
                smooth: dot(n, m) > 0.99999,
                ends: [e.start, e.end],
                out: {
                    // The curve's own direction: a chord is off by degrees.
                    let [a, b] = e.range;
                    let h = (b - a) * 1e-5;
                    let step = |from: f64, to: f64| unit(sub(at(&e.curve, to), at(&e.curve, from)));
                    [step(a + h, a), step(b - h, b)]
                },
                points,
            })
        })
        .collect()
}

fn chosen(
    edge: &Edge,
    select: &Select,
    brep: &Brep,
    labels: &[&str],
    b: &crate::mesh::Bounds,
) -> bool {
    let inside = |test: &dyn Fn(V) -> bool| edge.points.iter().all(|p| test(*p));
    match select {
        Select::All => true,
        Select::Convex => edge.convex,
        Select::Concave => !edge.convex,
        Select::Along(d) => {
            matches!(brep.edges[edge.index].curve, Curve::Line { .. })
                && dot(edge.out[0], *d).abs() > 1.0 - 1e-9
        }
        Select::Level(s) => {
            let z = if *s > 0.0 { b.max[2] } else { b.min[2] };
            inside(&|p| (p[2] - z).abs() < 1e-5)
        }
        Select::Face(name) => edge.faces.iter().any(|&f| names(labels[f], name)),
        Select::Between(x, y) => {
            let [f, g] = edge.faces.map(|f| labels[f]);
            (names(f, x) && names(g, y)) || (names(f, y) && names(g, x))
        }
        Select::Box([low, high]) => inside(&|p| (0..3).all(|i| p[i] >= low[i] && p[i] <= high[i])),
        Select::Near(_) => false,
    }
}

/// The face as a blend sees it, if it can: beside a straight edge a cylinder
/// must run along it, beside a circle everything must share its axis.
fn beside(brep: &Brep, f: usize, axis: Option<(V, V)>, line: Option<V>) -> Option<BlendFace> {
    let face = &brep.faces[f];
    let convex = face.same_sense;
    let on_axis = |p: V| {
        axis.is_none_or(|(c, a)| {
            let d = sub(p, c);
            norm(sub(d, mul(a, dot(d, a)))) < 1e-6
        })
    };
    let parallel = |d: V| {
        let to = axis.map(|(_, a)| a).or(line);
        to.is_none_or(|a| dot(a, d).abs() > 1.0 - 1e-9)
    };
    Some(match &face.surface {
        Surface::Plane { origin, normal } => {
            if axis.is_some() && !parallel(*normal) {
                return None;
            }
            BlendFace::Plane {
                origin: *origin,
                normal: if convex { *normal } else { mul(*normal, -1.0) },
            }
        }
        Surface::Cylinder {
            origin,
            axis: a,
            radius,
        } if parallel(*a) && on_axis(*origin) => BlendFace::Cylinder {
            origin: *origin,
            axis: *a,
            radius: *radius,
            convex,
        },
        Surface::Cone {
            apex,
            axis: a,
            slope,
        } if line.is_none() && parallel(*a) && on_axis(*apex) => BlendFace::Cone {
            apex: *apex,
            axis: *a,
            slope: *slope,
            convex,
        },
        Surface::Sphere { center, radius } if line.is_none() && on_axis(*center) => {
            BlendFace::Sphere {
                center: *center,
                radius: *radius,
                convex,
            }
        }
        Surface::Torus {
            center,
            axis: a,
            major_radius,
            minor_radius,
        } if line.is_none() && parallel(*a) && on_axis(*center) => BlendFace::Torus {
            center: *center,
            axis: *a,
            major_radius: *major_radius,
            minor_radius: *minor_radius,
            convex,
        },
        _ => return None,
    })
}

pub struct Blend<'a> {
    pub name: &'a str,
    pub size: f64,
    pub chamfer: bool,
    pub select: &'a [Select],
    /// Only outer (true) or only inner edges, and none is fine.
    pub only: Option<bool>,
}

fn show(p: V) -> String {
    let [x, y, z] = p.map(|v| (v * 100.0).round() / 100.0 + 0.0);
    format!("[{x}, {y}, {z}]")
}

pub fn apply(body: &Body, how: &Blend, tolerance: f64) -> Result<Body> {
    let word = if how.chamfer { "chamfer" } else { "fillet" };
    if body.is_empty() {
        return Ok(body.clone());
    }
    let mesh = body.mesh()?;
    let brep = meshbrep::reconstruct(&body.exact()?, &Options::default())
        .map_err(|e| anyhow::anyhow!("The edges for the {word} could not be found: {e}."))?;
    let labels: Vec<&str> = brep
        .report
        .face_triangles
        .iter()
        .map(|t| {
            t.first().map_or("", |&t| {
                mesh.faces[mesh.face[t as usize] as usize].label.as_str()
            })
        })
        .collect();
    let all = edges(&brep);
    let bounds = mesh.bounds();
    let mut picked: Vec<bool> = all
        .iter()
        .map(|e| {
            !e.smooth
                && how.only.is_none_or(|convex| convex == e.convex)
                && how
                    .select
                    .iter()
                    .any(|s| chosen(e, s, &brep, &labels, &bounds))
        })
        .collect();
    for s in how.select {
        if let Select::Near(p) = s {
            let away = |e: &Edge| {
                e.points
                    .windows(2)
                    .map(|w| off_segment(*p, w[0], w[1]))
                    .fold(f64::MAX, f64::min)
            };
            if let Some(i) = (0..all.len())
                .filter(|&i| !all[i].smooth && how.only.is_none_or(|c| c == all[i].convex))
                .min_by(|&i, &j| away(&all[i]).total_cmp(&away(&all[j])))
            {
                picked[i] = true;
            }
        }
    }
    // An edge that runs on smoothly is rounded to its end.
    let mut open: Vec<usize> = (0..all.len()).filter(|&i| picked[i]).collect();
    while let Some(i) = open.pop() {
        for (k, vertex) in all[i].ends.iter().enumerate() {
            for (j, other) in all.iter().enumerate() {
                if picked[j] || other.smooth || other.convex != all[i].convex {
                    continue;
                }
                for (m, v) in other.ends.iter().enumerate() {
                    if v == vertex && dot(all[i].out[k], other.out[m]) < -0.99999 && !picked[j] {
                        picked[j] = true;
                        open.push(j);
                    }
                }
            }
        }
    }
    let list: Vec<&Edge> = all
        .iter()
        .zip(&picked)
        .filter(|(_, p)| **p)
        .map(|(e, _)| e)
        .collect();
    if list.is_empty() && how.only.is_some() {
        return Ok(body.clone());
    }
    ensure!(
        !list.is_empty(),
        "No edges match for the {word}. The shape has {} edges. Faces: {}.",
        all.iter().filter(|e| !e.smooth).count(),
        some(&mesh)
    );
    ensure!(
        list.len() <= EDGES,
        "The {word} would change {} edges at once. The most is {EDGES}.",
        list.len()
    );
    let spec = plan(&brep, &all, &list, how)?;
    fits(&spec, &list, &mesh, &brep, word)?;
    let n = |sweep: f64| {
        let turn = sketch::segments(how.size, tolerance) as f64;
        ((sweep / std::f64::consts::TAU * turn).ceil() as u32).max(2)
    };
    let tools = blend::tools(&spec, &n).map_err(|e| refuse(e, &list, how, word))?;
    let (mut cut, mut fill) = (vec![], vec![]);
    for tool in tools {
        let mut b = Builder {
            positions: tool.mesh.positions,
            ..Builder::default()
        };
        let tags: Vec<u32> = tool
            .mesh
            .surfaces
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                let side = if tool.blend.contains(&(i as u32)) {
                    "side"
                } else {
                    "end"
                };
                b.tag(&format!("{}.{side}", how.name), s)
            })
            .collect();
        for (t, s) in tool.mesh.triangles.iter().zip(tool.mesh.triangle_surface) {
            b.triangle(t[0], t[1], t[2], tags[s as usize]);
        }
        let made = b.build()?;
        if tool.add {
            fill.push(made)
        } else {
            cut.push(made)
        }
    }
    let mut out = body.clone();
    if !fill.is_empty() {
        fill.push(out);
        out = Body::union(&fill)?;
    }
    if !cut.is_empty() {
        out = out.difference(&Body::union(&cut)?)?;
    }
    Ok(out)
}

fn some(mesh: &Mesh) -> String {
    let mut l: Vec<_> = mesh.faces.iter().map(|f| f.label.as_str()).collect();
    l.sort_unstable();
    let more = l.len() > 30;
    l.truncate(30);
    l.join(", ") + if more { ", …" } else { "" }
}

fn refuse(e: BlendError, list: &[&Edge], how: &Blend, word: &str) -> anyhow::Error {
    let place = |i: usize| list.get(i).map_or(String::new(), |e| show(e.points[12]));
    match e {
        BlendError::TooLarge(i) => anyhow::anyhow!(
            "A {word} of {} does not fit the edge near {}.",
            how.size,
            place(i)
        ),
        BlendError::TooShort(i) => anyhow::anyhow!(
            "The edge near {} is too short for a {word} of {}.",
            place(i),
            how.size
        ),
        BlendError::Invalid(s) => anyhow::anyhow!("The {word} could not be made: {s}."),
    }
}

fn plan(brep: &Brep, all: &[Edge], list: &[&Edge], how: &Blend) -> Result<BlendSpec> {
    let mut out = vec![];
    let mut corners: Vec<(u32, Corner)> = vec![];
    // The faces that meet at each vertex.
    let mut around: std::collections::BTreeMap<u32, Vec<usize>> = Default::default();
    for (f, face) in brep.faces.iter().enumerate() {
        for c in face.loops.iter().flat_map(|l| &l.coedges) {
            let e = &brep.edges[c.edge as usize];
            for v in [e.start, e.end] {
                let l = around.entry(v).or_default();
                if !l.contains(&f) {
                    l.push(f);
                }
            }
        }
    }
    let plane = |f: usize| match &brep.faces[f].surface {
        Surface::Plane { origin, normal } => {
            let s = if brep.faces[f].same_sense { 1.0 } else { -1.0 };
            Some((*origin, mul(*normal, s)))
        }
        _ => None,
    };
    let at_vertex = |v: u32| -> Vec<(usize, usize)> {
        list.iter()
            .enumerate()
            .flat_map(|(i, e)| {
                (0..2)
                    .filter(move |&k| e.ends[k] == v && e.ends[0] != e.ends[1])
                    .map(move |k| (i, k))
            })
            .collect()
    };
    for (i, e) in list.iter().enumerate() {
        let curve = &brep.edges[e.index].curve;
        let closed = e.ends[0] == e.ends[1];
        let (path, faces) = match curve {
            Curve::Line { direction, .. } => (
                Path::Line,
                e.faces.map(|f| beside(brep, f, None, Some(*direction))),
            ),
            Curve::Circle {
                center,
                normal,
                radius,
                ..
            } => {
                let [a, b] = brep.edges[e.index].range;
                (
                    Path::Arc {
                        center: *center,
                        axis: *normal,
                        radius: *radius,
                        sweep: if closed { std::f64::consts::TAU } else { b - a },
                        sections: vec![],
                    },
                    e.faces
                        .map(|f| beside(brep, f, Some((*center, *normal)), None)),
                )
            }
            _ => (Path::Line, [None, None]),
        };
        let (path, faces) = match faces {
            [Some(a), Some(b)] => (path, [a, b]),
            _ => {
                let any = e.faces.map(|f| beside(brep, f, None, None));
                let [Some(a), Some(b)] = any else {
                    bail!(
                        "The edge near {} lies on a surface that cannot be rounded.",
                        show(e.points[12])
                    );
                };
                (
                    Path::Curve {
                        points: e.points.clone(),
                        facets: Default::default(),
                    },
                    [a, b],
                )
            }
        };
        let curved = matches!(path, Path::Curve { .. });
        let mut ends = [End::Open { face: None }, End::Open { face: None }];
        for k in 0..2 {
            if closed {
                continue;
            }
            let (vertex, d) = (e.ends[k], e.out[k]);
            let p = brep.vertices[vertex as usize];
            let across = End::Plane {
                origin: p,
                normal: d,
            };
            let mates: Vec<_> = at_vertex(vertex)
                .into_iter()
                .filter(|&(j, _)| j != i)
                .collect();
            if let Some(&(j, m)) = mates
                .iter()
                .find(|&&(j, m)| dot(d, list[j].out[m]) < -0.99999)
            {
                ends[k] = if curved
                    || !matches!(
                        brep.edges[list[j].index].curve,
                        Curve::Line { .. } | Curve::Circle { .. }
                    ) {
                    across
                } else {
                    End::Chain { with: (j, m) }
                };
                continue;
            }
            let third: Vec<usize> = around[&vertex]
                .iter()
                .copied()
                .filter(|f| !e.faces.contains(f))
                .collect();
            let wall = match third[..] {
                [f] => plane(f),
                _ => None,
            };
            let alone = |open: bool| match wall {
                // Cut material may stand over the end; filled may not.
                Some((origin, n)) if dot(n, d) > 1e-6 && open => End::Open {
                    face: Some((origin, n)),
                },
                Some((origin, n)) if dot(n, d).abs() > 1e-6 => End::Plane {
                    origin,
                    normal: if dot(n, d) > 0.0 { n } else { mul(n, -1.0) },
                },
                _ if open => End::Open { face: None },
                _ => across.clone(),
            };
            let same = mates.iter().all(|&(j, _)| list[j].convex == e.convex);
            ensure!(
                same || mates.is_empty(),
                "Inner and outer edges meet at {}. Round them in two steps.",
                show(p)
            );
            ends[k] = match mates[..] {
                [] => alone(e.convex),
                _ if how.chamfer && e.convex => alone(true),
                [(j, m)] => {
                    let n = unit(sub(d, list[j].out[m]));
                    End::Mitre {
                        origin: p,
                        normal: n,
                        with: (j, m),
                    }
                }
                [a, b]
                    if !how.chamfer
                        && around[&vertex].len() == 3
                        && around[&vertex].iter().all(|&f| plane(f).is_some()) =>
                {
                    let known = corners.iter().position(|(v, _)| *v == vertex);
                    End::Corner(known.unwrap_or_else(|| {
                        corners.push((
                            vertex,
                            Corner {
                                vertex: p,
                                edges: [(i, k), a, b],
                            },
                        ));
                        corners.len() - 1
                    }))
                }
                _ => bail!(
                    "The edges that meet at {} cannot be rounded together. Leave one out.",
                    show(p)
                ),
            };
        }
        let [from, to] = e.ends.map(|v| brep.vertices[v as usize]);
        out.push(BlendEdge {
            from,
            to: if closed { from } else { to },
            faces,
            face_ids: e.faces.map(|f| f as u32),
            convex: e.convex,
            ends,
            path,
            margin: None,
        });
    }
    let _ = all;
    Ok(BlendSpec {
        profile: if how.chamfer {
            Profile::Chamfer
        } else {
            Profile::Fillet
        },
        size: how.size,
        edges: out,
        corners: corners.into_iter().map(|(_, c)| c).collect(),
    })
}

fn off_segment(p: V, a: V, b: V) -> f64 {
    let d = sub(b, a);
    let t = (dot(sub(p, a), d) / dot(d, d).max(1e-300)).clamp(0.0, 1.0);
    norm(sub(p, add(a, mul(d, t))))
}

fn off_triangle(p: V, [a, b, c]: [V; 3]) -> f64 {
    let n = unit(cross(sub(b, a), sub(c, a)));
    let height = dot(sub(p, a), n);
    let q = sub(p, mul(n, height));
    let inside = [(a, b), (b, c), (c, a)]
        .iter()
        .all(|&(u, v)| dot(cross(sub(v, u), sub(q, u)), n) >= 0.0);
    if inside && n != [0.0; 3] {
        return height.abs();
    }
    off_segment(p, a, b)
        .min(off_segment(p, b, c))
        .min(off_segment(p, c, a))
}

/// The blend must end on the faces beside the edge, and not reach into the
/// blend of an edge across the same face.
fn fits(spec: &BlendSpec, list: &[&Edge], mesh: &Mesh, brep: &Brep, word: &str) -> Result<()> {
    let size = spec.size;
    let mut reach = vec![];
    for (i, e) in list.iter().enumerate() {
        if matches!(spec.edges[i].path, Path::Curve { .. }) {
            blend::check(&BlendSpec {
                edges: vec![BlendEdge {
                    ends: [End::Open { face: None }, End::Open { face: None }],
                    ..spec.edges[i].clone()
                }],
                corners: vec![],
                ..spec.clone()
            })
            .map_err(|err| match err {
                BlendError::TooLarge(_) | BlendError::TooShort(_) => anyhow::anyhow!(
                    "A {word} of {size} does not fit the edge near {}.",
                    show(e.points[12])
                ),
                BlendError::Invalid(s) => anyhow::anyhow!("The {word} could not be made: {s}."),
            })?;
            reach.push(None);
            continue;
        }
        let section = blend::section(spec, i).map_err(|_| {
            anyhow::anyhow!(
                "A {word} of {size} does not fit the edge near {}.",
                show(e.points[12])
            )
        })?;
        reach.push(Some(section));
    }
    for (i, e) in list.iter().enumerate() {
        let Some(section) = &reach[i] else { continue };
        for (side, &f) in e.faces.iter().enumerate() {
            // The contact in the middle of the edge.
            let start = section.tangents[side];
            let p = match &spec.edges[i].path {
                Path::Arc {
                    center,
                    axis,
                    sweep,
                    ..
                } => {
                    crate::mesh::Pose::about(*center, *axis, sweep.to_degrees() / 2.0).point(start)
                }
                _ => add(start, sub(e.points[12], e.points[0])),
            };
            let slack = 0.02 * size + mesh_error(&brep.faces[f].surface, brep, f);
            let near = brep.report.face_triangles[f]
                .iter()
                .map(|&t| off_triangle(p, mesh.corners(t as usize)))
                .fold(f64::MAX, f64::min);
            ensure!(
                near <= slack,
                "A {word} of {size} is larger than the face beside the edge near {}.",
                show(e.points[12])
            );
            for (j, other) in list.iter().enumerate() {
                let (Some(there), Some(k)) = (&reach[j], other.faces.iter().position(|&g| g == f))
                else {
                    continue;
                };
                if i == j || other.ends.iter().any(|v| e.ends.contains(v)) {
                    continue;
                }
                let away = other
                    .points
                    .windows(2)
                    .map(|w| off_segment(p, w[0], w[1]))
                    .fold(f64::MAX, f64::min);
                ensure!(
                    away >= there.widths[k] - slack,
                    "A {word} of {size} is too large: the edges near {} and {} share a face that is \
                     too narrow.",
                    show(e.points[12]),
                    show(other.points[12])
                );
            }
        }
    }
    Ok(())
}

/// How far a face's triangles may lie from its surface.
fn mesh_error(surface: &Surface, _: &Brep, _: usize) -> f64 {
    match surface {
        Surface::Plane { .. } => 1e-6,
        _ => 0.1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        mesh::Pose,
        shapes::{self, Extrude},
        sketch::{Sketch, Step},
    };
    use std::f64::consts::PI;

    const T: f64 = 0.02;

    fn run(body: &Body, size: f64, chamfer: bool, select: Value) -> Result<Body> {
        let select = Select::parse(&select, "edges", &Scope::default())?;
        apply(
            body,
            &Blend {
                name: "blend",
                size,
                chamfer,
                select: &select,
                only: None,
            },
            T,
        )
    }

    fn exact(body: &Body) -> f64 {
        let mesh = body.mesh().unwrap();
        assert_eq!((mesh.open_edges(), mesh.pieces().1), (0, 1));
        let brep = meshbrep::reconstruct(&body.exact().unwrap(), &Default::default()).unwrap();
        assert!(meshbrep::validate(&brep, 1e-6).is_valid());
        meshbrep::measure(&brep).unwrap().volume
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-5 * b.abs().max(1.0), "{a} is not {b}");
    }

    #[test]
    fn rounds_a_whole_box() {
        let b = shapes::cuboid("box", [30.0, 20.0, 10.0]).unwrap();
        let r = 2.0;
        let core = [26.0, 16.0, 6.0];
        let expected = core[0] * core[1] * core[2]
            + 2.0 * r * (core[0] * core[1] + core[1] * core[2] + core[2] * core[0])
            + PI * r * r * (core[0] + core[1] + core[2])
            + 4.0 / 3.0 * PI * r * r * r;
        close(exact(&run(&b, r, false, "all".into()).unwrap()), expected);
        let one = run(&b, r, false, "vertical".into()).unwrap();
        close(exact(&one), 6000.0 - (4.0 - PI) * 4.0 * 10.0);
        let turned = b.placed(&Pose::turn([20.0, 30.0, 40.0])).unwrap();
        close(
            exact(&run(&turned, r, false, "all".into()).unwrap()),
            expected,
        );
    }

    #[test]
    fn chamfers_and_rounds_the_top() {
        let b = shapes::cuboid("box", [30.0, 20.0, 10.0]).unwrap();
        // A frustum on top: Simpson's rule is exact for it.
        let chamfered = 600.0 * 9.0 + (600.0 + 4.0 * 29.0 * 19.0 + 28.0 * 18.0) / 6.0;
        close(exact(&run(&b, 1.0, true, "top".into()).unwrap()), chamfered);
        // Level z below the rim the outline is inset by 1 - sqrt(1 - z²).
        let rounded = run(&b, 1.0, false, "top".into()).unwrap();
        let q = 1.0 - PI / 4.0;
        let squares = 5.0 / 3.0 - PI / 2.0;
        close(exact(&rounded), 6000.0 - 100.0 * q + 4.0 * squares);
        let rod = shapes::frustum("rod", 10.0, 5.0, 5.0, T).unwrap();
        close(
            exact(&run(&rod, 1.0, true, "top".into()).unwrap()),
            PI * (225.0 + (25.0 + 20.0 + 16.0) / 3.0),
        );
        assert!(exact(&run(&rod, 2.0, false, "all".into()).unwrap()) < 250.0 * PI);
    }

    #[test]
    fn follows_round_outlines_and_inner_corners() {
        let plate = Sketch::rect([40.0, 20.0], 4.0, T).unwrap();
        let how = Extrude {
            height: 6.0,
            draft: 0.0,
            twist: 0.0,
        };
        let body = shapes::extrude("plate", &plate, &how, T).unwrap();
        // One rim edge brings the whole smooth outline.
        let one = run(&body, 1.0, false, serde_json::json!({"near": [0, -10, 6]})).unwrap();
        let all = run(&body, 1.0, false, "top".into()).unwrap();
        close(exact(&one), exact(&all));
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
        let l = shapes::extrude("l", &l, &how, T).unwrap();
        close(
            exact(&run(&l, 3.0, false, "concave".into()).unwrap()),
            3000.0 + (1.0 - PI / 4.0) * 9.0 * 6.0,
        );
        // A post on a plate, rounded at its foot.
        let post = shapes::frustum("post", 20.0, 4.0, 4.0, T).unwrap();
        let both = Body::union(&[body, post]).unwrap();
        let foot = run(
            &both,
            2.0,
            false,
            serde_json::json!({"between": ["post.side", "plate.top"]}),
        )
        .unwrap();
        assert!(exact(&foot) > exact(&both) + 10.0);
    }

    #[test]
    fn rounds_where_two_tubes_meet() {
        let main = shapes::frustum("main", 60.0, 10.0, 10.0, T).unwrap();
        let branch = shapes::frustum("branch", 30.0, 5.0, 5.0, T)
            .unwrap()
            .placed(&Pose::shift([0.0, 0.0, 30.0]).after(&Pose::turn([0.0, 90.0, 0.0])))
            .unwrap();
        let tee = Body::union(&[main, branch]).unwrap();
        let out = run(
            &tee,
            1.5,
            false,
            serde_json::json!({"between": ["main.side", "branch.side"]}),
        )
        .unwrap();
        let mesh = out.mesh().unwrap();
        assert_eq!(mesh.open_edges(), 0);
        assert!(mesh.solid().volume > tee.volume() + 5.0);
    }

    #[test]
    fn refuses_what_does_not_fit() {
        let b = shapes::cuboid("box", [30.0, 20.0, 10.0]).unwrap();
        for (size, select) in [
            (5.5, "vertical"),
            (25.0, "vertical"),
            (11.0, "top"),
            (6.0, "all"),
        ] {
            if size == 5.5 {
                assert!(run(&b, size, false, select.into()).is_ok());
            } else {
                let e = run(&b, size, false, select.into()).err();
                assert!(e.is_some(), "{size} {select}");
            }
        }
        let e = run(&b, 1.0, false, serde_json::json!({"face": "lid"}));
        assert!(format!("{:#}", e.err().unwrap()).contains("box.top"));
    }
}
