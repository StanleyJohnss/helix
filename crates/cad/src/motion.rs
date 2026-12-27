//! The assembly as rigid bodies: gravity, a table, joints, motors, gears,
//! pushes and a hand that drags a part.
//!
//! Lengths are millimetres, masses kilograms, times seconds. A force of one
//! newton is therefore 1000 kg·mm/s². Every body starts at the identity: its
//! coordinates are those of the assembly at the start.
use crate::{
    analyze,
    mesh::{Bounds, Mesh, Pose, V, add, cross, dot, mul, norm, sub, unit},
    model::{Joint, JointKind, Model, Part, Push},
};
use anyhow::{Context, Result, bail, ensure};
use manifold_rust::{
    manifold::Manifold,
    types::{Error, MeshGL64},
};
use rapier3d_f64::{
    dynamics::MultibodyDofCoupling,
    parry::shape::{SharedShape, TriMeshFlags},
    prelude::*,
};
use rayon::prelude::*;
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Mutex,
};

const NEWTON: f64 = 1000.0;
/// One tick of the engine. It splits the forces of each into 8 smaller ones.
const TICK: f64 = 1.0 / 120.0;
const FRICTION: f64 = 0.5;
/// Parts of one mechanism that overlap by more than this at rest, in mm, pass
/// through each other: the design has no clearance there.
const OVERLAP: f64 = 0.05;
/// How far a touching surface may be from the true one, mm.
const COARSE: f64 = 0.05;
/// A contact between the two sides of a joint counts when at least this share
/// of its direction can move the joint. A slide keeps the smaller share, so
/// that a slim taper stops in its seat.
const CARRIED: f64 = 0.3;
const TAPER: f64 = 0.05;
/// Extra rounds of the solver for joints that carry each other. With one round
/// a motor under a second joint does not get up to its speed. The heavier the
/// upper part is than the lower one, the more rounds it takes.
const ROUNDS: usize = 255;
/// How much smaller a joined part is for its contacts, mm: along its motion,
/// and across it, where the joint leads it anyway. Faces that coincide have
/// contacts in every direction, and those along the motion would block it.
const SLACK: f64 = 0.01;
const PLAY: f64 = 0.05;
/// Joined parts that press this far into each other, mm, for this many ticks
/// are named in the notes.
const DEEP: f64 = 0.5;
const LONG: u32 = 60;

/// Parts that move as one.
struct Body {
    mass: f64,
    center: V,
    /// About the center, kg·mm².
    inertia: [[f64; 3]; 3],
    fixed: bool,
}

struct Link {
    /// Index into the model's joints.
    joint: usize,
    kind: JointKind,
    parent: usize,
    child: usize,
    frame: rapier3d_f64::math::Pose,
    limits: Option<[f64; 2]>,
    /// Radians or millimetres per second.
    speed: Option<f64>,
    /// N·mm or N.
    friction: f64,
    /// Closes a loop of joints.
    closing: bool,
}

impl Link {
    /// The way a point goes when the joint moves, in assembly coordinates at
    /// the start.
    fn way(&self, at: Vector) -> Vector {
        let along = self.frame.rotation * Vector::X;
        if self.kind == JointKind::Revolute {
            along.cross(at - self.frame.translation)
        } else {
            along
        }
    }

    fn joins(&self, a: usize, b: usize) -> bool {
        (self.parent, self.child) == (a, b) || (self.parent, self.child) == (b, a)
    }
}

struct Gear {
    /// Indices into `links`.
    leader: usize,
    follower: usize,
    ratio: f64,
}

/// Everything that a reset needs.
struct Plan {
    gravity: V,
    /// Height of the table.
    ground: Option<f64>,
    bodies: Vec<Body>,
    /// For each part its body, its pose at the start and what others touch.
    parts: Vec<(usize, Pose, Vec<SharedShape>)>,
    links: Vec<Link>,
    gears: Vec<Gear>,
    /// Pairs of parts that do not touch each other, the lower number first.
    apart: HashSet<(usize, usize)>,
    /// Pairs of parts that overlap around their hinge at the start, with the
    /// distance from its axis within which they do not touch.
    around: HashMap<(usize, usize), f64>,
    pushes: Vec<Push>,
    names: Vec<String>,
    values: Vec<f64>,
    size: f64,
    /// The strongest motor, and the strongest pull of the hand, N.
    strength: f64,
}

struct Hand {
    body: RigidBodyHandle,
    joint: ImpulseJointHandle,
}

pub struct World {
    plan: Plan,
    world: PhysicsWorld,
    bodies: Vec<RigidBodyHandle>,
    hand: Option<Hand>,
    /// Pushes that act during the next tick.
    waiting: Vec<Push>,
    ticks: u64,
    owed: f64,
    /// For how many ticks a joined pair has been deep in each other.
    deep: BTreeMap<(usize, usize), u32>,
    /// What the simulation had to assume.
    pub notes: Vec<String>,
}

struct Touch<'a> {
    plan: &'a Plan,
    /// Joined pairs that are deep in each other.
    deep: Mutex<HashSet<(usize, usize)>>,
}

impl PhysicsHooks for Touch<'_> {
    fn filter_contact_pair(&self, pair: &PairFilterContext) -> Option<SolverFlags> {
        let part = |c: ColliderHandle| pair.colliders[c].user_data as usize;
        let (a, b) = (part(pair.collider1), part(pair.collider2));
        (!self.plan.apart.contains(&(a.min(b), a.max(b))))
            .then_some(SolverFlags::COMPUTE_RIGID_IMPULSES)
    }

    /// Drops the contacts that a joint already carries, such as a pin in its
    /// bore: they cannot turn the joint, and with an arm near zero the engine
    /// answers them with huge impulses.
    fn modify_solver_contacts(&self, pair: &mut ContactModificationContext) {
        let part = |c: ColliderHandle| pair.colliders[c].user_data as usize;
        let (x, y) = (part(pair.collider1), part(pair.collider2));
        let body = |part: usize| self.plan.parts.get(part).map(|p| p.0);
        let (Some(a), Some(b)) = (body(x), body(y)) else {
            return;
        };
        let parts = (x.min(y), x.max(y));
        let near = self.plan.around.get(&parts).copied().unwrap_or(0.0);
        let Some(link) = self.plan.links.iter().find(|l| l.joins(a, b)) else {
            return;
        };
        let parent = if link.parent == a {
            pair.rigid_body1
        } else {
            pair.rigid_body2
        };
        let Some(parent) = parent.and_then(|h| pair.bodies.get(h)) else {
            return;
        };
        let frame = *parent.position() * link.frame;
        let along = frame.rotation * Vector::X;
        if let ModifiableContacts::Rigid(m) = &mut pair.contacts {
            let normal = *m.normal;
            let faces = [
                face(pair.colliders, pair.collider1, m.manifold.subshape1),
                face(pair.colliders, pair.collider2, m.manifold.subshape2),
            ];
            // A face that slides along itself stops nothing in front of it.
            // The engine tilts the contacts next to an inner edge, so that
            // their direction alone does not tell.
            let slides = |way: Vector| {
                let [Some(x), Some(y)] = faces else {
                    return false;
                };
                [(x, y), (y, x)].iter().any(|(own, other)| {
                    let n = (own[1] - own[0]).cross(own[2] - own[0]).normalize_or_zero();
                    n.dot(way).abs() < 0.02 * way.length()
                        && other.iter().all(|&p| n.dot(p - own[0]) > -SLACK)
                })
            };
            let share = if link.kind == JointKind::Revolute {
                CARRIED
            } else {
                TAPER
            };
            m.solver_contacts.retain(|c| {
                let moves = if link.kind == JointKind::Revolute {
                    along.cross(c.anchor1 - frame.translation)
                } else {
                    along
                };
                moves.dot(normal).abs() > share * moves.length()
                    && (near == 0.0 || moves.length() > near)
                    && !slides(moves)
            });
            if m.solver_contacts.iter().any(|c| c.dist < -DEEP)
                && let Ok(mut deep) = self.deep.lock()
            {
                deep.insert(parts);
            }
        }
    }
}

/// The corners of a triangle of a collider, where it is now.
fn face(colliders: &ColliderSet, handle: ColliderHandle, triangle: u32) -> Option<[Vector; 3]> {
    let collider = &colliders[handle];
    let mesh = collider.shape().as_trimesh()?;
    let at = |&i: &u32| collider.position() * mesh.vertices()[i as usize];
    let [a, b, c] = mesh.indices().get(triangle as usize)?;
    Some([at(a), at(b), at(c)])
}

fn vector(v: V) -> Vector {
    Vector::from(v)
}

fn degrees(kind: JointKind) -> f64 {
    if kind == JointKind::Revolute {
        1f64.to_radians()
    } else {
        1.0
    }
}

fn axis(kind: JointKind) -> JointAxis {
    if kind == JointKind::Revolute {
        JointAxis::AngX
    } else {
        JointAxis::LinX
    }
}

/// What touches, in assembly coordinates at the start: a convex body for a
/// block, triangles for every other shape.
fn pieces(mesh: &Mesh, pose: &Pose, link: Option<&Link>) -> Vec<SharedShape> {
    let points: Vec<Vector> = mesh
        .positions
        .iter()
        .map(|&p| vector(pose.point(p)))
        .collect();
    let (piece, count) = mesh.pieces();
    let mut lists = vec![vec![]; count];
    for (t, p) in mesh.triangles.iter().zip(piece) {
        lists[p as usize].push(*t);
    }
    // The wall of a hollow inside is a piece of its own; only the outside
    // counts, and a hull of it is right.
    lists
        .into_par_iter()
        .flat_map_iter(|triangles| {
            let mut own = Mesh {
                triangles,
                ..Mesh::default()
            };
            let mut id = std::collections::HashMap::new();
            let mut list = vec![];
            for t in &mut own.triangles {
                *t = t.map(|i| {
                    *id.entry(i).or_insert_with(|| {
                        own.positions.push(mesh.positions[i as usize]);
                        list.push(points[i as usize]);
                        list.len() as u32 - 1
                    })
                });
            }
            touching(&own, &list, link)
        })
        .collect()
}

