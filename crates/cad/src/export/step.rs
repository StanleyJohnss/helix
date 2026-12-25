//! STEP AP214 with an assembly tree. `meshbrep` writes each part's solid;
//! this renumbers those files into one and places the parts under a root
//! product. A part without usable exact surfaces is written with planar
//! faces from its mesh.
use super::{Item, check, triangles};
use crate::mesh::{Mesh, V, cross, dot, norm, sub, unit};
use anyhow::{Context, Result, ensure};
use meshbrep::{
    Brep, Coedge, Curve, Edge, Face, Frame, Loop, Shell, StepOptions, Surface, TaggedMesh,
};
use std::{collections::HashMap, fmt::Write as _};

/// How much of a part's surface in the file is exact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fidelity {
    Exact,
    /// Exact surfaces beside faceted regions.
    Mixed,
    /// Planar faces only, from the mesh.
    Faceted,
}

pub struct Step {
    pub bytes: Vec<u8>,
    /// Each part's id and fidelity, in the order given.
    pub parts: Vec<(String, Fidelity)>,
}

const SCHEMA: &str = "AUTOMOTIVE_DESIGN { 1 0 10303 214 1 1 1 1 }";

/// `name` is the assembly's product name.
pub fn step(items: &[Item], name: &str) -> Result<Step> {
    check(items)?;
    let mut w = Writer::default();
    let app = w.add("APPLICATION_CONTEXT('automotive design')");
    w.add(format_args!(
        "APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,#{app})"
    ));
    let product_context = w.add(format_args!("PRODUCT_CONTEXT('',#{app},'mechanical')"));
    let name = quote(name);
    let product = w.add(format_args!(
        "PRODUCT({name},{name},'',(#{product_context}))"
    ));
    let formation = w.add(format_args!(
        "PRODUCT_DEFINITION_FORMATION('','',#{product})"
    ));
    let definition_context = w.add(format_args!(
        "PRODUCT_DEFINITION_CONTEXT('part definition',#{app},'design')"
    ));
    let root = w.add(format_args!(
        "PRODUCT_DEFINITION('design','',#{formation},#{definition_context})"
    ));
    let root_shape = w.add(format_args!("PRODUCT_DEFINITION_SHAPE('','',#{root})"));
    let length = w.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
    let angle = w.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
    let solid_angle = w.add("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())");
    let accuracy = w.add(format_args!(
        "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-07),#{length},'distance_accuracy_value','')"
    ));
    let context = w.add(format_args!(
        "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{accuracy}))GLOBAL_UNIT_ASSIGNED_CONTEXT((#{length},#{angle},#{solid_angle}))REPRESENTATION_CONTEXT('Context3D','3D'))"
    ));
    let origin = w.placement([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    let places: Vec<usize> = items
        .iter()
        .map(|item| {
            let m = item.pose.0;
            let column = |j: usize| [m[0][j], m[1][j], m[2][j]];
            w.placement(column(3), column(2), column(0))
        })
        .collect();
    let axes: String = places.iter().map(|p| format!(",#{p}")).collect();
    let assembly = w.add(format_args!(
        "SHAPE_REPRESENTATION('',(#{origin}{axes}),#{context})"
    ));
    w.add(format_args!(
        "SHAPE_DEFINITION_REPRESENTATION(#{root_shape},#{assembly})"
    ));
    let mut parts = vec![];
    for (item, place) in items.iter().zip(places) {
        let (brep, fidelity) = solid(item)?;
        parts.push((item.id.to_owned(), fidelity));
        let part = w.part(item, &brep)?;
        let usage = w.add(format_args!(
            "NEXT_ASSEMBLY_USAGE_OCCURRENCE({},{},'',#{root},#{},$)",
            quote(item.id),
            quote(item.name),
            part.definition
        ));
        let shape = w.add(format_args!("PRODUCT_DEFINITION_SHAPE('','',#{usage})"));
        let transform = w.add(format_args!(
            "ITEM_DEFINED_TRANSFORMATION('','',#{},#{place})",
            part.origin
        ));
        let relation = w.add(format_args!(
            "(REPRESENTATION_RELATIONSHIP('','',#{},#{assembly})REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#{transform})SHAPE_REPRESENTATION_RELATIONSHIP())",
            part.representation
        ));
        w.add(format_args!(
            "CONTEXT_DEPENDENT_SHAPE_REPRESENTATION(#{relation},#{shape})"
        ));
        w.paint(item.material.color, &part);
    }
    let text = format!(
        "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME({name},'1970-01-01T00:00:00',(''),(''),'helix-cad','helix-cad','');\nFILE_SCHEMA(('{SCHEMA}'));\nENDSEC;\nDATA;\n{}ENDSEC;\nEND-ISO-10303-21;\n",
        w.data
    );
    Ok(Step {
        bytes: text.into_bytes(),
        parts,
    })
}

#[derive(Default)]
struct Writer {
    data: String,
    count: usize,
}

/// The entities of one part that the assembly refers to.
struct Part {
    definition: usize,
    representation: usize,
    origin: usize,
    context: usize,
    solids: Vec<usize>,
}

impl Writer {
    fn add(&mut self, entity: impl std::fmt::Display) -> usize {
        self.count += 1;
        let _ = writeln!(self.data, "#{}={entity};", self.count);
        self.count
    }

    fn triple(&mut self, kind: &str, v: V) -> usize {
        let [x, y, z] = v.map(real);
        self.add(format_args!("{kind}('',({x},{y},{z}))"))
    }

    fn placement(&mut self, origin: V, z: V, x: V) -> usize {
        let o = self.triple("CARTESIAN_POINT", origin);
        let z = self.triple("DIRECTION", z);
        let x = self.triple("DIRECTION", x);
        self.add(format_args!("AXIS2_PLACEMENT_3D('',#{o},#{z},#{x})"))
    }

    /// Appends `meshbrep`'s file for one part, renumbered after what is here.
    fn part(&mut self, item: &Item, brep: &Brep) -> Result<Part> {
        let options = StepOptions {
            product_name: plain(item.name),
            ..StepOptions::default()
        };
        let file = meshbrep::write_step(brep, &options);
        let data = file
            .split_once("\nDATA;\n")
            .and_then(|(_, rest)| rest.split_once("ENDSEC;"))
            .context("The STEP writer's output has no data section.")?
            .0;
        let base = self.count;
        let mut part = Part {
            definition: 0,
            representation: 0,
            origin: 0,
            context: 0,
            solids: vec![],
        };
        for line in data.lines() {
            let (id, body) = line
                .strip_prefix('#')
                .and_then(|l| l.strip_suffix(';'))
                .and_then(|l| l.split_once('='))
                .context("The STEP writer's output has an unreadable line.")?;
            let id = base + id.parse::<usize>()?;
            self.count = self.count.max(id);
            let (mut body, refs) = renumber(body, base);
            if body.starts_with("PRODUCT(") {
                let context = refs.last().context("A product without a context.")?;
                body = format!(
                    "PRODUCT({},{},{},(#{context}))",
                    quote(item.id),
                    quote(item.name),
                    quote(&item.material.name)
                );
            } else if body.starts_with("PRODUCT_DEFINITION('design'") {
                part.definition = id;
            } else if body.starts_with("ADVANCED_BREP_SHAPE_REPRESENTATION(") {
                part.representation = id;
                if let [.., origin, context] = refs[..] {
                    (part.origin, part.context) = (origin, context);
                }
            } else if body.starts_with("MANIFOLD_SOLID_BREP(")
                || body.starts_with("BREP_WITH_VOIDS(")
            {
                part.solids.push(id);
            }
            let _ = writeln!(self.data, "#{id}={body};");
        }
        ensure!(
            part.definition > 0 && part.origin > 0 && !part.solids.is_empty(),
            "Part \"{}\" has no solid to write.",
            item.id
        );
        Ok(part)
    }

    fn paint(&mut self, color: V, part: &Part) {
        let [r, g, b] = color.map(|c| real(c.clamp(0.0, 1.0)));
        let colour = self.add(format_args!("COLOUR_RGB('',{r},{g},{b})"));
        let fill = self.add(format_args!("FILL_AREA_STYLE_COLOUR('',#{colour})"));
        let area = self.add(format_args!("FILL_AREA_STYLE('',(#{fill}))"));
        let surface = self.add(format_args!("SURFACE_STYLE_FILL_AREA(#{area})"));
        let side = self.add(format_args!("SURFACE_SIDE_STYLE('',(#{surface}))"));
        let usage = self.add(format_args!("SURFACE_STYLE_USAGE(.BOTH.,#{side})"));
        let style = self.add(format_args!("PRESENTATION_STYLE_ASSIGNMENT((#{usage}))"));
        let styled: Vec<String> = part
            .solids
            .iter()
            .map(|solid| {
                let id = self.add(format_args!("STYLED_ITEM('',(#{style}),#{solid})"));
                format!("#{id}")
            })
            .collect();
        self.add(format_args!(
            "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',({}),#{})",
            styled.join(","),
            part.context
        ));
    }
}

/// Adds `base` to every `#n` outside strings; also returns the new numbers.
fn renumber(body: &str, base: usize) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(body.len() + 16);
    let mut refs = vec![];
    let mut quoted = false;
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == '\'' {
            quoted = !quoted;
        } else if c == '#' && !quoted {
            let mut n = 0;
            while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
                n = n * 10 + d as usize;
                chars.next();
            }
            refs.push(base + n);
            let _ = write!(out, "{}", base + n);
        }
    }
    (out, refs)
}

