//! Meshes from other programs' files, in millimetres, Z up. Files are not
//! trusted: size, triangles, parts and nesting are bounded. A mesh may be
//! open; [`Mesh::open_edges`] tells.
mod gltf;
mod obj;
mod step;
mod stl;
mod threemf;

use crate::{
    eval::Built,
    mesh::{Bounds, Face, Mesh, Pose, V, add, cross, dot, mul, norm, sub, unit},
    model::{Model, Part, materials},
};
use anyhow::{Result, bail, ensure};
use meshbrep::Surface;
use std::collections::{HashMap, HashSet};

/// One part as the file has it.
#[derive(Clone, Debug)]
pub struct Body {
    pub name: String,
    /// In part coordinates.
    pub mesh: Mesh,
    /// Part to assembly, when the file places it rigidly; scaling, shear and
    /// mirroring are applied to the mesh instead.
    pub pose: Pose,
    /// sRGB, 0 to 1.
    pub color: Option<V>,
    pub material: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Stl,
    ThreeMf,
    Obj,
    /// GLB or glTF JSON.
    Gltf,
    Step,
}

impl Format {
    /// By the file name's extension.
    pub fn of(name: &str) -> Option<Self> {
        let extension = name.rsplit_once('.')?.1.to_ascii_lowercase();
        Some(match extension.as_str() {
            "stl" => Self::Stl,
            "3mf" => Self::ThreeMf,
            "obj" => Self::Obj,
            "glb" | "gltf" => Self::Gltf,
            "step" | "stp" => Self::Step,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Bytes of the file.
    pub input: usize,
    /// Bytes a compressed file may unpack to.
    pub unpacked: usize,
    pub triangles: usize,
    pub parts: usize,
    /// Parts inside parts.
    pub depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            input: 256 << 20,
            unpacked: 512 << 20,
            triangles: 4_000_000,
            parts: 4096,
            depth: 32,
        }
    }
}

/// The bodies as a model to look at, measure and export. They have no
/// parameters, and what they are made of is a guess.
pub fn model(title: &str, bodies: Vec<Body>) -> (Model, Vec<Built>) {
    let plastic = &materials()["pla"];
    let whole = |of: &[Body]| {
        Bounds::of(of.iter().flat_map(|b| {
            let bounds = b.mesh.bounds();
            [bounds.min, bounds.max].map(|p| b.pose.point(p))
        }))
        .unwrap_or_default()
    };
    let middle = whole(&bodies).center();
    let mut ids = HashSet::new();
    let (parts, built) = (bodies.into_iter().enumerate())
        .map(|(i, body)| {
            let id = slug(&body.name, i, &mut ids);
            let mut material = plastic.clone();
            if let Some(color) = body.color {
                material.color = color;
            }
            if let Some(name) = body.material {
                material.name = name;
            }
            let center = body.pose.point(body.mesh.bounds().center());
            let part = Part {
                name: if body.name.trim().is_empty() {
                    format!("Part {}", i + 1)
                } else {
                    body.name
                },
                id,
                material,
                pose: body.pose,
                explode: sub(center, middle),
                infill: 1.0,
                fixed: false,
                bought: false,
                shape: i.into(),
            };
            let built = Built {
                body: None,
                mesh: body.mesh,
            };
            (part, built)
        })
        .unzip();
    let model = Model {
        title: title.to_owned(),
        description: String::new(),
        tolerance: 0.02,
        params: vec![],
        parts,
        joints: vec![],
        stress: vec![],
        motion: Default::default(),
        scope: Default::default(),
    };
    (model, built)
}

/// An id that a link can hold: letters, digits, `-` and `_`.
fn slug(name: &str, index: usize, taken: &mut HashSet<String>) -> String {
    let plain: String = (name.chars().take(60))
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let mut id = plain.trim_matches('-').to_lowercase();
    if id.is_empty() || taken.contains(&id) {
        id = format!("{id}-{}", index + 1);
        id = id.trim_start_matches('-').to_owned();
    }
    while !taken.insert(id.clone()) {
        id.push_str("-x");
    }
    id
}

pub fn import(bytes: &[u8], format: Format) -> Result<Vec<Body>> {
    import_with(bytes, format, &Limits::default())
}

pub fn import_with(bytes: &[u8], format: Format, limits: &Limits) -> Result<Vec<Body>> {
    ensure!(
        bytes.len() <= limits.input,
        "The file is over {} MB.",
        limits.input >> 20
    );
    // The polygon filler recurses once per point of a degenerate outline, far
    // past an ordinary thread's stack.
    let bodies = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(32 << 20)
            .spawn_scoped(scope, || read(bytes, format, limits))?
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })?;
    ensure!(!bodies.is_empty(), "The file has no triangles.");
    Ok(bodies)
}

fn read(bytes: &[u8], format: Format, limits: &Limits) -> Result<Vec<Body>> {
    let mut budget = Budget {
        limits: *limits,
        triangles: 0,
        points: 0,
        work: 0,
    };
    match format {
        Format::Stl => stl::read(bytes, &mut budget),
        Format::ThreeMf => threemf::read(bytes, &mut budget),
        Format::Obj => obj::read(bytes, &mut budget),
        Format::Gltf => gltf::read(bytes, &mut budget),
        Format::Step => step::read(bytes, &mut budget),
    }
}