fn touching(mesh: &Mesh, points: &[Vector], link: Option<&Link>) -> Vec<SharedShape> {
    let volume = mesh.solid().volume;
    if volume <= 0.0 {
        return vec![];
    }
    let full = |h: &SharedShape| h.mass_properties(1.0).mass();
    // The engine takes the first 4 corners of a flat face of a convex body,
    // so a round one would stand on a sliver of its base. A split into convex
    // pieces has the same fault, is not exact and took 100 times longer.
    let simple = |h: &SharedShape| {
        h.as_convex_polyhedron()
            .is_some_and(|h| h.faces().iter().all(|f| f.num_vertices_or_edges <= 4))
    };
    if let Some(hull) = SharedShape::convex_hull(points)
        && volume > 0.9999 * full(&hull)
        && simple(&hull)
    {
        let small = link.map(|l| slimmer(points, &mesh.triangles, l));
        let small = small.and_then(|p| SharedShape::convex_hull(&p));
        return vec![small.unwrap_or(hull)];
    }
    let (mut points, triangles) = coarse(points, &mesh.triangles);
    if let Some(link) = link {
        points = slimmer(&points, &triangles, link);
    }
    SharedShape::trimesh_with_flags(points, triangles, TriMeshFlags::FIX_INTERNAL_EDGES)
        .into_iter()
        .collect()
}

/// The surface moved inwards by `SLACK`, and by `PLAY` across the motion.
fn slimmer(points: &[Vector], triangles: &[[u32; 3]], link: &Link) -> Vec<Vector> {
    // Each corner goes where all of its faces have moved by the same distance.
    let mut sums = vec![([[0.0; 3]; 3], [0.0; 3]); points.len()];
    for t in triangles {
        let [a, b, c] = t.map(|i| points[i as usize]);
        let n = unit((b - a).cross(c - a).into());
        for i in t {
            let (square, side) = &mut sums[*i as usize];
            for (row, n_row) in square.iter_mut().zip(n) {
                *row = add(*row, mul(n, n_row));
            }
            *side = sub(*side, n);
        }
    }
    let step = |((mut a, b), &p): (([V; 3], V), &Vector)| {
        for (i, row) in a.iter_mut().enumerate() {
            row[i] += 1e-6;
        }
        let rows = [cross(a[1], a[2]), cross(a[2], a[0]), cross(a[0], a[1])];
        let by = mul(rows.map(|r| dot(r, b)), 1.0 / dot(a[0], rows[0]));
        // The tip of a needle would go far.
        let by = Vector::from(mul(by, (3.0 / norm(by).max(1e-9)).min(1.0)));
        let way = link.way(p).normalize_or_zero();
        p + by * SLACK + (by - way * way.dot(by)) * PLAY
    };
    sums.into_iter().zip(points).map(step).collect()
}

fn solid(points: impl Iterator<Item = V>, triangles: &[[u32; 3]]) -> Manifold {
    Manifold::from_mesh_gl64(&MeshGL64 {
        num_prop: 3,
        vert_properties: points.flatten().collect(),
        tri_verts: triangles.iter().flatten().map(|&i| u64::from(i)).collect(),
        ..MeshGL64::default()
    })
}

/// Fewer triangles: contact between two round parts costs the product of
/// their numbers.
fn coarse(points: &[Vector], triangles: &[[u32; 3]]) -> (Vec<Vector>, Vec<[u32; 3]>) {
    let out = solid(points.iter().map(|p| p.to_array()), triangles).simplify(COARSE);
    if out.is_empty() || out.status() != Error::NoError {
        return (points.to_vec(), triangles.to_vec());
    }
    let gl = out.get_mesh_gl64(-1);
    let positions = gl
        .vert_properties
        .chunks_exact((gl.num_prop as usize).max(3));
    (
        positions.map(|c| Vector::new(c[0], c[1], c[2])).collect(),
        gl.tri_verts
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| t.map(|i| i as u32))
            .collect(),
    )
}

/// The corners of the volume that two parts share, when it is thicker than a
/// loose tolerance.
fn overlap(a: (&Mesh, &Pose), b: (&Mesh, &Pose)) -> Option<Vec<V>> {
    let [x, y] = [a, b].map(|(mesh, pose)| {
        solid(
            mesh.positions.iter().map(|&p| pose.point(p)),
            &mesh.triangles,
        )
    });
    let both = x.intersection(&y);
    if both.status() != Error::NoError || both.volume() <= OVERLAP * both.surface_area() / 2.0 {
        return None;
    }
    let gl = both.get_mesh_gl64(-1);
    let corners = gl
        .vert_properties
        .chunks_exact((gl.num_prop as usize).max(3));
    Some(corners.map(|c| [c[0], c[1], c[2]]).collect())
}

fn check(model: &Model, meshes: &[Mesh]) -> Result<()> {
    ensure!(
        meshes.len() == model.parts.len(),
        "The simulation needs one shape for each part."
    );
    for (part, mesh) in model.parts.iter().zip(meshes) {
        ensure!(
            mesh.positions.iter().flatten().all(|v| v.is_finite()),
            "Part \"{}\" has points without a finite position.",
            part.id
        );
        ensure!(
            part.fixed || mesh.solid().volume > 1e-9,
            "Part \"{}\" has no volume, so it has no weight to simulate.",
            part.id
        );
    }
    Ok(())
}

/// Mass in kg, center and inertia of a part at a pose.
fn weigh(part: &Part, mesh: &Mesh, pose: &Pose) -> Body {
    let solid = mesh.solid();
    // The skin of a print is solid. Its weight counts as spread evenly.
    let mass = analyze::mass(part, solid.volume, mesh.area()) / 1000.0;
    let density = if solid.volume > 0.0 {
        mass / solid.volume
    } else {
        0.0
    };
    let mut inertia = [[0.0; 3]; 3];
    let r = &pose.0;
    for (i, row) in inertia.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            for a in 0..3 {
                for b in 0..3 {
                    *v += density * r[i][a] * solid.inertia[a][b] * r[j][b];
                }
            }
        }
    }
    Body {
        mass: density * solid.volume,
        center: pose.point(solid.center),
        inertia,
        fixed: false,
    }
}

fn joined(a: &Body, b: &Body) -> Body {
    let mass = a.mass + b.mass;
    let center = mul(
        add(mul(a.center, a.mass), mul(b.center, b.mass)),
        1.0 / mass.max(1e-300),
    );
    let mut inertia = [[0.0; 3]; 3];
    for body in [a, b] {
        let d = sub(body.center, center);
        for i in 0..3 {
            for j in 0..3 {
                let square = if i == j { dot(d, d) } else { 0.0 };
                inertia[i][j] += body.inertia[i][j] + body.mass * (square - d[i] * d[j]);
            }
        }
    }
    Body {
        mass,
        center,
        inertia,
        fixed: a.fixed || b.fixed,
    }
}

impl Plan {
    fn new(model: &Model, meshes: &[Mesh], notes: &mut Vec<String>) -> Result<Self> {
        check(model, meshes)?;
        let poses = model.poses();
        // Parts on fixed joints, and all fixed parts, move as one.
        let mut group: Vec<usize> = (0..poses.len()).collect();
        let mut join = |a: usize, b: usize| {
            let (a, b) = (group[a], group[b]);
            for g in &mut group {
                if *g == b {
                    *g = a;
                }
            }
        };
        for j in model.joints.iter().filter(|j| j.kind == JointKind::Fixed) {
            join(j.parent, j.child);
        }
        let fixed: Vec<_> = (0..poses.len()).filter(|&i| model.parts[i].fixed).collect();
        for pair in fixed.windows(2) {
            join(pair[0], pair[1]);
        }
        let mut names: Vec<usize> = vec![];
        let mut bodies: Vec<Body> = vec![];
        let mut part_body = vec![];
        for (i, (part, mesh)) in model.parts.iter().zip(meshes).enumerate() {
            let mut own = weigh(part, mesh, &poses[i]);
            own.fixed = part.fixed;
            if let Some(at) = names.iter().position(|g| *g == group[i]) {
                bodies[at] = joined(&bodies[at], &own);
                part_body.push(at);
            } else {
                names.push(group[i]);
                bodies.push(own);
                part_body.push(bodies.len() - 1);
            }
        }
        let bounds = Bounds::of(
            poses
                .iter()
                .zip(meshes)
                .flat_map(|(pose, m)| m.positions.iter().map(|&p| pose.point(p))),
        )
        .context("The parts have no shape.")?;
        let size = norm(bounds.size());
        let gravity = mul(model.motion.gravity, NEWTON);
        ensure!(
            gravity.iter().all(|g| g.is_finite() && g.abs() < 1e7),
            "The gravity of the simulation is out of range."
        );
        let moving: f64 = bodies.iter().filter(|b| !b.fixed).map(|b| b.mass).sum();
        let (links, gears) = mechanism(model, &poses, &part_body, &bodies, notes)?;
        let shapes: Vec<_> = meshes
            .par_iter()
            .zip(&poses)
            .zip(&part_body)
            .map(|((m, p), body)| {
                let carried = |l: &&Link| l.child == *body && !l.closing;
                pieces(m, p, links.iter().find(carried))
            })
            .collect();
        for (shapes, part) in shapes.iter().zip(&model.parts) {
            if shapes.is_empty() {
                notes.push(format!(
                    "Part \"{}\" has no solid that others can touch.",
                    part.id
                ));
            }
        }
        let mut apart = HashSet::new();
        let mut around = HashMap::new();
        // Teeth mesh, but two parts that both slide must stop each other.
        let teeth = |g: &&Gear| {
            [g.leader, g.follower]
                .iter()
                .any(|&l| links[l].kind == JointKind::Revolute)
        };
        for g in gears.iter().filter(teeth) {
            let part = |l: usize| model.joints[links[l].joint].child;
            let (a, b) = (part(g.leader), part(g.follower));
            apart.insert((a.min(b), a.max(b)));
        }
        // Which bodies hang together by joints.
        let mut tree: Vec<usize> = (0..bodies.len()).collect();
        for l in &links {
            let (a, b) = (tree[l.parent], tree[l.child]);
            for t in &mut tree {
                if *t == b {
                    *t = a;
                }
            }
        }
        for a in 0..shapes.len() {
            for b in a + 1..shapes.len() {
                let (x, y) = (part_body[a], part_body[b]);
                if x == y || tree[x] != tree[y] || apart.contains(&(a, b)) {
                    continue;
                }
                let Some(shared) = overlap((&meshes[a], &poses[a]), (&meshes[b], &poses[b])) else {
                    continue;
                };
                // A pin drawn into its hinge must not stop the hinge, and the
                // rest of the two parts must still touch.
                let hinge = links
                    .iter()
                    .find(|l| l.joins(x, y) && l.kind == JointKind::Revolute);
                if let Some(l) = hinge {
                    let along = l.frame.rotation * Vector::X;
                    let far = |points: &mut dyn Iterator<Item = V>| {
                        points
                            .map(|p| along.cross(vector(p) - l.frame.translation).length())
                            .fold(0.0, f64::max)
                    };
                    let near = 1.05 * far(&mut shared.into_iter()) + COARSE;
                    let reach = [a, b]
                        .map(|i| far(&mut meshes[i].positions.iter().map(|&p| poses[i].point(p))));
                    if near < 0.5 * reach[0].min(reach[1]) {
                        around.insert((a, b), near);
                        notes.push(format!(
                            "\"{}\" and \"{}\" overlap at their hinge, so they do not touch \
                             within {near:.1} mm of its axis. If the hinge jams, leave a gap there.",
                            model.parts[a].id, model.parts[b].id
                        ));
                        continue;
                    }
                }
                apart.insert((a, b));
                notes.push(format!(
                    "\"{}\" and \"{}\" overlap at the start, so they pass through each other.",
                    model.parts[a].id, model.parts[b].id
                ));
            }
        }
        Ok(Self {
            ground: model.motion.ground.then_some(bounds.min[2]),
            strength: 20.0 * moving * norm(gravity).max(9.81 * NEWTON) / NEWTON,
            gravity,
            bodies,
            parts: part_body
                .into_iter()
                .zip(poses)
                .zip(shapes)
                .map(|((b, p), s)| (b, p, s))
                .collect(),
            links,
            gears,
            apart,
            around,
            names: model.parts.iter().map(|p| p.id.clone()).collect(),
            pushes: model.motion.pushes.clone(),
            values: model.joints.iter().map(|j| j.value).collect(),
            size,
        })
    }
}