fn plain(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// A Part 21 string: quotes and backslashes doubled, the rest of Unicode as
/// UTF-16 hex.
fn quote(s: &str) -> String {
    let mut out = String::from("'");
    for c in plain(s).chars() {
        match c {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            ' '..='~' => out.push(c),
            _ => {
                out.push_str("\\X2\\");
                for unit in c.encode_utf16(&mut [0; 2]) {
                    let _ = write!(out, "{unit:04X}");
                }
                out.push_str("\\X0\\");
            }
        }
    }
    out.push('\'');
    out
}

/// A Part 21 real always has a point.
fn real(x: f64) -> String {
    if x == 0.0 {
        return "0.".into();
    }
    let text = format!("{x:E}");
    let (mantissa, exponent) = text.split_once('E').unwrap_or((&text, "0"));
    let point = if mantissa.contains('.') { "" } else { "." };
    format!("{mantissa}{point}E{exponent}")
}

/// Whether the B-rep can be written. The validator indexes without looking,
/// so the indices are checked first.
fn sound(b: &Brep) -> bool {
    let within = |i: u32, len: usize| (i as usize) < len;
    !b.shells.is_empty()
        && b.shells
            .iter()
            .all(|s| s.faces.iter().all(|&f| within(f, b.faces.len())))
        && b.faces
            .iter()
            .flat_map(|f| &f.loops)
            .all(|l| l.coedges.iter().all(|c| within(c.edge, b.edges.len())))
        && b.edges
            .iter()
            .all(|e| within(e.start, b.vertices.len()) && within(e.end, b.vertices.len()))
        && meshbrep::validate(b, 1e-6).is_valid()
}

/// The part's exact solid, or one with a plane for each flat region of its
/// mesh.
fn solid(item: &Item) -> Result<(Brep, Fidelity)> {
    if let Some(brep) = item.brep.as_ref().filter(|b| sound(b)) {
        let faceted = brep.faces.iter().filter(|f| f.faceted).count();
        let fidelity = match faceted {
            0 => Fidelity::Exact,
            n if n == brep.faces.len() => Fidelity::Faceted,
            _ => Fidelity::Mixed,
        };
        return Ok((brep.clone(), fidelity));
    }
    let tagged = TaggedMesh {
        positions: item.mesh.positions.clone(),
        triangles: triangles(item.mesh).map(|t| t.1).collect(),
        triangle_surface: vec![0; triangles(item.mesh).count()],
        surfaces: vec![Surface::Faceted],
    };
    let brep = match meshbrep::reconstruct(&tagged, &meshbrep::Options::default()) {
        Ok(brep) if sound(&brep) => brep,
        // Merging flat regions failed: one face for each triangle.
        _ => by_triangle(item.mesh)
            .with_context(|| format!("Part \"{}\" cannot be written as a STEP solid.", item.id))?,
    };
    Ok((brep, Fidelity::Faceted))
}

fn by_triangle(mesh: &Mesh) -> Result<Brep> {
    let mut brep = Brep {
        vertices: mesh.positions.clone(),
        ..Brep::default()
    };
    let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
    // How often each edge runs each way.
    let mut uses: Vec<[u32; 2]> = vec![];
    let mut parent: Vec<usize> = vec![];
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut first: Vec<usize> = vec![];
    let mut volumes = vec![];
    for (_, corners) in triangles(mesh) {
        let p = corners.map(|i| mesh.positions[i as usize]);
        let normal = unit(cross(sub(p[1], p[0]), sub(p[2], p[0])));
        ensure!(norm(normal) > 0.5, "The mesh has a triangle without area.");
        let face = brep.faces.len();
        parent.push(face);
        let mut coedges = vec![];
        for k in 0..3 {
            let (a, b) = (corners[k], corners[(k + 1) % 3]);
            let key = (a.min(b), a.max(b));
            let edge = *edges.entry(key).or_insert_with(|| {
                let (start, end) = (p[k], p[(k + 1) % 3]);
                let along = sub(end, start);
                brep.edges.push(Edge {
                    start: a,
                    end: b,
                    curve: Curve::Line {
                        origin: start,
                        direction: unit(along),
                    },
                    range: [0.0, norm(along)],
                    seam: false,
                });
                uses.push([0, 0]);
                first.push(face);
                brep.edges.len() as u32 - 1
            });
            let forward = brep.edges[edge as usize].start == a;
            uses[edge as usize][usize::from(forward)] += 1;
            let other = root(&mut parent, first[edge as usize]);
            let own = root(&mut parent, face);
            parent[own] = other;
            coedges.push(Coedge {
                edge,
                forward,
                pcurve: None,
            });
        }
        volumes.push(dot(p[0], cross(p[1], p[2])) / 6.0);
        brep.faces.push(Face {
            surface: Surface::Plane {
                origin: p[0],
                normal,
            },
            frame: Frame {
                origin: p[0],
                z: normal,
                x: unit(sub(p[1], p[0])),
            },
            ref_radius: 0.0,
            same_sense: true,
            loops: vec![Loop {
                coedges,
                outer: true,
            }],
            faceted: true,
        });
    }
    ensure!(
        uses.iter().all(|u| *u == [1, 1]),
        "The mesh is not closed: STEP solids need every edge shared by two triangles."
    );
    let mut shells: std::collections::BTreeMap<usize, (Vec<u32>, f64)> = Default::default();
    for (face, volume) in volumes.into_iter().enumerate() {
        let shell = shells.entry(root(&mut parent, face)).or_default();
        shell.0.push(face as u32);
        shell.1 += volume;
    }
    brep.shells = shells
        .into_values()
        .map(|(faces, volume)| Shell {
            faces,
            void: volume < 0.0,
        })
        .collect();
    Ok(brep)
}