/// What one file has used of its limits.
struct Budget {
    limits: Limits,
    triangles: usize,
    points: usize,
    work: u64,
}

/// The sum of the squares of the polygons' sizes, which is what filling them
/// can cost.
const WORK: u64 = 200_000_000;

impl Budget {
    /// Before a polygon of `corners` is triangulated.
    fn polygon(&mut self, corners: usize) -> Result<()> {
        self.work = self.work.saturating_add((corners as u64).pow(2));
        ensure!(
            self.work <= WORK,
            "The file has polygons that are too large."
        );
        Ok(())
    }

    fn triangles(&mut self, n: usize) -> Result<()> {
        self.triangles = self.triangles.saturating_add(n);
        ensure!(
            self.triangles <= self.limits.triangles,
            "The file has over {} triangles.",
            self.limits.triangles
        );
        Ok(())
    }

    fn points(&mut self, n: usize) -> Result<()> {
        self.points = self.points.saturating_add(n);
        ensure!(
            self.points / 3 <= self.limits.triangles,
            "The file has too many points."
        );
        Ok(())
    }

    fn part(&self, bodies: &[Body]) -> Result<()> {
        ensure!(
            bodies.len() < self.limits.parts,
            "The file has over {} parts.",
            self.limits.parts
        );
        Ok(())
    }
}

fn point(p: V) -> Result<V> {
    if !p.iter().all(|x| x.abs() <= 1e9) {
        bail!("The file has a coordinate that is not a usable number.");
    }
    // One zero, so that equal points have equal bits.
    Ok(p.map(|x| x + 0.0))
}

/// Triangles being gathered into a mesh; equal points become one vertex.
#[derive(Default)]
struct Soup {
    positions: Vec<V>,
    known: HashMap<[u64; 3], u32>,
    triangles: Vec<[u32; 3]>,
    face: Vec<u32>,
}

impl Soup {
    fn vertex(&mut self, p: V) -> Result<u32> {
        let p = point(p)?;
        Ok(*self.known.entry(p.map(f64::to_bits)).or_insert_with(|| {
            self.positions.push(p);
            self.positions.len() as u32 - 1
        }))
    }

    /// A triangle whose corners coincide has no edges to lose.
    fn triangle(&mut self, [a, b, c]: [u32; 3], face: u32) {
        if a != b && b != c && a != c {
            self.triangles.push([a, b, c]);
            self.face.push(face);
        }
    }

    /// The mesh, scaled, sheared or mirrored as `m` needs, and the rigid
    /// rest of `m` as its pose. `faces` names what `face` indexes.
    fn body(
        mut self,
        name: String,
        m: &[[f64; 4]; 3],
        faces: Vec<(String, Surface)>,
    ) -> Result<Body> {
        let columns: [V; 4] = [0, 1, 2, 3].map(|j| [m[0][j], m[1][j], m[2][j]]);
        let [x, y, z, t] = columns;
        let scale = [norm(x), norm(y), norm(z)];
        let determinant = dot(x, cross(y, z));
        let square = |a: V, b: V| dot(a, b).abs() <= 1e-6 * norm(a) * norm(b);
        let rigid = determinant > 0.0
            && scale.iter().all(|s| *s > 1e-12)
            && square(x, y)
            && square(y, z)
            && square(x, z);
        let pose = if rigid {
            for p in &mut self.positions {
                *p = point([0, 1, 2].map(|i| p[i] * scale[i]))?;
            }
            // Exactly orthonormal, whatever precision the file had.
            let a = unit(x);
            let b = unit(sub(y, mul(a, dot(a, y))));
            let c = cross(a, b);
            let t = point(t)?;
            Pose([0, 1, 2].map(|i| [a[i], b[i], c[i], t[i]]))
        } else {
            for p in &mut self.positions {
                *p = point(add(add(mul(x, p[0]), mul(y, p[1])), add(mul(z, p[2]), t)))?;
            }
            if determinant < 0.0 {
                for t in &mut self.triangles {
                    t.swap(1, 2);
                }
            }
            Pose::IDENTITY
        };
        let mut mesh = Mesh {
            positions: self.positions,
            triangles: self.triangles,
            face: self.face,
            faces: faces
                .into_iter()
                .map(|(label, surface)| Face {
                    label,
                    surface,
                    area: 0.0,
                    center: [0.0; 3],
                    normal: [0.0; 3],
                })
                .collect(),
        };
        measure(&mut mesh);
        Ok(Body {
            name,
            mesh,
            pose,
            color: None,
            material: None,
        })
    }
}

fn measure(mesh: &mut Mesh) {
    for t in 0..mesh.triangles.len() {
        let span = mesh.span(t);
        let [a, b, c] = mesh.corners(t);
        let area = norm(span) / 2.0;
        let face = &mut mesh.faces[mesh.face[t] as usize];
        face.area += area;
        face.center = add(face.center, mul(add(add(a, b), c), area / 3.0));
        face.normal = add(face.normal, mul(span, 0.5));
    }
    for face in &mut mesh.faces {
        if face.area > 0.0 {
            face.center = mul(face.center, 1.0 / face.area);
            face.normal = mul(face.normal, 1.0 / face.area);
        }
    }
}

const IDENTITY: [[f64; 4]; 3] = Pose::IDENTITY.0;

/// The single unnamed surface of a format without faces.
fn surface() -> (String, Surface) {
    ("surface".into(), Surface::Faceted)
}