/// The moving joints as a forest that starts at the fixed body, so that all
/// gears on fixed parts belong to one mechanism.
fn mechanism(
    model: &Model,
    poses: &[Pose],
    part_body: &[usize],
    bodies: &[Body],
    notes: &mut Vec<String>,
) -> Result<(Vec<Link>, Vec<Gear>)> {
    let moves = |j: &Joint| matches!(j.kind, JointKind::Revolute | JointKind::Prismatic);
    let mut open: Vec<usize> = vec![];
    for (i, j) in model.joints.iter().enumerate().filter(|j| moves(j.1)) {
        if part_body[j.parent] == part_body[j.child] {
            notes.push(format!(
                "Joint \"{}\" cannot move: both of its parts are held.",
                j.id
            ));
        } else {
            open.push(i);
        }
    }
    let mut roots: Vec<usize> = (0..bodies.len()).collect();
    let carried = |b: usize| open.iter().any(|&j| part_body[model.joints[j].child] == b);
    let rank: Vec<_> = roots
        .iter()
        .map(|&b| (!bodies[b].fixed, carried(b), b))
        .collect();
    roots.sort_by_key(|&b| rank[b]);
    let mut links: Vec<Link> = vec![];
    let mut reached = vec![false; bodies.len()];
    for root in roots {
        if std::mem::replace(&mut reached[root], true) {
            continue;
        }
        let mut queue = std::collections::VecDeque::from([root]);
        while let Some(at) = queue.pop_front() {
            let mut rest = vec![];
            for i in std::mem::take(&mut open) {
                let j = &model.joints[i];
                let (a, b) = (part_body[j.parent], part_body[j.child]);
                if a != at && b != at {
                    rest.push(i);
                    continue;
                }
                // The joint's place is given with every joint at 0.
                let motion = poses[j.parent].after(&model.parts[j.parent].pose.inverse());
                let along = unit(motion.direction(j.axis));
                let turned = a != at;
                let along = if turned { mul(along, -1.0) } else { along };
                let other = if turned { a } else { b };
                let by = degrees(j.kind);
                links.push(Link {
                    joint: i,
                    kind: j.kind,
                    parent: at,
                    child: other,
                    frame: rapier3d_f64::math::Pose::from_parts(
                        vector(motion.point(j.origin)),
                        Rotation::from_rotation_arc(Vector::X, vector(along)),
                    ),
                    limits: j.limits.map(|l| l.map(|v| (v - j.value) * by)),
                    speed: j.speed.filter(|_| j.follows.is_none()).map(|s| s * by),
                    friction: j.friction.unwrap_or(0.0),
                    closing: std::mem::replace(&mut reached[other], true),
                });
                if !links[links.len() - 1].closing {
                    queue.push_back(other);
                }
            }
            open = rest;
        }
    }
    let mut tree: Vec<usize> = (0..bodies.len()).collect();
    for l in links.iter().filter(|l| !l.closing) {
        tree[l.child] = tree[l.parent];
    }
    let mut gears = vec![];
    for (i, j) in model.joints.iter().enumerate() {
        let Some((leader, ratio)) = j.follows else {
            continue;
        };
        let find = |i: usize| links.iter().position(|l| l.joint == i);
        let (Some(a), Some(b)) = (find(leader), find(i)) else {
            continue;
        };
        let (x, y) = (&links[a], &links[b]);
        if x.closing || y.closing || tree[x.child] != tree[y.child] {
            bail!(
                "Joint \"{}\" follows \"{}\", but nothing connects the parts that carry them. \
                 Join those parts or mark them as fixed.",
                j.id,
                model.joints[leader].id
            );
        }
        gears.push(Gear {
            leader: a,
            follower: b,
            ratio: ratio * degrees(y.kind) / degrees(x.kind),
        });
        // A speed on the driven side drives the pair backwards.
        let speed = j.speed.filter(|_| ratio != 0.0 && links[a].speed.is_none());
        if let Some(speed) = speed {
            links[b].speed = Some(speed * degrees(links[b].kind));
        }
    }
    Ok((links, gears))
}

impl World {
    /// `meshes` holds one mesh for each part, in the part's own coordinates.
    pub fn new(model: &Model, meshes: &[Mesh]) -> Result<Self> {
        let mut notes = vec![];
        let plan = Plan::new(model, meshes, &mut notes)?;
        Self::start(plan, notes)
    }

    fn start(plan: Plan, notes: Vec<String>) -> Result<Self> {
        let mut world = PhysicsWorld {
            gravity: vector(plan.gravity),
            ..PhysicsWorld::default()
        };
        let how = &mut world.integration_parameters;
        how.dt = TICK;
        how.num_solver_iterations = 8;
        // The engine's tolerances are made for bodies of about a metre, and so
        // are its soft contacts: at 60 Hz a small part would sink 0.1 mm.
        how.length_unit = plan.size.clamp(1.0, 1e5) / 20.0;
        how.normalized_max_linear_velocity = 1e6 / how.length_unit;
        how.contact_softness.natural_frequency = 240.0;
        how.static_contact_softness.natural_frequency = 240.0;
        how.friction_model = FrictionModel::Coulomb;
        // Both shortcuts were measured to stop slow rolling and to let edges
        // sink by up to 0.8 mm.
        how.contact_recycling = false;
        how.contact_clustering = false;
        // Overlapping parts leave each other at up to half the size of the
        // assembly in a second. Slower takes seconds, faster throws them.
        how.normalized_max_corrective_velocity = 10.0;
        let bodies: Vec<RigidBodyHandle> = plan
            .bodies
            .iter()
            .enumerate()
            .map(|(at, b)| {
                let i = b.inertia;
                let inertia = Matrix::from_cols(
                    vector([i[0][0], i[1][0], i[2][0]]),
                    vector([i[0][1], i[1][1], i[2][1]]),
                    vector([i[0][2], i[1][2], i[2][2]]),
                );
                let body = if b.fixed {
                    RigidBodyBuilder::fixed()
                } else {
                    let mass =
                        MassProperties::with_inertia_matrix(vector(b.center), b.mass, inertia);
                    RigidBodyBuilder::dynamic().additional_mass_properties(mass)
                };
                let ends = plan
                    .links
                    .iter()
                    .filter(|l| l.parent == at || l.child == at);
                let chained = !b.fixed && ends.count() > 1;
                let geared = plan
                    .gears
                    .iter()
                    .any(|g| plan.links[g.follower].child == at);
                world.insert_body(
                    body.can_sleep(false)
                        .additional_pgs_iterations(if chained || geared { ROUNDS } else { 0 })
                        .ccd_enabled(true)
                        .soft_ccd_prediction(plan.size / 10.0),
                )
            })
            .collect();
        for (part, (body, _, shapes)) in plan.parts.iter().enumerate() {
            let mut hooks = ActiveHooks::empty();
            if plan.apart.iter().any(|(a, b)| *a == part || *b == part) {
                hooks |= ActiveHooks::FILTER_CONTACT_PAIRS;
            }
            if plan
                .links
                .iter()
                .any(|l| l.parent == *body || l.child == *body)
            {
                hooks |= ActiveHooks::MODIFY_SOLVER_CONTACTS;
            }
            for shape in shapes {
                let collider = ColliderBuilder::new(shape.clone())
                    .density(0.0)
                    .friction(FRICTION)
                    .user_data(part as u128)
                    .active_hooks(hooks);
                world.insert_collider(collider, Some(bodies[*body]));
            }
        }
        if let Some(z) = plan.ground {
            let table = ColliderBuilder::new(SharedShape::halfspace(Vector::Z))
                .translation(vector([0.0, 0.0, z]))
                .friction(FRICTION)
                .user_data(u128::from(u32::MAX));
            world.insert_collider(table, None);
        }
        for l in &plan.links {
            let free = axis(l.kind);
            let mut joint = GenericJoint::new(JointAxesMask::all() & !JointAxesMask::from(free));
            joint.set_local_frame1(l.frame);
            joint.set_local_frame2(l.frame);
            if let Some(limits) = l.limits {
                joint.set_limits(free, limits);
            }
            if let Some(speed) = l.speed {
                joint.set_motor_velocity(free, speed, 1e7);
                let arm = if l.kind == JointKind::Revolute {
                    plan.size
                } else {
                    1.0
                };
                joint.set_motor_max_force(free, plan.strength * NEWTON * arm);
            }
            let (a, b) = (bodies[l.parent], bodies[l.child]);
            if l.closing {
                world.insert_impulse_joint(a, b, joint);
            } else {
                let handle = world
                    .insert_multibody_joint(a, b, joint)
                    .context("The joints of this model cannot be simulated together.")?;
                if let Some((body, _)) = world.multibody_joints.get_mut(handle) {
                    body.damping_mut().fill(0.0);
                    // The newest joint comes last.
                    if let Some(friction) = body.frictions_mut().iter_mut().last() {
                        *friction = l.friction * NEWTON;
                    }
                }
            }
        }
        for g in &plan.gears {
            let (x, y) = (&plan.links[g.leader], &plan.links[g.follower]);
            let link = |l: &Link| {
                world
                    .multibody_joints
                    .rigid_body_link(bodies[l.child])
                    .copied()
            };
            let (Some(a), Some(b)) = (link(x), link(y)) else {
                continue;
            };
            if let Some(body) = world.multibody_joints.get_multibody_mut(a.multibody) {
                body.add_dof_coupling(MultibodyDofCoupling {
                    link1: a.id,
                    dof1: 0,
                    axis1: axis(x.kind) as usize,
                    link2: b.id,
                    dof2: 0,
                    axis2: axis(y.kind) as usize,
                    coeff: g.ratio,
                    offset: 0.0,
                });
            }
        }
        Ok(Self {
            waiting: plan.pushes.clone(),
            plan,
            world,
            bodies,
            hand: None,
            ticks: 0,
            owed: 0.0,
            deep: BTreeMap::new(),
            notes,
        })
    }

    /// Moves on. Time is cut into equal ticks and the rest is kept for the
    /// next call, so the motion does not depend on the frame rate.
    pub fn step(&mut self, seconds: f64) {
        if seconds.is_finite() && seconds > 0.0 {
            self.owed += seconds;
        }
        while self.owed > TICK * (1.0 - 1e-6) {
            self.owed -= TICK;
            self.tick();
        }
    }

    fn tick(&mut self) {
        let pushed = !self.waiting.is_empty();
        for push in std::mem::take(&mut self.waiting) {
            let body = self.plan.parts[push.part].0;
            let force = mul(push.impulse, NEWTON / TICK);
            let center = vector(self.plan.bodies[body].center);
            let rb = &mut self.world.bodies[self.bodies[body]];
            // A force during one tick also reaches bodies on joints, whose
            // velocities belong to the mechanism.
            let arm = vector(push.at) - rb.position().transform_point(center);
            rb.add_force(vector(force), true);
            rb.add_torque(arm.cross(vector(force)), true);
        }
        let touch = Touch {
            plan: &self.plan,
            deep: Mutex::default(),
        };
        self.world.step_with_events(&touch, &());
        let deep = touch.deep.into_inner().unwrap_or_default();
        self.deep.retain(|pair, _| deep.contains(pair));
        for pair in deep {
            let ticks = self.deep.entry(pair).or_default();
            *ticks += 1;
            if *ticks == LONG {
                let note = format!(
                    "\"{}\" and \"{}\" press into each other at their joint.",
                    self.plan.names[pair.0], self.plan.names[pair.1]
                );
                if !self.notes.contains(&note) {
                    self.notes.push(note);
                }
            }
        }
        self.ticks += 1;
        if pushed {
            for (_, rb) in self.world.bodies.iter_mut() {
                rb.reset_forces(false);
                rb.reset_torques(false);
            }
        }
    }

    /// Simulated seconds.
    pub fn time(&self) -> f64 {
        self.ticks as f64 * TICK
    }

    /// Height of the table, mm.
    pub fn ground(&self) -> Option<f64> {
        self.plan.ground
    }

    fn body(&self, body: usize) -> Pose {
        let p = self.world.bodies[self.bodies[body]].position();
        let r = Matrix::from_quat(p.rotation);
        let (x, y, z, t) = (r.x_axis, r.y_axis, r.z_axis, p.translation);
        Pose([
            [x.x, y.x, z.x, t.x],
            [x.y, y.y, z.y, t.y],
            [x.z, y.z, z.z, t.z],
        ])
    }

    /// Where each part is, as `Model::poses` gives them.
    pub fn poses(&self) -> Vec<Pose> {
        let bodies: Vec<_> = (0..self.bodies.len()).map(|b| self.body(b)).collect();
        self.plan
            .parts
            .iter()
            .map(|(b, p, _)| bodies[*b].after(p))
            .collect()
    }

    /// The value of each joint in degrees or millimetres, turns included.
    pub fn values(&self) -> Vec<f64> {
        let mut out = self.plan.values.clone();
        for l in &self.plan.links {
            let link = self
                .world
                .multibody_joints
                .rigid_body_link(self.bodies[l.child]);
            let moved = if l.closing {
                let frame = |b: usize| *self.world.bodies[self.bodies[b]].position() * l.frame;
                let between = frame(l.parent).inverse() * frame(l.child);
                match l.kind {
                    JointKind::Revolute => 2.0 * between.rotation.x.atan2(between.rotation.w),
                    _ => between.translation.x,
                }
            } else {
                link.and_then(|l| {
                    self.world
                        .multibody_joints
                        .get_multibody(l.multibody)?
                        .link(l.id)
                })
                .map_or(0.0, |k| k.joint().coords()[axis(l.kind) as usize])
            };
            out[l.joint] += moved / degrees(l.kind);
        }
        out
    }

    /// Whether anything still moves by more than half a millimetre a second.
    pub fn moving(&self) -> bool {
        self.hand.is_some()
            || !self.waiting.is_empty()
            || self.bodies.iter().any(|&b| {
                let b = &self.world.bodies[b];
                b.linvel().length() + b.angvel().length() * self.plan.size / 2.0 > 0.5
            })
    }

    fn part(&self, part: usize) -> Result<RigidBodyHandle> {
        let body = self
            .plan
            .parts
            .get(part)
            .context("There is no such part.")?
            .0;
        Ok(self.bodies[body])
    }

    /// Kilograms that move with the part, nothing when it is held.
    pub fn mass(&self, part: usize) -> Result<f64> {
        self.part(part)?;
        let body = &self.plan.bodies[self.plan.parts[part].0];
        Ok(if body.fixed { 0.0 } else { body.mass })
    }

    /// An impulse in N·s at a point, both in assembly coordinates.
    pub fn push(&mut self, part: usize, at: V, impulse: V) -> Result<()> {
        self.part(part)?;
        ensure!(
            at.iter().chain(&impulse).all(|v| v.is_finite()),
            "A push needs finite numbers."
        );
        self.waiting.push(Push { part, at, impulse });
        Ok(())
    }

    /// Takes hold of a part at a point. A spring then pulls that point to the
    /// place that `drag` names.
    pub fn grab(&mut self, part: usize, at: V) -> Result<()> {
        let body = self.part(part)?;
        ensure!(
            at.iter().all(|v| v.is_finite()),
            "The hand needs a finite point."
        );
        self.release();
        let held = self.world.bodies[body]
            .position()
            .inverse_transform_point(vector(at));
        let hand = RigidBodyBuilder::kinematic_position_based().translation(vector(at));
        let hand = self.world.insert_body(hand);
        let mut joint = GenericJoint::new(JointAxesMask::empty());
        joint.set_local_anchor2(held);
        joint.set_contacts_enabled(true);
        for axis in [JointAxis::LinX, JointAxis::LinY, JointAxis::LinZ] {
            // 5 Hz, critically damped, whatever the mass behind the point.
            joint.set_motor_position(axis, 0.0, 1000.0, 63.0);
            joint.set_motor_max_force(axis, self.plan.strength * NEWTON);
        }
        let joint = self.world.insert_impulse_joint(hand, body, joint);
        self.hand = Some(Hand { body: hand, joint });
        Ok(())
    }

    /// Moves the hand. Does nothing before `grab`.
    pub fn drag(&mut self, to: V) {
        if let Some(hand) = self
            .hand
            .as_ref()
            .filter(|_| to.iter().all(|v| v.is_finite()))
        {
            self.world.bodies[hand.body].set_next_kinematic_translation(vector(to));
        }
    }

    pub fn release(&mut self) {
        if let Some(hand) = self.hand.take() {
            self.world.impulse_joints.remove(hand.joint, true);
            self.world.remove_body(hand.body);
        }
    }

    /// Back to the start, the pushes of the model included.
    pub fn reset(self) -> Result<Self> {
        Self::start(self.plan, self.notes)
    }
}

// -------------------------------------------------------------- does it stand

/// The whole assembly as one block on a flat table, nothing bolted down.
#[derive(Clone, Debug, Serialize)]
pub struct Stability {
    /// kg
    pub mass: f64,
    pub center: V,
    /// Corners of the footprint, counter-clockwise from above.
    pub support: Vec<[f64; 2]>,
    /// From the center of mass, along gravity onto the table, to the nearest
    /// side of the footprint, mm. Below zero it falls.
    pub margin: f64,
    /// Degrees the table can lean before it tips over that side.
    pub angle: f64,
    /// Over which side: a direction in the plane of the table.
    pub toward: [f64; 2],
    /// N·s at the center of mass that tip it over that side when it does not
    /// slide.
    pub impulse: f64,
}

/// What a push from the side did.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Shove {
    pub impulse: f64,
    /// Degrees: the furthest lean, and the one left at the end.
    pub lean: f64,
    pub left: f64,
    /// How far the center of mass went over the table, mm.
    pub slid: f64,
    pub fell: bool,
}

fn outline(mut points: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    points.dedup();
    let turn = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let mut out: Vec<[f64; 2]> = vec![];
    for round in 0..2 {
        let start = out.len();
        for &p in &points {
            while out.len() > start + 1 && turn(out[out.len() - 2], out[out.len() - 1], p) <= 1e-9 {
                out.pop();
            }
            out.push(p);
        }
        // The last point starts the other half.
        if points.len() > 1 || round == 0 {
            out.pop();
        }
        points.reverse();
    }
    if out.is_empty() { points } else { out }
}

pub fn stability(model: &Model, meshes: &[Mesh]) -> Result<Stability> {
    check(model, meshes)?;
    let poses = model.poses();
    let whole = model
        .parts
        .iter()
        .zip(meshes)
        .zip(&poses)
        .map(|((part, mesh), pose)| weigh(part, mesh, pose))
        .reduce(|a, b| joined(&a, &b))
        .filter(|b| b.mass > 0.0)
        .context("The parts have no weight.")?;
    let points = || {
        poses
            .iter()
            .zip(meshes)
            .flat_map(|(pose, m)| m.positions.iter().map(|&p| pose.point(p)))
    };
    let bounds = Bounds::of(points()).context("The parts have no shape.")?;
    let low = bounds.min[2];
    let close = low + 0.01 + 1e-4 * norm(bounds.size());
    let support = outline(
        points()
            .filter(|p| p[2] <= close)
            .map(|p| [p[0], p[1]])
            .collect(),
    );
    let gravity = model.motion.gravity;
    ensure!(
        gravity[2] < 0.0,
        "Gravity does not pull the parts onto the table."
    );
    let height = whole.center[2] - low;
    let foot = [0, 1].map(|i| whole.center[i] + gravity[i] / -gravity[2] * height);
    // The nearest side, or the nearest point when there is no area.
    let mut best = (f64::MAX, [1.0, 0.0], [0.0; 2]);
    for (i, a) in support.iter().enumerate() {
        let b = support[(i + 1) % support.len()];
        let side = [b[0] - a[0], b[1] - a[1]];
        let length = side[0].hypot(side[1]);
        let from = [foot[0] - a[0], foot[1] - a[1]];
        if support.len() > 2 && length > 0.0 {
            let out = [side[1] / length, -side[0] / length];
            let inside = -(from[0] * out[0] + from[1] * out[1]);
            if inside < best.0 {
                best = (inside, out, *a);
            }
        } else {
            let along = (from[0] * side[0] + from[1] * side[1]) / (length * length).max(1e-300);
            let along = along.clamp(0.0, 1.0);
            let off = [from[0] - along * side[0], from[1] - along * side[1]];
            let far = off[0].hypot(off[1]);
            let out = if far > 1e-9 {
                [off[0] / far, off[1] / far]
            } else if length > 0.0 {
                [side[1] / length, -side[0] / length]
            } else {
                [1.0, 0.0]
            };
            if best.0 == f64::MAX || -far > best.0 {
                best = (-far, out, *a);
            }
        }
    }
    let (margin, toward, on) = best;
    // Turning about that side: the push must lift the center over it.
    let along = [-toward[1], toward[0], 0.0];
    let arm = sub(whole.center, [on[0], on[1], low]);
    let arm = sub(arm, mul(along, dot(arm, along)));
    let turned = [0, 1, 2].map(|i| dot(whole.inertia[i], along));
    let about = dot(turned, along) + whole.mass * dot(arm, arm);
    let g = norm(gravity) * NEWTON;
    let lift = (height.hypot(margin) - height).max(0.0);
    let impulse = if margin > 0.0 {
        (2.0 * whole.mass * g * lift * about).sqrt() / height / NEWTON
    } else {
        0.0
    };
    Ok(Stability {
        mass: whole.mass,
        center: whole.center,
        support,
        margin,
        angle: margin.atan2(height).to_degrees(),
        toward,
        impulse,
    })
}

/// Lets the assembly settle, pushes its center of mass from the side with an
/// impulse in N·s and watches for three seconds. Motors stand still and nothing
/// is bolted down.
pub fn shove(model: &Model, meshes: &[Mesh], toward: [f64; 2], impulse: f64) -> Result<Shove> {
    ensure!(impulse.is_finite(), "The push needs a finite number.");
    let mut notes = vec![];
    let mut plan = Plan::new(model, meshes, &mut notes)?;
    plan.pushes.clear();
    plan.ground = plan.ground.or(Some(
        Bounds::of(
            plan.parts
                .iter()
                .zip(meshes)
                .flat_map(|((_, pose, _), m)| m.positions.iter().map(|&p| pose.point(p))),
        )
        .map_or(0.0, |b| b.min[2]),
    ));
    for l in &mut plan.links {
        l.speed = l.speed.map(|_| 0.0);
    }
    // A fixed part is only held for the motion; here it stands on the table.
    for b in &mut plan.bodies {
        b.fixed = b.fixed && b.mass <= 0.0;
    }
    let loose: Vec<usize> = (0..plan.bodies.len())
        .filter(|&b| !plan.bodies[b].fixed)
        .collect();
    let mass: f64 = loose.iter().map(|&b| plan.bodies[b].mass).sum();
    ensure!(mass > 0.0, "Every part is fixed, so a push moves nothing.");
    let heavy = loose
        .iter()
        .copied()
        .max_by(|&a, &b| plan.bodies[a].mass.total_cmp(&plan.bodies[b].mass))
        .unwrap_or(0);
    let mut world = World::start(plan, notes)?;
    world.step(0.5);
    let center = |w: &World| {
        loose.iter().fold([0.0; 3], |sum, &b| {
            let body = &w.plan.bodies[b];
            add(sum, mul(w.body(b).point(body.center), body.mass / mass))
        })
    };
    let (start, before) = (center(&world), world.body(heavy).inverse());
    let way = unit([toward[0], toward[1], 0.0]);
    for &b in &loose {
        let part = world.plan.parts.iter().position(|p| p.0 == b).unwrap_or(0);
        let body = &world.plan.bodies[b];
        let at = world.body(b).point(body.center);
        world.push(part, at, mul(way, impulse * body.mass / mass))?;
    }
    let mut out = Shove {
        impulse,
        ..Shove::default()
    };
    for _ in 0..180 {
        world.step(1.0 / 60.0);
        let up = world.body(heavy).after(&before).direction([0.0, 0.0, 1.0]);
        out.left = norm(cross(up, [0.0, 0.0, 1.0])).atan2(up[2]).to_degrees();
        out.lean = out.lean.max(out.left);
    }
    let gone = sub(center(&world), start);
    out.slid = gone[0].hypot(gone[1]);
    out.fell = out.left > 10.0;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes;

    /// Boxes standing on z = 0 of their own coordinates.
    fn setup(parts: &str, joints: &str, motion: &str, sizes: &[V]) -> (Model, Vec<Mesh>) {
        let model = Model::parse(&format!(
            r#"{{"schema_version": 1, "parts": [{parts}], "joints": [{joints}],
                "simulation": {{"motion": {motion}}}}}"#
        ))
        .unwrap();
        let meshes = sizes
            .iter()
            .map(|s| shapes::cuboid("box", *s).unwrap().mesh().unwrap())
            .collect();
        (model, meshes)
    }

    fn part(id: &str, rest: &str) -> String {
        format!(r#"{{"id": "{id}", "shape": {{}}, "material": "steel"{rest}}}"#)
    }

    fn world(m: &(Model, Vec<Mesh>)) -> World {
        World::new(&m.0, &m.1).unwrap()
    }

    fn at(w: &World, part: usize) -> V {
        w.poses()[part].point([0.0; 3])
    }

    const FREE: &str = r#"{"ground": false}"#;
    const STILL: &str = r#"{"ground": false, "gravity": [0, 0, 0]}"#;

    #[test]
    fn falls_like_a_stone() {
        let m = setup(&part("a", ""), "", FREE, &[[10.0; 3]]);
        let mut w = world(&m);
        w.step(1.0);
        let error = at(&w, 0)[2] / (-9810.0 / 2.0) - 1.0;
        println!("free fall, 1 s: {:+.3} %", 100.0 * error);
        assert!(error.abs() < 0.005);
    }

    #[test]
    fn a_push_waits_for_a_whole_tick_and_adds_momentum_once() {
        let mut w = world(&setup(&part("a", ""), "", STILL, &[[20.0; 3]]));
        let center = [0.0, 0.0, 10.0];
        let mass = w.mass(0).unwrap();
        // A central impulse gives 0.1 m/s with no spin.
        w.push(0, center, [0.1 * mass, 0.0, 0.0]).unwrap();
        w.step(TICK / 2.0);
        assert_eq!(w.time(), 0.0);
        assert_eq!(at(&w, 0), [0.0; 3]);
        w.step(TICK / 2.0);
        assert_eq!(w.time(), TICK);
        let start = at(&w, 0);
        w.step(0.5);
        let travel = sub(at(&w, 0), start);
        assert!(norm(sub(travel, [50.0, 0.0, 0.0])) < 1e-6, "{travel:?}");
        assert!(norm(sub(w.poses()[0].direction(center), center)) < 1e-6);
    }

    #[test]
    fn a_pendulum_keeps_its_period() {
        let parts = part("post", r#", "fixed": true, "at": [0, 0, 150]"#) + "," + &part("rod", "");
        let joint = r#"{"id": "h", "type": "revolute", "parent": "post", "child": "rod",
            "origin": [0, 0, 100], "axis": [0, 1, 0], "value": 5}"#;
        let m = setup(&parts, joint, FREE, &[[1.0; 3], [4.0, 4.0, 100.0]]);
        let mut w = world(&m);
        let (mut crossings, mut before, mut top) = (vec![], 5.0, 0.0f64);
        for i in 1..240 * 6 {
            w.step(TICK);
            let now = w.values()[0];
            if before > 0.0 && now <= 0.0 {
                crossings.push(f64::from(i) * TICK - TICK * now / (now - before));
            }
            if i > 240 * 5 {
                top = top.max(now);
            }
            before = now;
        }
        let period = (crossings[crossings.len() - 1] - crossings[0]) / (crossings.len() - 1) as f64;
        let inertia = (100.0f64.powi(2) + 16.0) / 12.0 + 2500.0;
        let amplitude = 1.0 + 5f64.to_radians().powi(2) / 16.0;
        let want = std::f64::consts::TAU * (inertia / (9810.0 * 50.0)).sqrt() * amplitude;
        println!(
            "pendulum period: {:+.3} %, swing after 5 s {top:.3} of 5°",
            100.0 * (period / want - 1.0)
        );
        assert!((period / want - 1.0).abs() < 0.01 && (top - 5.0).abs() < 0.5);
    }

    #[test]
    fn rests_and_slides_on_the_table() {
        let mut m = setup(&part("a", ""), "", "{}", &[[40.0, 40.0, 20.0]]);
        let mut w = world(&m);
        w.step(3.0);
        let rest = at(&w, 0);
        println!("rest after 3 s: {:.5} mm off", norm(rest));
        assert!(norm(rest) < 0.05 && !w.moving(), "{rest:?}");
        // A push gives 1 m/s; friction stops it after v² / 2 μ g.
        let mass = 40.0 * 40.0 * 20.0 * 7.85e-6;
        w.push(0, [0.0, 0.0, 10.0], [mass, 0.0, 0.0]).unwrap();
        w.step(2.0);
        let want = 1e6 / (2.0 * FRICTION * 9810.0);
        let error = (at(&w, 0)[0] - rest[0]) / want - 1.0;
        println!("sliding distance: {:+.2} %", 100.0 * error);
        assert!(error.abs() < 0.1);
        // A table that leans less than the friction angle holds it.
        for (lean, slides) in [(24.0f64, false), (29.0, true)] {
            let (s, c) = lean.to_radians().sin_cos();
            m.0.motion.gravity = [9.81 * s, 0.0, -9.81 * c];
            let mut w = world(&m);
            w.step(1.0);
            println!("table leans {lean}°: slid {:.3} mm", at(&w, 0)[0]);
            assert_eq!(at(&w, 0)[0] > 1.0, slides);
        }
    }

    fn gears(leader: &str, follower: &str) -> (Model, Vec<Mesh>) {
        let parts = [
            part("base", r#", "fixed": true"#),
            part("a", r#", "at": [0, 0, 10]"#),
            part("b", r#", "at": [30, 0, 10]"#),
        ];
        let joints = format!(
            r#"{{"id": "a", "type": "revolute", "parent": "base", "child": "a" {leader}}},
               {{"id": "b", "type": "revolute", "parent": "base", "child": "b",
                 "origin": [30, 0, 0], "follows": "a", "ratio": -0.5 {follower}}}"#
        );
        let sizes = [[80.0, 40.0, 5.0], [20.0, 20.0, 5.0], [40.0, 40.0, 5.0]];
        setup(&parts.join(","), &joints, "{}", &sizes)
    }

    #[test]
    fn gears_turn_each_other() {
        let mut w = world(&gears(r#", "speed": 360"#, ""));
        w.step(2.0);
        let v = w.values();
        println!("motor 360 °/s for 2 s: {:.3}° and {:.3}°", v[0], v[1]);
        assert!((v[0] - 720.0).abs() < 4.0 && (v[1] + 0.5 * v[0]).abs() < 0.05);
        // The driven gear is pushed at its rim.
        let mut w = world(&gears("", ""));
        w.push(2, [50.0, 0.0, 12.0], [0.0, 0.001, 0.0]).unwrap();
        w.step(1.0);
        let v = w.values();
        println!("driven side pushed: {:.3}° and {:.3}°", v[0], v[1]);
        // Angular momentum of the pair about the driven axle.
        let disc = |a: f64| 7.85e-6 * a * a * 5.0 * a * a / 6.0;
        let want = (0.001 * NEWTON * 20.0 / (disc(40.0) + 4.0 * disc(20.0))).to_degrees();
        println!("driven speed: {:+.2} %", 100.0 * (v[1] / want - 1.0));
        assert!((v[1] / want - 1.0).abs() < 0.02 && (v[0] + 2.0 * v[1]).abs() < 0.05);
        let mut w = world(&gears("", r#", "speed": 90"#));
        w.step(1.0);
        assert!((w.values()[0] + 180.0).abs() < 2.0, "{:?}", w.values());
    }

    #[test]
    fn gears_need_a_common_frame() {
        let mut m = gears("", "");
        m.0.parts[0].fixed = false;
        assert!(World::new(&m.0, &m.1).is_ok());
        m.0.joints[1].parent = 2;
        m.0.joints[1].child = 0;
        assert!(World::new(&m.0, &m.1).is_ok());
        let mut m = gears("", "");
        m.0.parts[0].fixed = false;
        m.0.parts.push(m.0.parts[0].clone());
        m.1.push(m.1[0].clone());
        m.0.joints[1].parent = 3;
        let error = World::new(&m.0, &m.1).err().unwrap().to_string();
        assert!(error.contains("\"b\" follows \"a\""), "{error}");
    }

    #[test]
    fn limits_stop_a_motor_and_a_fall() {
        let parts =
            part("rail", r#", "fixed": true"#) + "," + &part("slide", r#", "at": [0, 0, 50]"#);
        let joint = |rest: &str| {
            format!(
                r#"{{"id": "s", "type": "prismatic", "parent": "rail", "child": "slide",
                    "axis": [0, 0, 1], "limits": [-12, 30] {rest}}}"#
            )
        };
        for (rest, want) in [(r#", "speed": 40"#, 30.0), ("", -12.0)] {
            let m = setup(&parts, &joint(rest), "{}", &[[10.0; 3], [10.0; 3]]);
            let mut w = world(&m);
            w.step(2.0);
            println!("limit {want}: {:.4}", w.values()[0]);
            assert!((w.values()[0] - want).abs() < 0.1);
            assert!((at(&w, 1)[2] - 50.0 - w.values()[0]).abs() < 1e-6);
        }
    }

    #[test]
    fn joints_keep_their_place_when_the_model_starts_turned() {
        let parts = [
            part("base", ""),
            part("arm", r#", "at": [0, 0, 20]"#),
            part("tip", r#", "at": [60, 0, 20]"#),
        ];
        // The base hangs on the arm, which is fixed: the joint runs backwards.
        let parts = parts.join(",").replacen(
            r#""id": "arm", "shape": {}"#,
            r#""id": "arm", "fixed": true, "shape": {}"#,
            1,
        );
        let joints = r#"{"id": "a", "type": "revolute", "parent": "base", "child": "arm",
              "axis": [0, 0, 1], "value": 40, "speed": 90},
            {"id": "b", "type": "revolute", "parent": "arm", "child": "tip",
              "origin": [50, 0, 0], "axis": [0, 0, 1], "value": 30, "speed": -45}"#;
        let m = setup(&parts, joints, STILL, &[[10.0; 3]; 3]);
        let mut w = world(&m);
        for (a, b) in w.poses().iter().zip(m.0.poses()) {
            assert!(norm(sub(a.point([1.0; 3]), b.point([1.0; 3]))) < 1e-9);
        }
        w.step(1.0);
        let v = w.values();
        assert!(
            (v[0] - 130.0).abs() < 1.0 && (v[1] + 15.0).abs() < 1.0,
            "{v:?}"
        );
        // The same joint values give the same places next to the arm.
        let (now, want) = (w.poses(), m.0.poses_at(&v));
        for i in [0, 2] {
            let near = |p: &[Pose]| p[1].inverse().after(&p[i]).point([3.0, 2.0, 1.0]);
            assert!(norm(sub(near(&now), near(&want))) < 0.02);
        }
    }

    #[test]
    fn tips_at_the_angle_and_the_push_that_were_foretold() {
        let mut m = setup(&part("a", ""), "", "{}", &[[20.0, 60.0, 80.0]]);
        let s = stability(&m.0, &m.1).unwrap();
        assert!(
            (s.margin - 10.0).abs() < 1e-9 && s.support.len() == 4,
            "{s:?}"
        );
        assert!((s.angle - (10.0f64 / 40.0).atan().to_degrees()).abs() < 1e-9);
        let down = |lean: f64| {
            let (s, c) = lean.to_radians().sin_cos();
            [9.81 * s, 0.0, -9.81 * c]
        };
        for (share, falls) in [(0.97, false), (1.03, true)] {
            m.0.motion.gravity = down(share * s.angle);
            let mut w = world(&m);
            w.step(3.0);
            let up = w.poses()[0].direction([0.0, 0.0, 1.0])[2];
            println!(
                "table at {share} of the tipping angle {:.2}°: up {up:.3}",
                s.angle
            );
            assert_eq!(up < 0.9, falls);
        }
        m.0.motion.gravity = down(0.0);
        for (share, falls) in [(0.85, false), (1.15, true)] {
            let r = shove(&m.0, &m.1, s.toward, share * s.impulse).unwrap();
            println!("push of {share} of {:.4} N·s: {r:?}", s.impulse);
            assert_eq!(r.fell, falls);
        }
    }

    #[test]
    fn a_hand_drags_and_lets_go() {
        let m = setup(&part("a", ""), "", "{}", &[[20.0; 3]]);
        let mut w = world(&m);
        w.grab(0, [0.0, 0.0, 20.0]).unwrap();
        for i in 1..=60 {
            w.drag([f64::from(i), 0.0, 20.0 + f64::from(i)]);
            w.step(1.0 / 60.0);
        }
        w.step(1.0);
        let held = w.poses()[0].point([0.0, 0.0, 20.0]);
        println!(
            "held {:.2} mm from the hand",
            norm(sub(held, [60.0, 0.0, 80.0]))
        );
        assert!(norm(sub(held, [60.0, 0.0, 80.0])) < 12.0, "{held:?}");
        w.release();
        w.step(1.5);
        assert!(at(&w, 0)[2] < 21.0 && !w.moving());
        let w = w.reset().unwrap();
        assert!(norm(at(&w, 0)) < 1e-12);
        // A hand on a hinge turns the hinge.
        let mut w = world(&gears("", ""));
        w.grab(1, [10.0, 0.0, 12.0]).unwrap();
        w.drag([0.0, 10.0, 12.0]);
        w.step(1.0);
        assert!((w.values()[0] - 90.0).abs() < 2.0, "{:?}", w.values());
    }

    #[test]
    fn the_same_input_gives_the_same_motion() {
        let parts =
            part("a", "") + "," + &part("b", r#", "at": [3, 1, 40], "rotate": [10, 20, 30]"#);
        let push = r#"{"pushes": [{"part": "a", "at": [0, 0, 5], "impulse": [0.05, 0, 0]}]}"#;
        let m = setup(&parts, "", push, &[[30.0; 3], [12.0, 20.0, 8.0]]);
        let run = |mut w: World, frame: f64| {
            for _ in 0..(1.5 / frame) as usize {
                w.step(frame);
            }
            w
        };
        let first = run(world(&m), 1.0 / 60.0);
        assert!(norm(at(&first, 0)) > 1.0);
        assert_eq!(first.poses(), run(world(&m), 1.0 / 60.0).poses());
        assert_eq!(first.poses(), run(world(&m), 1.0 / 120.0).poses());
        let want = first.poses();
        assert_eq!(want, run(first.reset().unwrap(), 1.0 / 30.0).poses());
    }

    #[test]
    fn bad_input_is_an_error() {
        let m = setup(&part("a", ""), "", "{}", &[[10.0; 3]]);
        assert!(World::new(&m.0, &[]).is_err());
        let mut flat = m.1[0].clone();
        for p in &mut flat.positions {
            p[2] = 0.0;
        }
        let mut broken = m.1[0].clone();
        broken.positions[0][1] = f64::NAN;
        for mesh in [Mesh::default(), flat, broken] {
            assert!(World::new(&m.0, std::slice::from_ref(&mesh)).is_err());
            assert!(stability(&m.0, &[mesh]).is_err());
        }
        // A closed tetrahedron with slivers of no area.
        let mut thin = Mesh {
            positions: vec![
                [0.0; 3],
                [9.0, 0.0, 0.0],
                [0.0, 9.0, 0.0],
                [0.0, 0.0, 9.0],
                [3.0, 0.0, 0.0],
            ],
            triangles: vec![
                [0, 2, 1],
                [0, 4, 3],
                [4, 1, 3],
                [0, 3, 2],
                [1, 2, 3],
                [0, 1, 4],
            ],
            ..Mesh::default()
        };
        thin.face = vec![0; 6];
        let mut w = World::new(&m.0, &[thin]).unwrap();
        w.step(0.5);
        assert!(
            w.push(3, [0.0; 3], [0.0; 3]).is_err() && w.push(0, [f64::NAN; 3], [0.0; 3]).is_err()
        );
    }

    /// An open box: walls of 3 mm around 34 × 34 mm, floor 3 mm.
    fn tray() -> Mesh {
        let outer = shapes::cuboid("tray", [40.0, 40.0, 30.0]).unwrap();
        let inner = shapes::cuboid("in", [34.0, 34.0, 30.0]).unwrap();
        let inner = inner.placed(&Pose::shift([0.0, 0.0, 3.0])).unwrap();
        outer.difference(&inner).unwrap().mesh().unwrap()
    }

    fn round(name: &str, height: f64, r: f64, tolerance: f64) -> crate::solid::Body {
        shapes::frustum(name, height, r, r, tolerance).unwrap()
    }

    #[test]
    fn round_and_hollow_parts_touch_where_they_should() {
        let peg = |t| round("peg", 40.0, 10.0, t).mesh().unwrap();
        let ring = |t| {
            let hole = round("hole", 30.0, 10.4, t);
            let hole = hole.placed(&Pose::shift([0.0, 0.0, -5.0])).unwrap();
            let ring = round("ring", 10.0, 20.0, t).difference(&hole).unwrap();
            ring.mesh().unwrap()
        };
        let mut gear = round("gear", 6.0, 18.0, 0.02);
        for i in 0..24 {
            let turn = Pose::turn([0.0, 0.0, 15.0 * f64::from(i)]);
            let tooth = shapes::cuboid("tooth", [6.0, 2.4, 6.0]).unwrap();
            let tooth = tooth.placed(&turn.after(&Pose::shift([19.0, 0.0, 0.0])));
            gear = crate::solid::Body::union(&[gear, tooth.unwrap()]).unwrap();
        }
        let ball = || shapes::sphere("ball", 8.0, 0.05).unwrap().mesh().unwrap();
        for (name, place, meshes, height) in [
            ("ball in a tray", "[2, 1, 20]", vec![tray(), ball()], 11.0),
            (
                "ring round a peg",
                "[0.1, 0.1, 32]",
                vec![peg(0.02), ring(0.02)],
                0.0,
            ),
            (
                "fine ring",
                "[0.1, 0.1, 32]",
                vec![peg(0.001), ring(0.001)],
                0.0,
            ),
            (
                "peg on a peg",
                "[3, 0, 40]",
                vec![peg(0.02), peg(0.02)],
                40.0,
            ),
            (
                "ball on a gear",
                "[2, 1, 20]",
                vec![gear.mesh().unwrap(), ball()],
                14.0,
            ),
        ] {
            let parts = part("a", "") + "," + &part("b", &format!(r#", "at": {place}"#));
            let mut m = setup(&parts, "", "{}", &[]);
            m.1 = meshes;
            let start = std::time::Instant::now();
            let mut w = world(&m);
            let built = start.elapsed().as_secs_f64() * 1e3;
            let start = std::time::Instant::now();
            w.step(1.0);
            let frame = start.elapsed().as_secs_f64() * 1e3 / 60.0;
            let z = at(&w, 1)[2];
            println!(
                "{name}: {z:.3} for {height} mm, built in {built:.1} ms, {frame:.2} ms a frame"
            );
            assert!(
                (z - height).abs() < 0.1 && at(&w, 0)[2].abs() < 0.02,
                "{name}"
            );
        }
    }

    #[test]
    fn a_lid_closes_on_its_case() {
        let parts =
            part("case", r#", "fixed": true"#) + "," + &part("lid", r#", "at": [0, 0, 20.2]"#);
        // Ajar, it falls shut. A barrel drawn into the case around the axis
        // must neither stop it nor let the rest through.
        let joint = r#"{"id": "h", "type": "revolute", "parent": "case", "child": "lid",
            "axis": [1, 0, 0], "origin": [0, 20, 21], "value": -40}"#;
        let mut m = setup(
            &parts,
            joint,
            "{}",
            &[[40.0, 40.0, 20.0], [40.0, 40.0, 2.0]],
        );
        for barrel in [false, true] {
            if barrel {
                let lid = shapes::cuboid("lid", [40.0, 40.0, 2.0]).unwrap();
                let along = Pose::turn([0.0, 90.0, 0.0]);
                let rod = round("rod", 30.0, 2.0, 0.02)
                    .placed(&Pose::shift([-15.0, 20.0, 0.8]).after(&along))
                    .unwrap();
                m.1[1] = crate::solid::Body::union(&[lid, rod])
                    .unwrap()
                    .mesh()
                    .unwrap();
            }
            let mut w = world(&m);
            w.step(2.0);
            println!(
                "lid with barrel {barrel}: {:.2}° {:?}",
                w.values()[0],
                w.notes
            );
            assert!(w.values()[0].abs() < 1.0 && !w.moving(), "{:?}", w.values());
            assert_eq!(w.notes.len(), usize::from(barrel), "{:?}", w.notes);
        }
    }

    /// The values of the joints after each of the times.
    fn runs(parts: &str, joints: &str, times: &[f64]) -> Vec<Vec<f64>> {
        let text = format!(r#"{{"schema_version": 1, "parts": [{parts}], "joints": [{joints}]}}"#);
        let model = Model::parse(&text).unwrap();
        let built = model.build(&crate::Cache::default()).unwrap();
        let meshes: Vec<Mesh> = built.into_iter().map(|b| b.mesh).collect();
        let mut w = World::new(&model, &meshes).unwrap();
        assert!(w.notes.is_empty(), "{:?}", w.notes);
        let mut now = 0.0;
        let values = times
            .iter()
            .map(|t| {
                w.step(t - now);
                now = *t;
                w.values().to_vec()
            })
            .collect();
        println!("{values:.2?}");
        assert!(w.notes.is_empty(), "{:?}", w.notes);
        values
    }

    #[test]
    fn sliding_parts_without_a_gap_move() {
        let case = |inside: &str, outside: &str| {
            format!(
                r#"{{"id": "case", "fixed": true, "shape": {{"op": "difference", "of": [{outside}, {inside}]}}}}"#
            )
        };
        let slide = |rest: &str| {
            format!(
                r#"{{"id": "s", "type": "prismatic", "parent": "case", "child": "in", {rest}}}"#
            )
        };
        for (name, inside, outside, part, joint, end) in [
            (
                "block in a shaft",
                r#"{"op": "box", "size": [20, 20, 60], "at": [0, 0, 5]}"#,
                r#"{"op": "box", "size": [40, 40, 60]}"#,
                r#"{"id": "in", "at": [0, 0, 35], "shape": {"op": "box", "size": [20, 20, 30]}}"#,
                r#""axis": [0, 0, 1]"#,
                -30.0,
            ),
            (
                "drawer",
                r#"{"op": "box", "size": [50.6, 80, 30.6], "at": [0, -5, 4.7]}"#,
                r#"{"op": "box", "size": [60, 80, 40]}"#,
                r#"{"id": "in", "at": [0, -40, 5], "shape": {"op": "box", "size": [50.6, 60, 30]}}"#,
                r#""axis": [0, 1, 0], "speed": 60"#,
                45.0,
            ),
            (
                "plunger",
                r#"{"op": "cylinder", "r": 8, "h": 60, "at": [0, 0, 5]}"#,
                r#"{"op": "cylinder", "r": 12, "h": 60}"#,
                r#"{"id": "in", "at": [0, 0, 35], "shape": {"op": "cylinder", "r": 8, "h": 20}}"#,
                r#""axis": [0, 0, 1], "speed": -20"#,
                -30.0,
            ),
        ] {
            let v = runs(
                &format!("{},{part}", case(inside, outside)),
                &slide(joint),
                &[2.0, 3.0],
            );
            for v in v {
                assert!((v[0] - end).abs() < 0.1, "{name}: {v:?} for {end}");
            }
        }
    }

    #[test]
    fn hinges_without_a_gap_turn() {
        let near = |v: &[Vec<f64>], end: &[f64]| {
            for (v, end) in v.iter().zip(end) {
                assert!((v[0] - end).abs() < 0.7, "{v:?} for {end}");
            }
        };
        // A lug flush between two ears.
        let lug = r#"{"id": "ears", "fixed": true, "shape": {"op": "union", "of": [
                {"op": "box", "size": [40, 20, 5]},
                {"op": "box", "size": [8, 16, 30], "at": [-9, 0, 5]},
                {"op": "box", "size": [8, 16, 30], "at": [9, 0, 5]},
                {"op": "cylinder", "r": 3, "h": 34, "rotate": [0, 90, 0], "at": [-17, 0, 27]}]}},
            {"id": "lug", "at": [0, 0, 27], "shape": {"op": "difference", "of": [
                {"op": "union", "of": [
                    {"op": "cylinder", "r": 7, "h": 10, "rotate": [0, 90, 0], "at": [-5, 0, 0]},
                    {"op": "box", "size": [10, 10, 45], "at": [0, 0, 2]}]},
                {"op": "cylinder", "r": 3.25, "h": 20, "rotate": [0, 90, 0], "at": [-10, 0, 0]}]}}"#;
        let hinge = |rest: &str| {
            format!(
                r#"{{"id": "h", "type": "revolute", "parent": "ears", "child": "lug", "axis": [1, 0, 0], {rest}}}"#
            )
        };
        let v = runs(lug, &hinge(r#""speed": 45"#), &[0.25, 0.5, 0.75]);
        near(&v, &[11.25, 22.5, 33.75]);
        near(&runs(lug, &hinge(r#""value": 20"#), &[2.0]), &[118.8]);

        // A lid that turns about the edge on which it lies.
        let lid = r#"{"id": "case", "fixed": true, "shape": {"op": "box", "size": [40, 40, 20]}},
            {"id": "lid", "at": [0, 0, 20], "shape": {"op": "box", "size": [40, 40, 2]}}"#;
        let edge = r#"{"id": "h", "type": "revolute", "parent": "case", "child": "lid",
            "axis": [1, 0, 0], "origin": [0, 20, 20], "speed": -45}"#;
        near(&runs(lid, edge, &[1.0, 2.0]), &[-45.0, -90.0]);

        // An arm on a pin as thick as its bore swings as with a loose one.
        let arm = |bore: f64| {
            let parts = format!(
                r#"{{"id": "post", "fixed": true, "shape": {{"op": "union", "of": [
                    {{"op": "box", "size": [10, 30, 60], "at": [0, 30, 0]}},
                    {{"op": "cylinder", "r": 3, "h": 40, "rotate": [90, 0, 0], "at": [0, 20, 50]}}]}}}},
                {{"id": "arm", "at": [0, 0, 50], "shape": {{"op": "difference", "of": [
                    {{"op": "box", "size": [12, 8, 50], "at": [0, 0, -44]}},
                    {{"op": "cylinder", "r": {bore}, "h": 20, "rotate": [90, 0, 0], "at": [0, 10, 0]}}]}}}}"#
            );
            let joint = r#"{"id": "h", "type": "revolute", "parent": "post", "child": "arm",
                "axis": [0, 1, 0], "value": 30}"#;
            runs(&parts, joint, &[1.0, 2.5])
        };
        let loose: Vec<f64> = arm(3.5).iter().map(|v| v[0]).collect();
        near(&arm(3.0), &loose);
    }

    #[test]
    fn gears_flush_on_their_plate_turn() {
        let parts = r#"{"id": "base", "fixed": true, "shape": {"op": "union", "of": [
                {"op": "box", "size": [120, 60, 5]},
                {"op": "cylinder", "r": 3, "h": 16},
                {"op": "cylinder", "r": 3, "h": 16, "at": [50, 0, 0]}]}},
            {"id": "small", "at": [0, 0, 5], "shape":
                {"op": "gear", "module": 2, "teeth": 14, "h": 8, "backlash": 0.3, "bore": 6.5}},
            {"id": "large", "at": [50, 0, 5], "shape": {"op": "gear", "module": 2, "teeth": 36,
                "h": 8, "backlash": 0.3, "bore": 6.5, "rotate": [0, 0, 5]}}"#;
        let joints = r#"{"id": "a", "type": "revolute", "parent": "base", "child": "small",
                "axis": [0, 0, 1], "speed": 90},
            {"id": "b", "type": "revolute", "parent": "base", "child": "large",
                "axis": [0, 0, 1], "follows": "a", "ratio": "-14 / 36"}"#;
        let v = &runs(parts, joints, &[1.0])[0];
        assert!((v[0] - 90.0).abs() < 0.5 && (v[1] + 35.0).abs() < 0.2);
    }

    #[test]
    fn a_gripper_closes_until_its_jaws_touch() {
        let parts = r#"{"id": "base", "fixed": true, "shape": {"op": "box", "size": [100, 40, 5]}},
            {"id": "l", "at": [-20, 0, 5.3], "shape": {"op": "box", "size": [6, 20, 30]}},
            {"id": "r", "at": [20, 0, 5.3], "shape": {"op": "box", "size": [6, 20, 30]}}"#;
        let joints = r#"{"id": "a", "type": "prismatic", "parent": "base", "child": "l",
                "axis": [1, 0, 0], "speed": 20},
            {"id": "b", "type": "prismatic", "parent": "base", "child": "r",
                "axis": [1, 0, 0], "follows": "a", "ratio": -1}"#;
        for v in runs(parts, joints, &[1.5, 3.0]) {
            assert!((v[0] - 17.0).abs() < 0.1 && (v[1] + 17.0).abs() < 0.1);
        }
    }

    #[test]
    fn motors_that_carry_each_other_keep_their_speed() {
        let block = |id: &str, at: &str| {
            format!(
                r#"{{"id": "{id}", "at": [{at}], "shape": {{"op": "box", "size": [20, 20, 10]}}}}"#
            )
        };
        let base = r#"{"id": "base", "fixed": true, "shape": {"op": "box", "size": [20, 20, 5]}}"#;
        let lift = |id: &str, parent: &str, child: &str, rest: &str| {
            format!(
                r#"{{"id": "{id}", "type": "prismatic", "parent": "{parent}", "child": "{child}",
                    "axis": [0, 0, 1], {rest}}}"#
            )
        };
        let stack = [base, &block("m", "0, 0, 40"), &block("i", "0, 0, 80")].join(",");
        let beside = [base, &block("m", "0, 0, 40"), &block("i", "60, 0, 40")].join(",");
        let first = lift("a", "base", "m", r#""speed": 10"#);
        let follows = r#""follows": "a", "ratio": 1"#;
        let arm = [
            base,
            r#"{"id": "m", "at": [0, 0, 60], "shape": {"op": "box", "size": [60, 6, 6], "at": [30, 0, 0]}}"#,
            r#"{"id": "i", "at": [60, 8, 60], "shape": {"op": "box", "size": [60, 6, 6], "at": [30, 0, 0]}}"#,
        ]
        .join(",");
        let turns = r#"{"id": "a", "type": "revolute", "parent": "base", "child": "m",
                "axis": [0, 1, 0], "origin": [0, 0, 60], "speed": -30},
            {"id": "b", "type": "revolute", "parent": "m", "child": "i",
                "axis": [0, 1, 0], "origin": [60, 0, 60], "speed": -30}"#;
        let round = r#"{"id": "base", "fixed": true, "shape": {"op": "difference", "of": [
                {"op": "cylinder", "r": 15, "h": 60}, {"op": "cylinder", "r": 13, "h": 60, "at": [0, 0, 2]}]}},
            {"id": "m", "at": [0, 0, 2], "shape": {"op": "difference", "of": [
                {"op": "cylinder", "r": 13, "h": 60}, {"op": "cylinder", "r": 11, "h": 60, "at": [0, 0, 2]}]}},
            {"id": "i", "at": [0, 0, 4], "shape": {"op": "cylinder", "r": 11, "h": 58}}"#;
        for (name, parts, joints, end) in [
            (
                "two motors",
                &stack[..],
                [&first[..], &lift("b", "m", "i", r#""speed": 10"#)].join(","),
                [10.0, 10.0],
            ),
            (
                "a follower on top",
                &stack,
                [&first[..], &lift("b", "m", "i", follows)].join(","),
                [10.0, 10.0],
            ),
            (
                "a follower beside it",
                &beside,
                [&first[..], &lift("b", "base", "i", follows)].join(","),
                [10.0, 10.0],
            ),
            (
                "a load on its limit",
                &stack,
                [&first[..], &lift("b", "m", "i", r#""limits": [0, 5]"#)].join(","),
                [10.0, 0.0],
            ),
            ("an arm", &arm, turns.to_owned(), [-30.0, -30.0]),
            (
                "a round telescope without a gap",
                round,
                [&first[..], &lift("b", "m", "i", follows)].join(","),
                [10.0, 10.0],
            ),
        ] {
            let v = &runs(parts, &joints, &[1.0])[0];
            for (v, end) in v.iter().zip(end) {
                assert!((v - end).abs() < 0.2, "{name}: {v} for {end}");
            }
        }
    }

    #[test]
    fn a_slim_taper_stops_a_slide() {
        let tan = |degrees: f64| degrees.to_radians().tan();
        for angle in [5.0, 10.0] {
            // The plug hangs 10 mm above its seat.
            let t = tan(angle);
            let parts = format!(
                r#"{{"id": "seat", "fixed": true, "shape": {{"op": "difference", "of": [
                    {{"op": "box", "size": [60, 60, 40]}},
                    {{"op": "cone", "r1": 10, "r2": {}, "h": 50}}]}}}},
                {{"id": "plug", "at": [0, 0, 20],
                    "shape": {{"op": "cone", "r1": {}, "r2": {}, "h": 20}}}}"#,
                10.0 + 50.0 * t,
                10.0 + 10.0 * t,
                10.0 + 30.0 * t
            );
            let joint = r#"{"id": "s", "type": "prismatic", "parent": "seat", "child": "plug",
                "axis": [0, 0, 1]}"#;
            // The play of the slide lets it sink a little deeper.
            let deeper = PLAY / t;
            let v = runs(&parts, joint, &[2.0])[0][0];
            assert!((v + 10.0).abs() < deeper + 0.1, "{angle}°: {v}");
        }
        let parts = format!(
            r#"{{"id": "base", "fixed": true, "shape": {{"op": "union", "of": [
                {{"op": "box", "size": [200, 60, 5], "at": [0, 0, -5]}},
                {{"op": "extrude", "h": 40, "rotate": [90, 0, 0], "at": [40, 20, 0], "sketch":
                    {{"op": "polygon", "points": [[0, 0], [20, 0], [20, {}]]}}}}]}}}},
            {{"id": "slider", "at": [-20, 0, 0], "shape": {{"op": "box", "size": [20, 10, 10]}}}}"#,
            20.0 * tan(10.0)
        );
        let joint = r#"{"id": "s", "type": "prismatic", "parent": "base", "child": "slider",
            "axis": [1, 0, 0], "speed": 40}"#;
        let v = runs(&parts, joint, &[2.0])[0][0];
        assert!((v - 50.0).abs() < 0.5, "ramp: {v}");
    }

    #[test]
    fn a_drawer_stops_on_the_case_below() {
        let parts =
            part("case", r#", "fixed": true"#) + "," + &part("drawer", r#", "at": [0, 0, 60]"#);
        let joint = r#"{"id": "s", "type": "prismatic", "parent": "case", "child": "drawer",
            "axis": [0, 0, 1]}"#;
        let m = setup(&parts, joint, "{}", &[[40.0, 40.0, 20.0], [10.0; 3]]);
        let mut w = world(&m);
        w.step(2.0);
        println!("drawer at {:.3} mm", at(&w, 1)[2]);
        assert!((at(&w, 1)[2] - 20.0).abs() < 0.1 && w.notes.is_empty());
    }

    #[test]
    fn parts_that_start_in_each_other_are_named() {
        let parts =
            part("case", r#", "fixed": true"#) + "," + &part("drawer", r#", "at": [0, 0, 5]"#);
        let joint = r#"{"id": "s", "type": "prismatic", "parent": "case", "child": "drawer",
            "axis": [0, 0, 1]}"#;
        let m = setup(&parts, joint, "{}", &[[40.0, 40.0, 20.0], [10.0; 3]]);
        assert!(world(&m).notes[0].contains("pass through each other"));
    }

    #[test]
    fn a_hollow_print_weighs_its_skin() {
        // 1.2 mm of skin on both sides make a 2 mm wall solid at any infill.
        let parts = [
            part("base", ""),
            part("tower", r#", "at": [0, 0, 2], "infill": 10"#).replace("steel", "pla"),
        ];
        let joint = r#"{"id": "g", "type": "fixed", "parent": "base", "child": "tower"}"#;
        let m = setup(
            &parts.join(","),
            joint,
            "{}",
            &[[40.0, 40.0, 2.0], [2.0, 40.0, 120.0]],
        );
        let [base, tower] = [0, 1].map(|i| {
            let s = m.1[i].solid().volume;
            s * m.0.parts[i].material.density * 1e-6
        });
        let height = (base + 62.0 * tower) / (base + tower);
        let want = (20.0 / height).atan().to_degrees();
        let found = stability(&m.0, &m.1).unwrap();
        println!("hollow tower tips at {:.2}° for {want:.2}°", found.angle);
        assert!((found.angle - want).abs() < 0.01);
        assert!((found.mass / (base + tower) - 1.0).abs() < 1e-9);
        assert!((world(&m).mass(1).unwrap() / found.mass - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_shaft_without_clearance_does_not_jam() {
        let parts = [
            part("base", r#", "fixed": true"#),
            part("shaft", ""),
            part("knob", r#", "at": [0, 0, 30]"#),
        ];
        let joints = r#"{"id": "turn", "type": "revolute", "parent": "base", "child": "knob",
              "speed": 90},
            {"id": "glue", "type": "fixed", "parent": "knob", "child": "shaft"}"#;
        let sizes = [[40.0, 40.0, 20.0], [6.0, 6.0, 30.0], [10.0; 3]];
        let mut m = setup(&parts.join(","), joints, "{}", &sizes);
        m.1[1] = round("shaft", 30.0, 3.0, 0.02).mesh().unwrap();
        let mut w = world(&m);
        assert!(
            w.notes[0].starts_with("\"base\" and \"shaft\" overlap"),
            "{:?}",
            w.notes
        );
        w.step(1.0);
        assert!((w.values()[0] - 90.0).abs() < 1.0);
    }
}
