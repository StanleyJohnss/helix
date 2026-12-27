//! A quick linear elastic estimate of one part under load.
//!
//! The part is cut into a regular grid of 8-node bricks. Bricks that the
//! surface crosses are integrated exactly over the material in them, so walls
//! need not follow the grid. Internal bending modes let a wall bend with one or
//! two bricks across it. Supports are stiff springs on the held surface.
//! Conjugate gradients with a multigrid cycle solve the system; the matrices
//! of the coarse grids are the exact projections of the finest one, and the
//! first grid that is cheap to factor is solved directly.
//!
//! Infill counts as an even foam: E·s² and strength·s^1.5 for a printed share
//! s (Gibson and Ashby, open cells). The solid skin of a print is left out, so
//! a real print is stiffer and stronger than this.
use crate::{
    blend,
    mesh::{Bounds, Mesh, V, add, cross, dot, mul, norm, sub, unit},
    model::{self, Material, Region},
};
use anyhow::{Result, ensure};
use rapier3d_f64::parry::{
    math::Vector,
    query::{Ray, RayCast},
    shape::TriMesh,
};
use rayon::prelude::*;
use serde::Serialize;
use std::{
    collections::HashMap,
    ops::{AddAssign, Mul, Sub},
    sync::Arc,
    time::Instant,
};

/// Bricks with material in an automatic grid, and in any grid.
const AUTO: f64 = 60_000.0;
const MOST: f64 = 600_000.0;
/// Bricks in the box around the part.
const BOX: f64 = 16e6;
/// A brick with less material than this share is left out.
const LEAST: f64 = 1e-3;
/// Support springs per area, in units of E / brick size.
const HOLD: f64 = 100.0;
/// Share of a full brick added to a cut one. Slivers of material would
/// otherwise double the steps; the deflection changes by under 0.1 %.
const FILL: f64 = 1e-3;
const RESIDUAL: f64 = 1e-6;
/// Error of the solution in the energy norm.
const LEFT: f64 = 1e-4;
/// A wall that does not follow the grid needs this many bricks across it for
/// an error under 10 %.
const SLANTED: f64 = 6.0;
/// Multiplications to factor a grid at most.
const DIRECT: f64 = 1e9;
const ITERATIONS: usize = 400;
/// The least printed share that is computed with.
pub const FOAM: f64 = 0.05;
const NONE: u32 = u32::MAX;

#[derive(Clone, Debug, Default, Serialize)]
pub struct Peak {
    /// Von Mises, MPa.
    pub stress: f64,
    pub at: V,
    pub face: String,
}

#[derive(Clone, Debug, Default)]
pub struct Estimate {
    /// The surface with extra vertices, so that a flat face can show a field.
    /// The first vertices are those of the input.
    pub mesh: Mesh,
    /// Von Mises stress at each vertex of `mesh`, MPa.
    pub stress: Vec<f32>,
    /// Displacement of each vertex, mm.
    pub moved: Vec<V>,
    /// The highest stress further than two bricks from a support. An ideal
    /// clamp has an infinite stress at its rim, so `raw` grows with every
    /// finer grid and says little.
    pub peak: Peak,
    /// The highest stress anywhere.
    pub raw: Peak,
    /// Strength, less the infill, over `peak`.
    pub safety: f64,
    pub deflection: f64,
    pub deflection_at: V,
    /// Newtons applied, and what the supports answer.
    pub load: V,
    pub reaction: V,
    /// Work of the loads over twice the stored energy; 1 when solved.
    pub balance: f64,
    pub cells: usize,
    /// Size of a brick, mm.
    pub cell: V,
    /// The thinnest wall found, mm.
    pub wall: Option<f64>,
    pub volume: f64,
    pub iterations: usize,
    pub residual: f64,
    pub milliseconds: f64,
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------- the brick

type Moments = [f64; 27];
const ALL: usize = 33;

/// Corner `c` lies at the upper end of axis `i` when bit `i` is set. Bits name
/// the products of ξ, η and ζ in the same way.
fn sign(c: usize, i: usize) -> f64 {
    if c >> i & 1 == 1 { 1.0 } else { -1.0 }
}

fn shape(x: V) -> [f64; 8] {
    std::array::from_fn(|c| {
        (0..3)
            .map(|i| (1.0 + sign(c, i) * x[i]) / 2.0)
            .product::<f64>()
    })
}

/// The product number of ξ^a η^b ζ^c.
fn power(m: usize) -> usize {
    (m & 1) + 3 * (m >> 1 & 1) + 9 * (m >> 2 & 1)
}

fn monomials(x: V) -> [f64; 8] {
    std::array::from_fn(|m| {
        (0..3)
            .map(|i| if m >> i & 1 == 1 { x[i] } else { 1.0 })
            .product()
    })
}

/// Strain and stiffness of a brick at E = 1. 24 corner displacements, then
/// 9 internal ones: 1 - ξ², 1 - η² and 1 - ζ² in each direction.
struct Brick {
    /// Strain = Σ monomial · d[monomial] · unknowns.
    d: Vec<[[f64; ALL]; 6]>,
    c: [[f64; 6]; 6],
    /// Stiffness = Σ moment · table, rows of the upper triangle.
    tables: Vec<Vec<f64>>,
    jacobian: f64,
}

/// How the inside of a brick follows its corners.
struct Inner {
    /// Internal displacements from those of the corners.
    from: [[f64; 24]; 9],
    /// Mean of ξ, η, ζ over the material.
    mean: V,
}

impl Brick {
    fn new(h: V, poisson: f64) -> Self {
        let mut d = vec![[[0.0; ALL]; 6]; 8];
        let mut put = |m: usize, axis: usize, col: usize, comp: usize, v: f64| {
            let row = match (axis, comp) {
                (a, b) if a == b => a,
                (0, 1) | (1, 0) => 3,
                (1, 2) | (2, 1) => 4,
                _ => 5,
            };
            d[m][row][col + comp] += v;
        };
        for (axis, h) in h.into_iter().enumerate() {
            for comp in 0..3 {
                for c in 0..8 {
                    for m in (0..8).filter(|m| m >> axis & 1 == 0) {
                        let signs: f64 = (0..3)
                            .filter(|&i| m >> i & 1 == 1 || i == axis)
                            .map(|i| sign(c, i))
                            .product();
                        put(m, axis, 3 * c, comp, signs / 4.0 / h);
                    }
                }
                put(1 << axis, axis, 24 + 3 * axis, comp, -4.0 / h);
            }
        }
        let mu = 1.0 / (2.0 * (1.0 + poisson));
        let lambda = poisson / ((1.0 + poisson) * (1.0 - 2.0 * poisson));
        let mut c = [[0.0; 6]; 6];
        for i in 0..3 {
            c[i][..3].fill(lambda);
            c[i][i] += 2.0 * mu;
            c[i + 3][i + 3] = mu;
        }
        let jacobian = h[0] * h[1] * h[2] / 8.0;
        let mut tables = vec![vec![0.0; ALL * ALL]; 27];
        for m in 0..8 {
            for n in 0..8 {
                let table = &mut tables[power(m) + power(n)];
                for r in 0..ALL {
                    for s in r..ALL {
                        for i in 0..6 {
                            for j in 0..6 {
                                table[r * ALL + s] += jacobian * d[m][i][r] * c[i][j] * d[n][j][s];
                            }
                        }
                    }
                }
            }
        }
        Self {
            d,
            c,
            tables,
            jacobian,
        }
    }

    fn stiffness(&self, m: &Moments) -> ([f64; 576], Inner) {
        let mut k = vec![0.0; ALL * ALL];
        for (m, table) in m.iter().zip(&self.tables) {
            for (k, t) in k.iter_mut().zip(table) {
                *k += m * t;
            }
        }
        // The internal modes must do no work in a uniform stress, whatever the
        // shape of the material: take their mean strain away.
        let mean = [m[1] / m[0], m[3] / m[0], m[9] / m[0]];
        let mut strain = [[0.0; 24]; 6];
        for (n, d) in self.d.iter().enumerate() {
            for (row, d) in strain.iter_mut().zip(d) {
                for (s, d) in row.iter_mut().zip(d) {
                    *s += m[power(n)] * d;
                }
            }
        }
        let mut lift = [[0.0; 9]; 6];
        for (p, mean) in mean.iter().enumerate() {
            for (row, d) in lift.iter_mut().zip(&self.d[1 << p]) {
                for (l, d) in row.iter_mut().zip(&d[24..]) {
                    *l += mean * d;
                }
            }
        }
        let pull: [[f64; 9]; 6] = std::array::from_fn(|i| {
            std::array::from_fn(|a| (0..6).map(|j| self.c[i][j] * lift[j][a]).sum())
        });
        let mut ua = [[0.0; 9]; 24];
        for (r, row) in ua.iter_mut().enumerate() {
            for (a, v) in row.iter_mut().enumerate() {
                *v = k[r * ALL + 24 + a]
                    - self.jacobian * (0..6).map(|i| strain[i][r] * pull[i][a]).sum::<f64>();
            }
        }
        let mut aa = [[0.0; 9]; 9];
        for a in 0..9 {
            for b in a..9 {
                aa[a][b] = k[(24 + a) * ALL + 24 + b]
                    - self.jacobian * m[0] * (0..6).map(|i| lift[i][a] * pull[i][b]).sum::<f64>();
                aa[b][a] = aa[a][b];
            }
        }
        // inner = -aa⁻¹ uaᵀ. A sliver may not feel some modes: they stay zero.
        let scale = self.tables[2][24 * ALL + 24].abs().max(1e-300);
        let floor = 1e-7 * scale * m[0];
        for a in 0..9 {
            aa[a][a] += floor;
            for b in 0..a {
                let s: f64 = (0..b).map(|c| aa[a][c] * aa[b][c] * aa[c][c]).sum();
                aa[a][b] = (aa[a][b] - s) / aa[b][b];
                aa[a][a] -= aa[a][b].powi(2) * aa[b][b];
            }
            aa[a][a] = aa[a][a].max(floor);
        }
        let mut inner = [[0.0; 24]; 9];
        for r in 0..24 {
            let mut x: [f64; 9] = std::array::from_fn(|a| -ua[r][a]);
            for a in 0..9 {
                for b in 0..a {
                    x[a] -= aa[a][b] * x[b];
                }
            }
            for a in (0..9).rev() {
                x[a] /= aa[a][a];
                for b in a + 1..9 {
                    x[a] -= aa[b][a] * x[b];
                }
            }
            for a in 0..9 {
                inner[a][r] = x[a];
            }
        }
        let mut out = [0.0; 576];
        for r in 0..24 {
            for s in r..24 {
                let v = k[r * ALL + s] + (0..9).map(|a| ua[r][a] * inner[a][s]).sum::<f64>();
                out[r * 24 + s] = v;
                out[s * 24 + r] = v;
            }
        }
        (out, Inner { from: inner, mean })
    }

    fn stress(&self, inner: &Inner, u: &[f64; 24], x: V) -> [f64; 6] {
        let mut all = [0.0; ALL];
        all[..24].copy_from_slice(u);
        for (a, row) in all[24..].iter_mut().zip(&inner.from) {
            *a = row.iter().zip(u).map(|(k, u)| k * u).sum();
        }
        let (at, mean) = (monomials(x), inner.mean);
        let mut strain = [0.0; 6];
        for (m, d) in self.d.iter().enumerate() {
            let bend = match m {
                1 => at[1] - mean[0],
                2 => at[2] - mean[1],
                4 => at[4] - mean[2],
                _ => 0.0,
            };
            for (s, row) in strain.iter_mut().zip(d) {
                *s += at[m] * row[..24].iter().zip(u).map(|(d, u)| d * u).sum::<f64>()
                    + bend
                        * row[24..]
                            .iter()
                            .zip(&all[24..])
                            .map(|(d, a)| d * a)
                            .sum::<f64>();
            }
        }
        std::array::from_fn(|i| (0..6).map(|j| self.c[i][j] * strain[j]).sum())
    }
}

/// The moments of a brick full of material.
fn full() -> Moments {
    let one = [2.0, 0.0, 2.0 / 3.0];
    std::array::from_fn(|i| one[i % 3] * one[i / 3 % 3] * one[i / 9])
}

// ----------------------------------------------------------------- the grid

#[derive(Clone, Copy)]
struct Grid {
    n: [usize; 3],
    h: V,
    origin: V,
}

impl Grid {
    /// The part's box holds a whole number of bricks, so its outer flat faces
    /// lie on the grid.
    fn new(b: &Bounds, h: f64) -> Self {
        let size = b.size();
        let n = size.map(|s| ((s / h - 0.25).ceil() as usize).max(1));
        Self {
            n,
            h: [0, 1, 2].map(|i| size[i] / n[i] as f64),
            origin: b.min,
        }
    }
    /// In bricks from the corner of the box.
    fn to(&self, p: V) -> V {
        [0, 1, 2].map(|i| (p[i] - self.origin[i]) / self.h[i])
    }
    fn index(&self, c: [usize; 3]) -> usize {
        (c[0] * self.n[1] + c[1]) * self.n[2] + c[2]
    }
    fn total(&self) -> usize {
        self.n.iter().product()
    }
    fn cell(&self, g: V) -> [usize; 3] {
        [0, 1, 2].map(|i| (g[i].max(0.0) as usize).min(self.n[i] - 1))
    }
    /// The bricks from `c - r` to `c + r`.
    fn around(&self, c: [usize; 3], r: usize) -> impl Iterator<Item = [usize; 3]> + use<> {
        let range = |i: usize| c[i].saturating_sub(r)..(c[i] + r + 1).min(self.n[i]);
        let (x, y, z) = (range(0), range(1), range(2));
        x.flat_map(move |i| {
            let z = z.clone();
            y.clone()
                .flat_map(move |j| z.clone().map(move |k| [i, j, k]))
        })
    }
}

/// The part of a polygon on one side of `axis = at`.
fn clip(p: &[V], axis: usize, at: f64, above: bool, out: &mut Vec<V>) {
    out.clear();
    let side = |v: &V| if above { v[axis] - at } else { at - v[axis] };
    for (i, b) in p.iter().enumerate() {
        let a = &p[(i + p.len() - 1) % p.len()];
        let (da, db) = (side(a), side(b));
        if (da < 0.0) != (db < 0.0) {
            let mut c = add(*a, mul(sub(*b, *a), da / (da - db)));
            c[axis] = at;
            out.push(c);
        }
        if db >= 0.0 {
            out.push(*b);
        }
    }
}

/// Calls `f` with the slice number and the polygon in each slice along `axis`.
fn slices(p: &[V], axis: usize, n: usize, mut f: impl FnMut(usize, &[V])) {
    let (low, high) = p.iter().fold((f64::MAX, f64::MIN), |(l, h), v| {
        (l.min(v[axis]), h.max(v[axis]))
    });
    let slot = |v: f64| (v.max(0.0) as usize).min(n - 1);
    let (from, to) = (slot(low), slot(high));
    if from == to {
        return f(from, p);
    }
    let (mut a, mut b) = (vec![], vec![]);
    for k in from..=to {
        clip(p, axis, k as f64, true, &mut a);
        if k < to {
            clip(&a, axis, k as f64 + 1.0, false, &mut b);
        } else {
            std::mem::swap(&mut a, &mut b);
        }
        if b.len() > 2 {
            f(k, &b);
        }
    }
}

/// Points (r, s) and weights on the triangle 0 ≤ s ≤ r ≤ 1, from 4 × 4 Gauss.
fn rule() -> [(f64, f64, f64); 16] {
    let x = [0.861136311594052_6, 0.339981043584856_3];
    let w = [0.347854845137453_85, 0.652145154862546_1];
    let g = [(-x[0], w[0]), (-x[1], w[1]), (x[1], w[1]), (x[0], w[0])]
        .map(|(x, w)| ((x + 1.0) / 2.0, w / 2.0));
    std::array::from_fn(|i| {
        let ((r, a), (s, b)) = (g[i / 4], g[i % 4]);
        (r, r * s, a * b * r)
    })
}

/// Points of a polygon with their share of twice its area, by triangle fan.
fn spread(p: &[V], rule: &[(f64, f64, f64)], mut f: impl FnMut(V, f64, V)) {
    for i in 1..p.len() - 1 {
        let (u, v) = (sub(p[i], p[0]), sub(p[i + 1], p[i]));
        let span = cross(u, v);
        for (r, s, w) in rule {
            f(add(p[0], add(mul(u, *r), mul(v, *s))), *w, span);
        }
    }
}

struct Cells {
    at: Vec<[usize; 3]>,
    /// `None` for a full brick.
    cut: Vec<Option<Box<Moments>>>,
    share: Vec<f64>,
}

/// Integrates over the material in every brick by the divergence theorem along
/// z: a piece of the surface closes the column below it. No ray has to hit or
/// miss an edge, so any closed surface works.
fn voxels(mesh: &Mesh, grid: &Grid) -> Result<Cells> {
    let points: Vec<V> = mesh.positions.iter().map(|&p| grid.to(p)).collect();
    let mut slabs: Vec<Vec<u32>> = vec![vec![]; grid.n[0]];
    for (t, tri) in mesh.triangles.iter().enumerate() {
        let x = tri.map(|i| points[i as usize][0]);
        let slot = |v: f64| (v.max(0.0) as usize).min(grid.n[0] - 1);
        let from = slot(x[0].min(x[1]).min(x[2]));
        for slab in &mut slabs[from..=slot(x[0].max(x[1]).max(x[2]))] {
            slab.push(t as u32);
        }
    }
    let (rule, whole) = (rule(), full());
    let [_, ny, nz] = grid.n;
    type Slab = (Vec<([usize; 3], Option<Box<Moments>>, f64)>, f64);
    let slabs: Vec<Slab> = slabs
        .par_iter()
        .enumerate()
        .map(|(i, list)| {
            let mut slot = vec![NONE; ny * nz];
            let mut cut: Vec<Moments> = vec![];
            let mut down = vec![[0.0; 9]; ny * nz];
            let (mut a, mut b) = (vec![], vec![]);
            for &t in list {
                let tri = mesh.triangles[t as usize].map(|v| points[v as usize]);
                clip(&tri, 0, i as f64, true, &mut a);
                clip(&a, 0, i as f64 + 1.0, false, &mut b);
                if b.len() < 3 {
                    continue;
                }
                slices(&b, 1, ny, |j, p| {
                    slices(p, 2, nz, |k, p| {
                        let at = j * nz + k;
                        if slot[at] == NONE {
                            slot[at] = cut.len() as u32;
                            cut.push([0.0; 27]);
                        }
                        let (cut, down) = (&mut cut[slot[at] as usize], &mut down[at]);
                        let corner = [i as f64, j as f64, k as f64];
                        spread(p, &rule, |p, w, span| {
                            let x = [0, 1, 2].map(|i| 2.0 * (p[i] - corner[i]) - 1.0);
                            let w = 4.0 * w * span[2];
                            let up = [
                                x[2] + 1.0,
                                (x[2] * x[2] - 1.0) / 2.0,
                                (x[2] * x[2] * x[2] + 1.0) / 3.0,
                            ];
                            let mut wy = w;
                            for b in 0..3 {
                                let mut wx = wy;
                                for a in 0..3 {
                                    down[a + 3 * b] += wx;
                                    for c in 0..3 {
                                        cut[a + 3 * b + 9 * c] += wx * up[c];
                                    }
                                    wx *= x[0];
                                }
                                wy *= x[1];
                            }
                        });
                    });
                });
            }
            let (mut out, mut leak) = (vec![], 0.0f64);
            for j in 0..ny {
                let mut above = [0.0; 9];
                for k in (0..nz).rev() {
                    let at = j * nz + k;
                    let own = (slot[at] != NONE).then(|| &cut[slot[at] as usize]);
                    let m: Moments = std::array::from_fn(|n| {
                        own.map_or(0.0, |c| c[n]) + above[n % 9] * [2.0, 0.0, 2.0 / 3.0][n / 9]
                    });
                    let share = m[0] / 8.0;
                    if share > 1.0 - 1e-6 {
                        out.push(([i, j, k], None, 1.0));
                    } else if share > LEAST {
                        let mix = |(m, f): (f64, f64)| m * (1.0 - FILL) + f * FILL;
                        let m = std::array::from_fn(|n| mix((m[n], whole[n])));
                        out.push(([i, j, k], Some(Box::new(m)), share));
                    }
                    for (a, d) in above.iter_mut().zip(&down[at]) {
                        *a += d;
                    }
                }
                leak = leak.max(above[0].abs());
            }
            (out, leak)
        })
        .collect();
    ensure!(
        slabs.iter().all(|s| s.1 < 1e-6),
        "The surface of the part is not closed, so its inside is unknown."
    );
    let mut cells = Cells {
        at: vec![],
        cut: vec![],
        share: vec![],
    };
    for (at, cut, share) in slabs.into_iter().flat_map(|s| s.0) {
        cells.at.push(at);
        cells.cut.push(cut);
        cells.share.push(share);
    }
    Ok(cells)
}

// ------------------------------------------------------------- the regions

/// A point of a region: position in bricks, area or volume, brick.
struct Point {
    at: V,
    weight: f64,
    cell: usize,
}

struct Lookup<'a> {
    mesh: &'a Mesh,
    grid: Grid,
    /// From a place in the box to a brick with material.
    map: Vec<u32>,
    cells: &'a Cells,
}

impl Lookup<'_> {
    fn get(&self, c: [usize; 3]) -> Option<usize> {
        let i = self.map[self.grid.index(c)];
        (i != NONE).then_some(i as usize)
    }

    /// The brick at a point of the surface, or the nearest one beside it.
    fn near(&self, g: V) -> Option<usize> {
        let c = self.grid.cell(g);
        self.get(c).or_else(|| {
            self.grid
                .around(c, 1)
                .filter_map(|c| {
                    let middle = c.map(|v| v as f64 + 0.5);
                    Some((norm(sub(middle, g)), self.get(c)?))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|n| n.1)
        })
    }

    fn local(&self, cell: usize, g: V) -> V {
        let c = self.cells.at[cell];
        [0, 1, 2].map(|i| 2.0 * (g[i] - c[i] as f64) - 1.0)
    }

    /// The surface inside a region, or the material there when the region
    /// lies below the surface.
    fn region(&self, region: &Region) -> Result<Vec<Point>> {
        let (mesh, grid) = (self.mesh, &self.grid);
        let mut faces = vec![true; mesh.faces.len()];
        if let Region::Face(label) = region {
            let one = mesh.find(label);
            for (i, (on, f)) in faces.iter_mut().zip(&mesh.faces).enumerate() {
                *on = one.map_or_else(|| blend::names(&f.label, label), |one| one as usize == i);
            }
            ensure!(faces.contains(&true), "There is no face \"{label}\". {}", {
                let mut known: Vec<_> = mesh.faces.iter().map(|f| f.label.as_str()).collect();
                known.truncate(20);
                format!("Faces: {}.", known.join(", "))
            });
        }
        // Rounding must not lose a face that lies on the side of a box.
        let slack = 1e-6 * norm(mesh.bounds().size());
        let rule = rule();
        let mut out = vec![];
        let mut take = |p: &[V]| {
            let p: Vec<V> = p.iter().map(|&p| grid.to(p)).collect();
            slices(&p, 0, grid.n[0], |_, p| {
                slices(p, 1, grid.n[1], |_, p| {
                    slices(p, 2, grid.n[2], |_, p| {
                        spread(p, &rule, |at, w, span| {
                            // A face may lie between two bricks: step inside.
                            let area = [
                                span[0] * grid.h[1] * grid.h[2],
                                span[1] * grid.h[2] * grid.h[0],
                                span[2] * grid.h[0] * grid.h[1],
                            ];
                            let inside = sub(at, mul(unit(span), 1e-6));
                            if let Some(cell) = self.near(inside) {
                                out.push(Point {
                                    at,
                                    weight: w * norm(area),
                                    cell,
                                });
                            }
                        });
                    });
                });
            });
        };
        for t in 0..mesh.triangles.len() {
            if mesh.face.get(t).is_some_and(|&f| !faces[f as usize]) {
                continue;
            }
            let mut p = mesh.corners(t).to_vec();
            match region {
                Region::Face(_) => take(&p),
                Region::Box([low, high]) => {
                    let mut q = vec![];
                    for i in 0..3 {
                        clip(&p, i, low[i] - slack, true, &mut q);
                        clip(&q, i, high[i] + slack, false, &mut p);
                        if p.len() < 3 {
                            break;
                        }
                    }
                    if p.len() > 2 {
                        take(&p);
                    }
                }
                Region::Sphere(center, r) => ball([p[0], p[1], p[2]], *center, *r, 0, &mut take),
            }
        }
        if out.is_empty() {
            let inside = |p: V| match region {
                Region::Face(_) => false,
                Region::Box([a, b]) => (0..3).all(|i| a[i] <= p[i] && p[i] <= b[i]),
                Region::Sphere(c, r) => norm(sub(p, *c)) <= *r,
            };
            for (cell, c) in self.cells.at.iter().enumerate() {
                for part in 0..64 {
                    let step = [part % 4, part / 4 % 4, part / 16];
                    let at = [0, 1, 2].map(|i| c[i] as f64 + (step[i] as f64 + 0.5) / 4.0);
                    let p = [0, 1, 2].map(|i| grid.origin[i] + at[i] * grid.h[i]);
                    if inside(p) {
                        let weight = self.cells.share[cell] / 64.0;
                        out.push(Point { at, weight, cell });
                    }
                }
            }
        }
        Ok(out)
    }
}

/// Splits a triangle until each piece is inside or outside the sphere.
fn ball(t: [V; 3], center: V, r: f64, depth: usize, take: &mut impl FnMut(&[V])) {
    let middle = mul(add(add(t[0], t[1]), t[2]), 1.0 / 3.0);
    let reach = t.iter().map(|&p| norm(sub(p, middle))).fold(0.0, f64::max);
    if t.iter().all(|&p| norm(sub(p, center)) <= r) {
        take(&t);
    } else if reach < r / 16.0 || depth > 12 {
        if norm(sub(middle, center)) <= r {
            take(&t);
        }
    } else if gap(center, &t) <= r {
        let m = [0, 1, 2].map(|i| mul(add(t[i], t[(i + 1) % 3]), 0.5));
        for t in [
            [t[0], m[0], m[2]],
            [m[0], t[1], m[1]],
            [m[2], m[1], t[2]],
            m,
        ] {
            ball(t, center, r, depth + 1, take);
        }
    }
}

/// From a point to a triangle.
fn gap(p: V, t: &[V; 3]) -> f64 {
    let n = unit(cross(sub(t[1], t[0]), sub(t[2], t[0])));
    let inside = (0..3).all(|i| {
        let side = sub(t[(i + 1) % 3], t[i]);
        dot(cross(side, sub(p, t[i])), n) >= 0.0
    });
    if inside && norm(n) > 0.5 {
        return dot(sub(p, t[0]), n).abs();
    }
    (0..3)
        .map(|i| {
            let side = sub(t[(i + 1) % 3], t[i]);
            let along = dot(sub(p, t[i]), side) / dot(side, side).max(1e-300);
            norm(sub(p, add(t[i], mul(side, along.clamp(0.0, 1.0)))))
        })
        .fold(f64::MAX, f64::min)
}

// ------------------------------------------------------------- the solver

type Block<T> = [T; 576];

/// Bricks, the matrices they share, and how their nodes connect.
struct Frame {
    cells: Vec<[u32; 8]>,
    /// The matrix of each brick. Many share one.
    which: Vec<u32>,
    /// Whether springs of a support are in a matrix.
    held: Vec<bool>,
    /// For each node its bricks, as brick · 8 + corner.
    links: Vec<[u32; 8]>,
}

/// One grid of the multigrid cycle. Single precision is enough here: the cycle
/// only proposes a direction, and the true forces are taken in double.
struct Level {
    frame: Arc<Frame>,
    blocks: Vec<Block<f32>>,
    /// Inverses of the 3 × 3 diagonal blocks.
    inverse: Vec<[f32; 9]>,
    /// Not under the highest eigenvalue: the cycle would grow the stiffest
    /// motions instead of damping them, and the solver would break down.
    top: f32,
    /// For each node of the next grid, the nodes here at offsets -1, 0, 1.
    fine: Vec<[u32; 27]>,
    /// For each node here, up to 8 nodes of the next grid.
    coarse: Vec<[u32; 8]>,
}

trait Number:
    Copy + Send + Sync + Default + AddAssign + Sub<Output = Self> + Mul<Output = Self>
{
}
impl Number for f32 {}
impl Number for f64 {}

fn times<T: Number>(k: &Block<T>, u: &[T; 24]) -> [T; 24] {
    let mut f = [T::default(); 24];
    for (row, u) in k.as_chunks::<24>().0.iter().zip(u) {
        for (f, k) in f.iter_mut().zip(row) {
            *f += *k * *u;
        }
    }
    f
}

const CHUNK: usize = 1024;

fn number(nodes: &mut [u32]) -> usize {
    let mut n = 0;
    for v in nodes.iter_mut().filter(|v| **v != NONE) {
        *v = n;
        n += 1;
    }
    n as usize
}

/// Numbers the nodes of `cells` in a grid of `n` bricks.
fn nodes(at: &[[usize; 3]], n: [usize; 3]) -> (Vec<[u32; 8]>, Vec<u32>, usize) {
    let (sy, sz) = (n[1] + 1, n[2] + 1);
    let corner = |c: &[usize; 3], k: usize| {
        ((c[0] + (k & 1)) * sy + c[1] + (k >> 1 & 1)) * sz + c[2] + (k >> 2)
    };
    let mut map = vec![NONE; (n[0] + 1) * sy * sz];
    for c in at {
        for k in 0..8 {
            map[corner(c, k)] = 0;
        }
    }
    let count = number(&mut map);
    let cells = at
        .iter()
        .map(|c| std::array::from_fn(|k| map[corner(c, k)]))
        .collect();
    (cells, map, count)
}

impl Frame {
    fn new(cells: Vec<[u32; 8]>, count: usize, which: Vec<u32>, held: Vec<bool>) -> Self {
        let mut links = vec![[NONE; 8]; count];
        for (i, c) in cells.iter().enumerate() {
            for (k, &n) in c.iter().enumerate() {
                // A node is corner k of one brick at most.
                links[n as usize][k] = (i * 8 + k) as u32;
            }
        }
        Self {
            cells,
            which,
            held,
            links,
        }
    }

    fn apply<T: Number>(&self, blocks: &[Block<T>], x: &[T], y: &mut [T]) {
        let x = x.as_chunks::<3>().0;
        let mut parts = vec![[T::default(); 24]; self.cells.len()];
        parts
            .par_chunks_mut(CHUNK)
            .enumerate()
            .for_each(|(chunk, parts)| {
                for (i, part) in parts.iter_mut().enumerate() {
                    let i = chunk * CHUNK + i;
                    let c = &self.cells[i];
                    // A brick feels differences only. Rounding of the common
                    // motion would otherwise look like strain.
                    let block = self.which[i] as usize;
                    let base = if self.held[block] {
                        [T::default(); 3]
                    } else {
                        x[c[0] as usize]
                    };
                    let mut u = [T::default(); 24];
                    for (u, &n) in u.as_chunks_mut::<3>().0.iter_mut().zip(c) {
                        for ((u, x), b) in u.iter_mut().zip(x[n as usize]).zip(base) {
                            *u = x - b;
                        }
                    }
                    *part = times(&blocks[block], &u);
                }
            });
        y.par_chunks_mut(3 * CHUNK)
            .zip(self.links.par_chunks(CHUNK))
            .for_each(|(y, links)| {
                for (y, links) in y.as_chunks_mut::<3>().0.iter_mut().zip(links) {
                    *y = [T::default(); 3];
                    for &l in links.iter().filter(|l| **l != NONE) {
                        let part = &parts[l as usize / 8];
                        for (i, y) in y.iter_mut().enumerate() {
                            *y += part[3 * (l as usize % 8) + i];
                        }
                    }
                }
            });
    }
}

impl Level {
    fn new(frame: Arc<Frame>, blocks: &[Block<f64>]) -> Self {
        let inverse = frame
            .links
            .par_iter()
            .map(|links| {
                let mut d = [[0.0f64; 3]; 3];
                for &l in links.iter().filter(|l| **l != NONE) {
                    let (cell, k) = (l as usize / 8, l as usize % 8);
                    let block = &blocks[frame.which[cell] as usize];
                    for i in 0..3 {
                        for j in 0..3 {
                            d[i][j] += block[(3 * k + i) * 24 + 3 * k + j];
                        }
                    }
                }
                let rows = [cross(d[1], d[2]), cross(d[2], d[0]), cross(d[0], d[1])];
                let det = dot(d[0], rows[0]);
                std::array::from_fn(|i| {
                    if det > 0.0 {
                        (rows[i % 3][i / 3] / det) as f32
                    } else {
                        0.0
                    }
                })
            })
            .collect();
        let mut out = Self {
            frame,
            blocks: blocks.par_iter().map(|b| b.map(|v| v as f32)).collect(),
            inverse,
            top: 1.0,
            fine: vec![],
            coarse: vec![],
        };
        // The power steps end up to 10 % low.
        out.top = 1.25 * out.highest();
        out
    }

    fn apply(&self, x: &[f32], y: &mut [f32]) {
        self.frame.apply(&self.blocks, x, y);
    }

    fn precondition(&self, r: &[f32], out: &mut [f32]) {
        out.par_chunks_mut(3 * CHUNK)
            .zip(r.par_chunks(3 * CHUNK))
            .zip(self.inverse.par_chunks(CHUNK))
            .for_each(|((out, r), inverse)| {
                let r = r.as_chunks::<3>().0;
                for ((out, r), m) in out.as_chunks_mut::<3>().0.iter_mut().zip(r).zip(inverse) {
                    *out = std::array::from_fn(|i| {
                        m[3 * i] * r[0] + m[3 * i + 1] * r[1] + m[3 * i + 2] * r[2]
                    });
                }
            });
    }

    /// The highest eigenvalue of the preconditioned matrix, by power steps.
    fn highest(&self) -> f32 {
        let n = 3 * self.frame.links.len();
        let (mut x, mut y) = (vec![0.0f32; n], vec![0.0; n]);
        // Any start without a pattern will do.
        let mut z: Vec<f32> = (0..n as u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 16) as f32 / 65536.0 - 0.5)
            .collect();
        let size = |z: &[f32]| z.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-30);
        for _ in 0..20 {
            let by = 1.0 / size(&z);
            each(&mut x, (&z, &z), |_, z, _| z * by);
            self.apply(&x, &mut y);
            self.precondition(&y, &mut z);
        }
        size(&z)
    }

    /// Chebyshev smoothing over the upper part of the spectrum. `x` starts at
    /// zero when `fresh`.
    fn smooth(&self, b: &[f32], x: &mut [f32], fresh: bool, w: &mut Work) {
        let (high, low) = (self.top, self.top / 10.0);
        let (theta, delta) = ((high + low) / 2.0, (high - low) / 2.0);
        let mut rho = delta / theta;
        if fresh {
            w.r.copy_from_slice(b);
        } else {
            self.apply(x, &mut w.q);
            each(&mut w.r, (b, &w.q), |_, b, q| b - q);
        }
        self.precondition(&w.r, &mut w.z);
        each(&mut w.d, (&w.z, &w.z), |_, z, _| z / theta);
        for step in 0..STEPS {
            each(x, (&w.d, &w.d), |x, d, _| x + d);
            if step + 1 == STEPS {
                break;
            }
            self.apply(&w.d, &mut w.q);
            each(&mut w.r, (&w.q, &w.q), |r, q, _| r - q);
            self.precondition(&w.r, &mut w.z);
            let next = 1.0 / (2.0 * theta / delta - rho);
            let (keep, take) = (next * rho, 2.0 * next / delta);
            each(&mut w.d, (&w.z, &w.z), |d, z, _| keep * d + take * z);
            rho = next;
        }
    }
}

const STEPS: usize = 2;

fn each<T: Number>(out: &mut [T], from: (&[T], &[T]), f: impl Fn(T, T, T) -> T + Sync) {
    out.par_chunks_mut(3 * CHUNK)
        .zip(from.0.par_chunks(3 * CHUNK))
        .zip(from.1.par_chunks(3 * CHUNK))
        .for_each(|((o, a), b)| {
            for ((o, a), b) in o.iter_mut().zip(a).zip(b) {
                *o = f(*o, *a, *b);
            }
        });
}

/// Summed in fixed chunks, so that the number of threads does not matter.
fn product(a: &[f64], b: &[f64]) -> f64 {
    let sums: Vec<f64> = a
        .par_chunks(3 * CHUNK)
        .zip(b.par_chunks(3 * CHUNK))
        .map(|(a, b)| a.iter().zip(b).map(|(a, b)| a * b).sum())
        .collect();
    sums.iter().sum()
}

#[derive(Default)]
struct Work {
    x: Vec<f32>,
    b: Vec<f32>,
    r: Vec<f32>,
    q: Vec<f32>,
    z: Vec<f32>,
    d: Vec<f32>,
}

struct Solver {
    /// The finest grid in double precision.
    frame: Arc<Frame>,
    blocks: Vec<Block<f64>>,
    /// The grids that are smoothed. A small system has none.
    levels: Vec<Level>,
    last: Direct,
}

/// The parent's corner weights at the corners of child `child`. Along an axis
/// that is not halved both are the same.
fn halves(child: usize, whole: [bool; 3]) -> [[f64; 8]; 8] {
    std::array::from_fn(|corner| {
        shape([0, 1, 2].map(|i| {
            if whole[i] {
                sign(corner, i)
            } else {
                (child >> i & 1) as f64 + (corner >> i & 1) as f64 - 1.0
            }
        }))
    })
}

/// Pᵀ K P for one child.
fn project(k: &Block<f64>, p: &[[f64; 8]; 8], out: &mut Block<f64>) {
    let mut half = [0.0; 576];
    for r in 0..24 {
        for c in 0..8 {
            for (d, &w) in p[c].iter().enumerate().filter(|w| *w.1 != 0.0) {
                for i in 0..3 {
                    half[r * 24 + 3 * d + i] += w * k[r * 24 + 3 * c + i];
                }
            }
        }
    }
    for c in 0..8 {
        for (d, &w) in p[c].iter().enumerate().filter(|w| *w.1 != 0.0) {
            for i in 0..3 {
                let from = &half[(3 * c + i) * 24..][..24];
                for (o, h) in out[(3 * d + i) * 24..][..24].iter_mut().zip(from) {
                    *o += w * h;
                }
            }
        }
    }
}

impl Solver {
    fn new(
        mut at: Vec<[usize; 3]>,
        mut n: [usize; 3],
        which: Vec<u32>,
        finest: Vec<Block<f64>>,
        held: Vec<bool>,
    ) -> Self {
        let (cells, mut map, count) = nodes(&at, n);
        let finest_frame = Arc::new(Frame::new(cells, count, which, held));
        let mut frame = finest_frame.clone();
        let mut blocks = vec![];
        let mut levels: Vec<Level> = vec![];
        let last = loop {
            let own = if levels.is_empty() { &finest } else { &blocks };
            if let Some(last) = Direct::new(&frame, own, &map, n) {
                break last;
            }
            // A part one brick thick keeps that brick: its two sides would
            // else share a node and it could not bend.
            let whole = n.map(|n| n == 1);
            let halves: Vec<_> = (0..8).map(|c| halves(c, whole)).collect();
            let mut level = Level::new(frame, own);
            let coarse = n.map(|n| n.div_ceil(2));
            let mut found: HashMap<[usize; 3], u32> = HashMap::new();
            let mut next: Vec<[usize; 3]> = vec![];
            let mut children: Vec<[u32; 8]> = vec![];
            for (i, c) in at.iter().enumerate() {
                let parent = [0, 1, 2].map(|i| if whole[i] { 0 } else { c[i] / 2 });
                let id = *found.entry(parent).or_insert_with(|| {
                    next.push(parent);
                    children.push([NONE; 8]);
                    next.len() as u32 - 1
                });
                let child = (c[0] & 1) | (c[1] & 1) << 1 | (c[2] & 1) << 2;
                children[id as usize][child] = i as u32;
            }
            // Bricks with the same children in the same places share a matrix.
            let mut kinds: HashMap<[u32; 8], u32> = HashMap::new();
            let mut list: Vec<[u32; 8]> = vec![];
            let which: Vec<u32> = children
                .iter()
                .map(|c| {
                    let kind = c.map(|c| {
                        if c == NONE {
                            NONE
                        } else {
                            level.frame.which[c as usize]
                        }
                    });
                    *kinds.entry(kind).or_insert_with(|| {
                        list.push(kind);
                        list.len() as u32 - 1
                    })
                })
                .collect();
            let next_blocks: Vec<Block<f64>> = list
                .par_iter()
                .map(|kind| {
                    let mut out = [0.0; 576];
                    for (k, p) in kind.iter().zip(&halves).filter(|k| *k.0 != NONE) {
                        project(&own[*k as usize], p, &mut out);
                    }
                    out
                })
                .collect();
            let held = list
                .iter()
                .map(|kind| {
                    kind.iter()
                        .any(|k| *k != NONE && level.frame.held[*k as usize])
                })
                .collect();
            let (cells, next_map, count) = nodes(&next, coarse);
            // Links between the nodes of the two grids.
            let size = |n: [usize; 3]| [n[0] + 1, n[1] + 1, n[2] + 1];
            let (fs, cs) = (size(n), size(coarse));
            level.fine = vec![[NONE; 27]; count];
            level.coarse = vec![[NONE; 8]; level.frame.links.len()];
            for (i, &id) in map.iter().enumerate().filter(|m| *m.1 != NONE) {
                let g = [i / (fs[1] * fs[2]), i / fs[2] % fs[1], i % fs[2]];
                for k in 0..8usize {
                    if (0..3).any(|a| k >> a & 1 == 1 && (whole[a] || g[a] & 1 == 0)) {
                        continue;
                    }
                    let c = [0, 1, 2].map(|a| {
                        if whole[a] {
                            g[a]
                        } else {
                            g[a] / 2 + (k >> a & 1)
                        }
                    });
                    let up = next_map[(c[0] * cs[1] + c[1]) * cs[2] + c[2]];
                    let offset = [0, 1, 2].map(|a| if whole[a] { 1 } else { g[a] + 1 - 2 * c[a] });
                    level.coarse[id as usize][k] = up;
                    level.fine[up as usize][offset[0] + 3 * offset[1] + 9 * offset[2]] = id;
                }
            }
            levels.push(level);
            frame = Arc::new(Frame::new(cells, count, which, held));
            blocks = next_blocks;
            (at, n, map) = (next, coarse, next_map);
        };
        Self {
            frame: finest_frame,
            blocks: finest,
            levels,
            last,
        }
    }

    fn work(&self) -> Vec<Work> {
        let sizes = self.levels.iter().map(|l| 3 * l.frame.links.len());
        sizes
            .chain([self.last.place.len()])
            .map(|n| Work {
                x: vec![0.0; n],
                b: vec![0.0; n],
                r: vec![0.0; n],
                q: vec![0.0; n],
                z: vec![0.0; n],
                d: vec![0.0; n],
            })
            .collect()
    }

    /// One V-cycle from zero: `work[0].x` from `work[0].b`.
    fn cycle(&self, at: usize, work: &mut [Work]) {
        let (w, rest) = work.split_at_mut(1);
        let w = &mut w[0];
        let Some(level) = self.levels.get(at) else {
            self.last.solve(&w.b, &mut w.x);
            return;
        };
        let (b, mut x) = (std::mem::take(&mut w.b), std::mem::take(&mut w.x));
        x.fill(0.0);
        level.smooth(&b, &mut x, true, w);
        level.apply(&x, &mut w.q);
        each(&mut w.r, (&b, &w.q), |_, b, q| b - q);
        let fine = w.r.as_chunks::<3>().0;
        rest[0]
            .b
            .par_chunks_mut(3 * CHUNK)
            .zip(level.fine.par_chunks(CHUNK))
            .for_each(|(b, links)| {
                for (b, links) in b.as_chunks_mut::<3>().0.iter_mut().zip(links) {
                    *b = [0.0; 3];
                    for (o, &id) in links.iter().enumerate().filter(|l| *l.1 != NONE) {
                        let sides = [o % 3, o / 3 % 3, o / 9]
                            .iter()
                            .filter(|o| **o != 1)
                            .count();
                        let w = [1.0, 0.5, 0.25, 0.125][sides];
                        for (b, r) in b.iter_mut().zip(fine[id as usize]) {
                            *b += w * r;
                        }
                    }
                }
            });
        self.cycle(at + 1, rest);
        let up = rest[0].x.as_chunks::<3>().0;
        x.par_chunks_mut(3 * CHUNK)
            .zip(level.coarse.par_chunks(CHUNK))
            .for_each(|(x, links)| {
                for (x, links) in x.as_chunks_mut::<3>().0.iter_mut().zip(links) {
                    let list = links.iter().filter(|l| **l != NONE);
                    let w = 1.0 / list.clone().count() as f32;
                    for &id in list {
                        for (x, u) in x.iter_mut().zip(up[id as usize]) {
                            *x += w * u;
                        }
                    }
                }
            });
        level.smooth(&b, &mut x, false, w);
        (w.b, w.x) = (b, x);
    }

    /// Displacements, steps, the residual relative to the load, and the error
    /// that is left, as a share of the displacements in the energy norm.
    fn solve(&mut self, f: &[f64]) -> (Vec<f64>, usize, f64, f64) {
        let n = f.len();
        let mut work = self.work();
        let (mut x, mut r) = (vec![0.0; n], f.to_vec());
        let (mut p, mut q, mut z) = (vec![0.0; n], vec![0.0; n], vec![0.0; n]);
        let mut old = vec![0.0; n];
        let size = product(f, f).sqrt().max(1e-300);
        let (mut before, mut residual, mut left) = (0.0, 1.0, 1.0);
        let mut fresh = true;
        for step in 1..=ITERATIONS {
            for (b, r) in work[0].b.iter_mut().zip(&r) {
                *b = (r / size) as f32;
            }
            self.cycle(0, &mut work);
            for (z, x) in z.iter_mut().zip(&work[0].x) {
                *z = f64::from(*x) * size;
            }
            let now = product(&r, &z);
            left = (now / product(f, &x).max(1e-300)).abs().sqrt();
            // A slender part gives way to a tiny leftover force, so the
            // residual alone does not say that it is solved.
            if residual < RESIDUAL && left < LEFT {
                return (x, step - 1, residual, left);
            }
            if now <= 0.0 && !self.levels.is_empty() {
                self.levels.iter_mut().for_each(|l| l.top *= 1.5);
                fresh = true;
                continue;
            }
            // Leaves room for the rounding inside the cycle.
            let beta = if std::mem::take(&mut fresh) {
                0.0
            } else {
                (now - product(&old, &z)) / before
            };
            each(&mut p, (&z, &z), |p, z, _| z + beta * p);
            self.frame.apply(&self.blocks, &p, &mut q);
            let (bend, down) = (product(&p, &q), product(&p, &r));
            if !(bend > 0.0 && now > 0.0) {
                break;
            }
            let alpha = down / bend;
            each(&mut x, (&p, &p), |x, p, _| x + alpha * p);
            old.copy_from_slice(&r);
            each(&mut r, (&q, &q), |r, q, _| r - alpha * q);
            before = now;
            residual = product(&r, &r).sqrt() / size;
        }
        (x, ITERATIONS, residual, left)
    }
}

/// Cholesky factor of a grid that is small, or long and thin. Nodes count along
/// the longest side first, so each row starts close to the diagonal.
struct Direct {
    /// The row of each unknown.
    place: Vec<u32>,
    /// The first column of each row, and where the row lies in `rows`.
    first: Vec<usize>,
    start: Vec<usize>,
    rows: Vec<f64>,
}

/// Rows that are factored together.
const PANEL: usize = 48;

fn inner(a: &[f64], b: &[f64]) -> f64 {
    let (a, b) = (a.as_chunks::<8>(), b.as_chunks::<8>());
    let mut sum = [0.0; 8];
    for (a, b) in a.0.iter().zip(b.0) {
        for ((s, a), b) in sum.iter_mut().zip(a).zip(b) {
            *s += a * b;
        }
    }
    let rest: f64 = a.1.iter().zip(b.1).map(|(a, b)| a * b).sum();
    sum.iter().sum::<f64>() + rest
}

impl Direct {
    /// Nothing when the grid is worth halving instead.
    fn new(frame: &Frame, blocks: &[Block<f64>], map: &[u32], n: [usize; 3]) -> Option<Self> {
        let count = frame.links.len();
        let mut axes = [0, 1, 2];
        axes.sort_by_key(|&a| std::cmp::Reverse(n[a]));
        let (sy, sz) = (n[1] + 1, n[2] + 1);
        let mut nodes: Vec<_> = (0..map.len())
            .filter(|&i| map[i] != NONE)
            .map(|i| {
                (
                    axes.map(|a| [i / (sy * sz), i / sz % sy, i % sz][a]),
                    map[i],
                )
            })
            .collect();
        nodes.sort_unstable();
        let mut row = vec![0; count];
        for (i, (_, id)) in nodes.iter().enumerate() {
            row[*id as usize] = i;
        }
        let mut low: Vec<usize> = (0..count).collect();
        for c in &frame.cells {
            let least = c.iter().map(|&i| row[i as usize]).min().unwrap_or(0);
            for &i in c {
                let low = &mut low[row[i as usize]];
                *low = least.min(*low);
            }
        }
        for i in (1..count).rev() {
            low[i - 1] = low[i - 1].min(low[i]);
        }
        let work: f64 = (0..count)
            .map(|i| (3.0 * (i - low[i] + 1) as f64).powi(2))
            .sum();
        if 1.5 * work > DIRECT && n != [1; 3] {
            return None;
        }
        let first: Vec<usize> = (0..3 * count).map(|i| 3 * low[i / 3]).collect();
        let mut start = vec![0];
        for (i, f) in first.iter().enumerate() {
            start.push(start[i] + i + 1 - f);
        }
        let mut out = Self {
            place: (0..3 * count)
                .map(|i| (3 * row[i / 3] + i % 3) as u32)
                .collect(),
            rows: vec![0.0; start[3 * count]],
            first,
            start,
        };
        for (c, &w) in frame.cells.iter().zip(&frame.which) {
            let to: [usize; 24] =
                std::array::from_fn(|r| out.place[3 * c[r / 3] as usize + r % 3] as usize);
            for (r, values) in blocks[w as usize].as_chunks::<24>().0.iter().enumerate() {
                for (s, v) in values.iter().enumerate().filter(|s| to[s.0] <= to[r]) {
                    out.rows[out.start[to[r]] + to[s] - out.first[to[r]]] += v;
                }
            }
        }
        out.factor();
        Some(out)
    }

    fn factor(&mut self) {
        let (first, start, n) = (&self.first, &self.start, self.first.len());
        for from in (0..n).step_by(PANEL) {
            let to = (from + PANEL).min(n);
            let end = to + first[to..].partition_point(|&f| f < to);
            let (own, below) =
                self.rows[start[from]..start[end]].split_at_mut(start[to] - start[from]);
            let mut top = [[0.0; PANEL]; PANEL];
            for i in from..to {
                let begin = first[i].max(from);
                let row =
                    &mut own[start[i] - start[from]..][..i + 1 - first[i]][begin - first[i]..];
                let whole = row[i - begin];
                let line = &mut top[i - from];
                line[begin - from..=i - from].copy_from_slice(row);
                let (done, rest) = top.split_at_mut(i - from);
                let line = &mut rest[0];
                for (j, other) in done.iter().enumerate().skip(begin - from) {
                    line[j] = (line[j] - inner(&line[..j], &other[..j])) / other[j];
                }
                let i = i - from;
                let left = line[i] - inner(&line[..i], &line[..i]);
                // A direction without stiffness must not stop the others.
                line[i] = if left > 1e-14 * whole {
                    left.sqrt()
                } else {
                    1e150
                };
                row.copy_from_slice(&line[begin - from..=i]);
            }
            let mut rows = vec![];
            let mut rest = below;
            for (i, f) in (to..end).zip(&first[to..end]) {
                let (row, more) = rest.split_at_mut(i + 1 - f);
                rows.push(row);
                rest = more;
            }
            let panel: Vec<[f64; PANEL]> = rows
                .par_iter_mut()
                .enumerate()
                .map(|(i, row)| {
                    let begin = first[to + i].max(from);
                    let row = &mut row[begin - first[to + i]..][..to - begin];
                    let mut line = [0.0; PANEL];
                    line[begin - from..to - from].copy_from_slice(row);
                    for j in begin - from..to - from {
                        line[j] = (line[j] - inner(&line[..j], &top[j][..j])) / top[j][j];
                    }
                    row.copy_from_slice(&line[begin - from..to - from]);
                    line
                })
                .collect();
            rows.par_iter_mut().enumerate().for_each(|(i, row)| {
                let begin = first[to + i].max(to);
                let row = &mut row[begin - first[to + i]..];
                for (v, other) in row.iter_mut().zip(&panel[begin - to..]) {
                    *v -= inner(&panel[i], other);
                }
            });
        }
    }

    fn solve(&self, b: &[f32], out: &mut [f32]) {
        let mut x = vec![0.0; b.len()];
        for (&to, b) in self.place.iter().zip(b) {
            x[to as usize] = f64::from(*b);
        }
        let row =
            |i: usize| self.rows[self.start[i]..self.start[i + 1]].split_at(i - self.first[i]);
        for i in 0..x.len() {
            let (left, own) = row(i);
            x[i] = (x[i] - inner(left, &x[self.first[i]..i])) / own[0];
        }
        for i in (0..x.len()).rev() {
            let (left, own) = row(i);
            x[i] /= own[0];
            let v = x[i];
            for (x, l) in x[self.first[i]..i].iter_mut().zip(left) {
                *x -= l * v;
            }
        }
        for (o, &from) in out.iter_mut().zip(&self.place) {
            *o = x[from as usize] as f32;
        }
    }
}

// ----------------------------------------------------------- the whole case

/// Distance through the material from points all over the surface to the
/// opposite side; the thinnest 2 % of the area is left out as edges. Returns
/// the wall, the bricks across it, and whether it lies across the grid.
fn thinnest(mesh: &Mesh, h: V) -> Option<(f64, f64, bool)> {
    let points = mesh.positions.iter().map(|&p| Vector::from(p)).collect();
    let shape = TriMesh::new(points, mesh.triangles.clone()).ok()?;
    let reach = norm(mesh.bounds().size());
    let areas: Vec<f64> = (0..mesh.triangles.len())
        .map(|t| norm(mesh.span(t)))
        .collect();
    let step = areas.iter().sum::<f64>() / 1500.0;
    // Evenly over the area, so a large triangle gets many points.
    let mut starts = vec![];
    let mut passed = 0.0;
    for (t, area) in areas.iter().enumerate() {
        let first = (passed / step).ceil() as usize;
        passed += area;
        for i in first..(passed / step).ceil() as usize {
            starts.push((t, i));
        }
    }
    let mut found: Vec<(f64, V)> = starts
        .par_iter()
        .filter_map(|&(t, i)| {
            let part = |by: f64| (i as f64 * by + 0.5).fract();
            let (mut r, mut s) = (part(0.754_877_666), part(0.569_840_291));
            if r + s > 1.0 {
                (r, s) = (1.0 - r, 1.0 - s);
            }
            let ([a, b, c], n) = (mesh.corners(t), unit(mesh.span(t)));
            let p = add(a, add(mul(sub(b, a), r), mul(sub(c, a), s)));
            let ray = Ray::new(
                Vector::from(sub(p, mul(n, 1e-6 * reach))),
                Vector::from(mul(n, -1.0)),
            );
            let hit = shape.cast_local_ray_and_get_normal(&ray, reach, false)?;
            let facing: [f64; 3] = hit.normal.into();
            (dot(facing, n).abs() > 0.7).then_some((hit.time_of_impact, n))
        })
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (wall, n) = *found.get(found.len() / 50)?;
    let thin = &found[..found.partition_point(|f| f.0 < 1.5 * wall)];
    let slanted = |n: &V| n.iter().all(|v| v.abs() < 0.999);
    let share = thin.iter().filter(|f| slanted(&f.1)).count() * 10 > thin.len();
    let across = wall / norm([0, 1, 2].map(|i| n[i] * h[i]));
    Some((wall, across, share))
}

/// The size of a brick, and what had to give.
fn size(mesh: &Mesh, volume: f64, asked: Option<usize>) -> (f64, Option<String>) {
    let area = mesh.area();
    let box_ = mesh.bounds().size();
    let longest = box_.iter().fold(0.0, |a: f64, b| a.max(*b));
    let fits = |h: f64, most: f64| {
        volume / h.powi(3) + 0.7 * area / h.powi(2) <= most
            && box_.iter().map(|s| (s / h).ceil() + 1.0).product::<f64>() <= BOX
    };
    let (want, most) = match asked {
        Some(n) => (longest / n.max(1) as f64, MOST),
        // Curves and notches need many bricks even in a thick part.
        None => (longest / 1000.0, AUTO),
    };
    let mut h = want;
    while !fits(h, most) {
        h *= 1.03;
    }
    let note = (asked.is_some() && h > want).then(|| {
        format!(
            "{} cells along the part need too much memory; {} were used.",
            asked.unwrap_or(0),
            (longest / h).round()
        )
    });
    (h, note)
}

/// Splits edges over `limit` until none is left or the mesh gets too large.
fn refined(mesh: &Mesh, limit: f64) -> Mesh {
    let mut out = mesh.clone();
    out.face.resize(out.triangles.len(), 0);
    while out.triangles.len() < 200_000 {
        let mut middle: HashMap<(u32, u32), u32> = HashMap::new();
        let (mut triangles, mut face) = (vec![], vec![]);
        for (&t, &f) in out.triangles.iter().zip(&out.face) {
            let m = [0, 1, 2].map(|i| {
                let (a, b) = (t[i], t[(i + 1) % 3]);
                let [p, q] = [a, b].map(|i| out.positions[i as usize]);
                (norm(sub(p, q)) > limit).then(|| {
                    *middle.entry((a.min(b), a.max(b))).or_insert_with(|| {
                        out.positions.push(mul(add(p, q), 0.5));
                        out.positions.len() as u32 - 1
                    })
                })
            });
            let mut put = |t: [u32; 3]| {
                triangles.push(t);
                face.push(f);
            };
            match m {
                [None, None, None] => put(t),
                [Some(a), Some(b), Some(c)] => {
                    put([t[0], a, c]);
                    put([a, t[1], b]);
                    put([c, b, t[2]]);
                    put([a, b, c]);
                }
                _ => {
                    // Turn the triangle so that its first edge is split and
                    // its last is not.
                    let i = (0..3)
                        .find(|&i| m[i].is_some() && m[(i + 2) % 3].is_none())
                        .unwrap_or(0);
                    let v = [t[i], t[(i + 1) % 3], t[(i + 2) % 3]];
                    let a = m[i].unwrap_or(v[0]);
                    match m[(i + 1) % 3] {
                        Some(b) => {
                            put([a, v[1], b]);
                            put([v[0], a, b]);
                            put([v[0], b, v[2]]);
                        }
                        None => {
                            put([v[0], a, v[2]]);
                            put([a, v[1], v[2]]);
                        }
                    }
                }
            }
        }
        (out.triangles, out.face) = (triangles, face);
        if middle.is_empty() {
            break;
        }
    }
    out
}

/// Whether a sharp inner edge passes within `reach` of a point.
fn notch(mesh: &Mesh, at: V, reach: f64) -> bool {
    let mut sides: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (i, t) in mesh.triangles.iter().enumerate() {
        if gap(at, &mesh.corners(i)) <= reach {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                sides.entry((a.min(b), a.max(b))).or_default().push(i);
            }
        }
    }
    sides.iter().any(|((a, b), s)| {
        let &[s, t] = s.as_slice() else { return false };
        let (n, m) = (unit(mesh.span(s)), unit(mesh.span(t)));
        let p = mesh.positions[*a as usize];
        let far = mesh.triangles[t].iter().find(|v| *v != a && *v != b);
        let rise = far.map_or(0.0, |&v| dot(sub(mesh.positions[v as usize], p), n));
        let along = sub(mesh.positions[*b as usize], p);
        let share = (dot(sub(at, p), along) / dot(along, along).max(1e-300)).clamp(0.0, 1.0);
        dot(n, m) < 0.87 && rise > 0.0 && norm(sub(at, add(p, mul(along, share)))) <= reach
    })
}

/// Pieces of bricks joined by whole sides: a number for each brick.
fn pieces(look: &Lookup) -> (Vec<u32>, usize) {
    let mut piece = vec![NONE; look.cells.at.len()];
    let mut count = 0;
    let mut open = vec![];
    for start in 0..piece.len() {
        if piece[start] != NONE {
            continue;
        }
        piece[start] = count;
        open.push(start);
        while let Some(i) = open.pop() {
            let c = look.cells.at[i];
            for axis in 0..3 {
                for up in [false, true] {
                    let mut next = c;
                    next[axis] = if up {
                        c[axis] + 1
                    } else {
                        c[axis].wrapping_sub(1)
                    };
                    if next[axis] >= look.grid.n[axis] {
                        continue;
                    }
                    if let Some(j) = look.get(next).filter(|&j| piece[j] == NONE) {
                        piece[j] = count;
                        open.push(j);
                    }
                }
            }
        }
        count += 1;
    }
    (piece, count as usize)
}

fn mises(s: &[f64; 6]) -> f64 {
    let [x, y, z, a, b, c] = *s;
    let direct = (x - y).powi(2) + (y - z).powi(2) + (z - x).powi(2);
    (direct / 2.0 + 3.0 * (a * a + b * b + c * c)).sqrt()
}

/// Stress at a few points of the material of a brick.
struct Sample {
    /// In bricks.
    at: V,
    stress: [f64; 6],
    weight: f64,
}

/// The value at the origin of the best straight fit to samples around it.
fn fit(samples: impl Iterator<Item = (V, [f64; 6], f64)>) -> [f64; 6] {
    let mut a = [[0.0; 4]; 4];
    let mut b = [[0.0; 6]; 4];
    for (at, stress, w) in samples {
        let x = [1.0, at[0], at[1], at[2]];
        for i in 0..4 {
            for j in 0..4 {
                a[i][j] += w * x[i] * x[j];
            }
            for (b, s) in b[i].iter_mut().zip(stress) {
                *b += w * x[i] * s;
            }
        }
    }
    // Without spread along an axis the slope there is taken as zero.
    let floor = 1e-4 * a[0][0];
    for (i, row) in a.iter_mut().enumerate().skip(1) {
        row[i] += floor;
    }
    for i in (1..4).rev() {
        let (upper, row) = a.split_at_mut(i);
        let row = &row[0];
        for (k, up) in upper.iter_mut().enumerate() {
            let by = up[i] / row[i];
            for (u, r) in up.iter_mut().zip(row) {
                *u -= by * r;
            }
            let from = b[i];
            for (b, f) in b[k].iter_mut().zip(from) {
                *b -= by * f;
            }
        }
    }
    b[0].map(|v| if a[0][0] > 0.0 { v / a[0][0] } else { 0.0 })
}

/// Solves one load case. `mesh` is in the part's own coordinates.
pub fn estimate(
    mesh: &Mesh,
    material: &Material,
    infill: f64,
    case: &model::Stress,
) -> Result<Estimate> {
    let start = Instant::now();
    let mut warnings = vec![];
    ensure!(
        !mesh.triangles.is_empty() && mesh.positions.iter().flatten().all(|v| v.is_finite()),
        "The part has no shape to load."
    );
    let volume = mesh.solid().volume;
    let extent = mesh.bounds().size();
    ensure!(
        volume > 1e-9 && extent.iter().all(|s| *s > 1e-6),
        "The part has no volume, so it cannot carry a load."
    );
    ensure!(
        material.young > 0.0
            && (0.0..0.4999).contains(&material.poisson)
            && material.strength > 0.0,
        "The material needs a stiffness, a strength and a Poisson ratio under 0.5."
    );
    let share = infill.clamp(FOAM, 1.0);
    if infill < FOAM {
        warnings.push(format!(
            "An infill of {:.0} % was computed as {:.0} %.",
            infill * 100.0,
            FOAM * 100.0
        ));
    }
    let (young, strength) = (
        material.young * share * share,
        material.strength * share.powf(1.5),
    );
    let (h, note) = size(mesh, volume, case.cells);
    warnings.extend(note);
    let grid = Grid::new(&mesh.bounds(), h);
    let wall = thinnest(mesh, grid.h);
    let cells = voxels(mesh, &grid)?;
    ensure!(
        !cells.at.is_empty(),
        "The part is too thin for this grid. Use more cells."
    );
    let table = |cells: &Cells| {
        let mut map = vec![NONE; grid.total()];
        for (i, c) in cells.at.iter().enumerate() {
            map[grid.index(*c)] = i as u32;
        }
        map
    };
    let look = Lookup {
        mesh,
        grid,
        map: table(&cells),
        cells: &cells,
    };

    // Regions, and the pieces of the part that they hold.
    let mut held = vec![];
    for (i, region) in case.fixed.iter().enumerate() {
        let points = look.region(region)?;
        if points.is_empty() {
            warnings.push(format!("Support {} touches no material.", i + 1));
        }
        held.extend(points);
    }
    ensure!(
        !held.is_empty(),
        "No support touches the part, so nothing holds it."
    );
    let (piece, count) = pieces(&look);
    let mut fast = vec![false; count];
    for p in &held {
        fast[piece[p.cell] as usize] = true;
    }
    let mut id = vec![NONE; cells.at.len()];
    let mut kept = 0;
    let mut lost = 0.0;
    for (i, id) in id.iter_mut().enumerate() {
        if fast[piece[i] as usize] {
            *id = kept;
            kept += 1;
        } else {
            lost += cells.share[i];
        }
    }
    let brick_volume: f64 = grid.h.iter().product();
    if lost * brick_volume > 1e-4 * volume {
        warnings.push(format!(
            "{:.1} % of the part is a loose piece that no support holds. It was left out.",
            100.0 * lost * brick_volume / volume
        ));
    }
    let mut pushed = vec![];
    let mut load = [0.0; 3];
    for (i, l) in case.loads.iter().enumerate() {
        ensure!(
            l.force.iter().all(|f| f.is_finite()),
            "Load {} is not a number.",
            i + 1
        );
        let mut points = look.region(&l.at)?;
        let touched = !points.is_empty();
        points.retain(|p| id[p.cell] != NONE);
        let total: f64 = points.iter().map(|p| p.weight).sum();
        if points.is_empty() || total <= 0.0 {
            warnings.push(if touched {
                format!("Load {} acts on a loose piece and was left out.", i + 1)
            } else {
                format!("Load {} touches no material and was left out.", i + 1)
            });
            continue;
        }
        load = add(load, l.force);
        pushed.extend(points.into_iter().map(|p| {
            let force = mul(l.force, p.weight / total);
            (p, force)
        }));
    }
    ensure!(!pushed.is_empty(), "No load touches the held part.");

    // Matrices. Bricks with the same material in them share one.
    let brick = Brick::new(grid.h, material.poisson);
    let spring = HOLD / grid.h.iter().fold(f64::MAX, |a, b| a.min(*b));
    let mut springs: HashMap<usize, [[f64; 8]; 8]> = HashMap::new();
    for p in &held {
        let n = shape(look.local(p.cell, p.at));
        let k = springs.entry(p.cell).or_insert([[0.0; 8]; 8]);
        for (row, a) in k.iter_mut().zip(n) {
            for (k, b) in row.iter_mut().zip(n) {
                *k += spring * p.weight * a * b;
            }
        }
    }
    let whole = full();
    let mut kinds: HashMap<[i64; 27], u32> = HashMap::new();
    let mut list: Vec<usize> = vec![];
    let (mut at, mut which) = (vec![], vec![]);
    for i in (0..cells.at.len()).filter(|&i| id[i] != NONE) {
        at.push(cells.at[i]);
        let mut add = || {
            list.push(i);
            list.len() as u32 - 1
        };
        which.push(if springs.contains_key(&i) {
            add()
        } else {
            let m = cells.cut[i].as_deref().unwrap_or(&whole);
            *kinds
                .entry(m.map(|m| (m * 1e8).round() as i64))
                .or_insert_with(add)
        });
    }
    let tied = list.iter().map(|i| springs.contains_key(i)).collect();
    let (blocks, inner): (Vec<Block<f64>>, Vec<Inner>) = list
        .par_iter()
        .map(|&i| {
            let (mut k, inner) = brick.stiffness(cells.cut[i].as_deref().unwrap_or(&whole));
            if let Some(s) = springs.get(&i) {
                for a in 0..8 {
                    for b in 0..8 {
                        for d in 0..3 {
                            k[(3 * a + d) * 24 + 3 * b + d] += s[a][b];
                        }
                    }
                }
            }
            (k, inner)
        })
        .unzip();
    let mut solver = Solver::new(at.clone(), grid.n, which.clone(), blocks, tied);
    let frame = solver.frame.clone();
    let corners = &frame.cells;
    let mut f = vec![0.0; 3 * solver.frame.links.len()];
    for (p, force) in &pushed {
        let n = shape(look.local(p.cell, p.at));
        for (&node, n) in corners[id[p.cell] as usize].iter().zip(n) {
            for d in 0..3 {
                f[3 * node as usize + d] += n * force[d];
            }
        }
    }
    let size = |v: &[f64]| v.iter().map(|x| x.abs()).sum::<f64>();
    let given: f64 = pushed.iter().map(|(_, force)| size(force)).sum();
    ensure!(
        size(&f) > 1e-9 * given,
        "The load is zero, so there is nothing to work out. Give at least one load a force."
    );
    let (u, iterations, residual, left) = solver.solve(&f);
    ensure!(
        residual < 1e-4 && left < 1e-2,
        "The load case could not be solved, so there is no stress to show (residual {residual:.1e}). \
         A support that is a point or a line lets the part turn: hold it on a face. A part that is \
         over a thousand times longer than thick is beyond this estimate."
    );
    let gather = |cell: usize| -> [f64; 24] {
        let c = &corners[id[cell] as usize];
        std::array::from_fn(|i| u[3 * c[i / 3] as usize + i % 3])
    };
    let place = |cell: usize, g: V| -> V {
        let (n, u) = (shape(look.local(cell, g)), gather(cell));
        [0, 1, 2].map(|d| (0..8).map(|c| n[c] * u[3 * c + d]).sum())
    };
    let mut reaction = [0.0; 3];
    for p in &held {
        reaction = sub(reaction, mul(place(p.cell, p.at), spring * p.weight));
    }
    let mut ku = vec![0.0; u.len()];
    solver.frame.apply(&solver.blocks, &u, &mut ku);
    let balance = product(&f, &u) / product(&u, &ku).max(1e-300);

    // Stress inside, then on the surface.
    let samples: Vec<Vec<Sample>> = (0..cells.at.len())
        .into_par_iter()
        .map(|i| {
            if id[i] == NONE {
                return vec![];
            }
            let m = cells.cut[i].as_deref().unwrap_or(&whole);
            let (u, inner) = (gather(i), &inner[which[id[i] as usize] as usize]);
            let wide = [m[2], m[6], m[18]];
            let wide = [0, 1, 2].map(|k| (wide[k] / m[0] - inner.mean[k].powi(2)).max(0.0).sqrt());
            [
                [1.0, 1.0, 1.0],
                [1.0, -1.0, -1.0],
                [-1.0, 1.0, -1.0],
                [-1.0, -1.0, 1.0],
            ]
            .map(|s| {
                let x = [0, 1, 2].map(|k| inner.mean[k] + s[k] * wide[k]);
                Sample {
                    at: [0, 1, 2].map(|k| cells.at[i][k] as f64 + (x[k] + 1.0) / 2.0),
                    stress: brick.stress(inner, &u, x),
                    weight: cells.share[i],
                }
            })
            .into()
        })
        .collect();
    let surface = refined(mesh, 2.0 * h);
    let field: Vec<(f64, V)> = surface
        .positions
        .par_iter()
        .map(|&p| {
            let g = grid.to(p);
            let Some(cell) = look.near(g).filter(|&c| id[c] != NONE) else {
                return (0.0, [0.0; 3]);
            };
            let around = grid.around(cells.at[cell], 1);
            let s = fit(around.filter_map(|c| look.get(c)).flat_map(|i| {
                samples[i].iter().map(|s| {
                    let d = sub(s.at, g);
                    (d, s.stress, s.weight / (0.25 + dot(d, d)))
                })
            }));
            (mises(&s), mul(place(cell, g), 1.0 / young))
        })
        .collect();

    let mut near = vec![false; cells.at.len()];
    for p in &held {
        for c in grid.around(cells.at[p.cell], 2) {
            if let Some(i) = look.get(c) {
                near[i] = true;
            }
        }
    }
    let free = |i: usize| {
        look.near(grid.to(surface.positions[i]))
            .is_some_and(|c| !near[c])
    };
    let highest = |on: &dyn Fn(usize) -> bool| {
        (0..field.len())
            .filter(|&i| on(i))
            .max_by(|&a, &b| field[a].0.total_cmp(&field[b].0))
            .map(|i| {
                let t = surface
                    .triangles
                    .iter()
                    .position(|t| t.contains(&(i as u32)));
                let face = t.and_then(|t| surface.faces.get(surface.face[t] as usize));
                Peak {
                    stress: field[i].0,
                    at: surface.positions[i],
                    face: face.map_or(String::new(), |f| f.label.clone()),
                }
            })
    };
    let raw = highest(&|_| true).unwrap_or_default();
    let peak = highest(&free).unwrap_or_else(|| raw.clone());
    let safety = strength / peak.stress.max(1e-12);
    if raw.stress > 1.2 * peak.stress {
        warnings.push(format!(
            "{:.3} MPa was found beside a support. An ideal clamp has no finite stress at its rim, so the safety factor uses {:.3} MPa, the highest value two cells away from it.",
            raw.stress, peak.stress
        ));
    }
    if notch(mesh, peak.at, 1.5 * h) {
        warnings.push(
            "The weakest point is a sharp inner corner. The stress there grows with every finer grid. Round the corner for a firm number."
                .into(),
        );
    }
    // The figures come from the bars and plates in the tests.
    match wall {
        Some((wall, across, true)) if across < 1.0 => warnings.insert(
            0,
            format!(
                "The thinnest wall, {wall:.2} mm, crosses the grid at an angle and is thinner than a \
                 cell. The real stress there may be many times higher, so do not trust the safety \
                 factor. Use more cells, or turn the part so that the wall follows an axis."
            ),
        ),
        Some((wall, across, true)) if across < SLANTED => warnings.push(format!(
            "The thinnest wall, {wall:.2} mm, crosses the grid at an angle with {across:.1} cells \
             across it. Stress and deflection there may read up to {:.0} % low. Use more cells, or \
             turn the part so that the wall follows an axis.",
            65.0 / across
        )),
        Some((wall, across, false)) if across < 1.5 => warnings.push(format!(
            "The thinnest wall, {wall:.2} mm, is one cell thick. That is enough for bending, but \
             twisting of a narrow wall may read up to 45 % low."
        )),
        _ => {}
    }
    let far = (0..field.len()).max_by(|&a, &b| norm(field[a].1).total_cmp(&norm(field[b].1)));
    let deflection = far.map_or(0.0, |i| norm(field[i].1));
    if deflection > 0.1 * extent.iter().fold(0.0, |a: f64, b| a.max(*b)) {
        warnings.push("The part bends too far for a linear estimate.".into());
    } else if safety < 1.0 {
        warnings.push("The material yields, so the real part bends further than shown.".into());
    }
    Ok(Estimate {
        stress: field.iter().map(|f| f.0 as f32).collect(),
        moved: field.iter().map(|f| f.1).collect(),
        peak,
        raw,
        safety,
        deflection,
        deflection_at: far.map_or([0.0; 3], |i| surface.positions[i]),
        load,
        reaction,
        balance,
        cells: at.len(),
        cell: grid.h,
        wall: wall.map(|w| w.0),
        volume: cells.share.iter().sum::<f64>() * brick_volume,
        iterations,
        residual,
        milliseconds: start.elapsed().as_secs_f64() * 1e3,
        warnings,
        mesh: surface,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{mesh::Pose, model::Load, shapes};

    fn steel(poisson: f64) -> Material {
        let mut m = model::materials()["steel"].clone();
        m.poisson = poisson;
        m
    }

    fn face(name: &str) -> Region {
        Region::Face(name.into())
    }

    fn case(fixed: Region, at: Region, force: V, cells: Option<usize>) -> model::Stress {
        model::Stress {
            name: "test".into(),
            part: 0,
            fixed: vec![fixed],
            loads: vec![Load { at, force }],
            cells,
        }
    }

    /// Standing on z = 0, held there.
    fn bar(a: f64, b: f64, l: f64) -> Mesh {
        shapes::cuboid("bar", [a, b, l]).unwrap().mesh().unwrap()
    }

    /// Von Mises and displacement at the surface point closest to `p`.
    fn read(e: &Estimate, p: V) -> (f64, V) {
        let far = |q: &V| norm(sub(*q, p));
        let i = (0..e.mesh.positions.len())
            .min_by(|&a, &b| far(&e.mesh.positions[a]).total_cmp(&far(&e.mesh.positions[b])))
            .unwrap();
        (f64::from(e.stress[i]), e.moved[i])
    }

    /// Error in percent of a bar pulled along its length: stretch, stress.
    fn pulled(cells: usize, turn: V) -> (f64, f64) {
        let pose = Pose::turn(turn);
        let mesh = bar(8.0, 12.0, 50.0).moved(&pose);
        let force = pose.direction([0.0, 0.0, 960.0]);
        let c = case(face("bar.bottom"), face("bar.top"), force, Some(cells));
        // Without a Poisson ratio the clamp does not disturb the stress.
        let e = estimate(&mesh, &steel(0.0), 1.0, &c).unwrap();
        let end = norm(read(&e, pose.point([0.0, 0.0, 50.0])).1);
        let stress = e.stress.iter().map(|s| (f64::from(*s) / 10.0 - 1.0).abs());
        let balance = norm(add(e.load, e.reaction)) / 960.0;
        assert!(
            balance < 1e-3 && (e.balance - 1.0).abs() < 1e-3,
            "{balance} {}",
            e.balance
        );
        (
            100.0 * (end / (10.0 * 50.0 / 2e5) - 1.0),
            100.0 * stress.fold(0.0, f64::max),
        )
    }

    /// Error in percent of a square bar in torsion: twist, stress.
    fn twisted(cells: usize, turn: V) -> (f64, f64) {
        let pose = Pose::turn(turn);
        let mesh = bar(10.0, 10.0, 80.0).moved(&pose);
        let at = |p: V| pose.point(p);
        let f = 1000.0;
        let load = |x: f64| Load {
            at: Region::Sphere(at([x, 0.0, 75.0]), 4.0),
            force: pose.direction([0.0, x.signum() * f, 0.0]),
        };
        let mut c = case(face("bar.bottom"), face("bar.top"), [0.0; 3], Some(cells));
        c.loads = vec![load(5.0), load(-5.0)];
        let m = steel(0.3);
        let e = estimate(&mesh, &m, 1.0, &c).unwrap();
        let torque = f * 10.0;
        let turned = |z| {
            let u = read(&e, at([5.0, 0.0, z]));
            pose.inverse().direction(u.1)[1] / 5.0
        };
        let g = m.young / 2.6;
        let twist = (turned(55.0) - turned(25.0)) / (torque * 30.0 / (0.140_58 * g * 1e4));
        let stress = read(&e, at([5.0, 0.0, 40.0])).0 / (3f64.sqrt() * torque / (0.208_2 * 1e3));
        (100.0 * (twist - 1.0), 100.0 * (stress - 1.0))
    }

    /// Stress at a hole of a fifth of the plate's width, over the stress far
    /// from it: about 3.14.
    const HEYWOOD: f64 = (2.0 + 0.8 * 0.8 * 0.8) / 0.8;

    /// The same from the estimate.
    fn holed(cells: Option<usize>, turn: V) -> (f64, Estimate) {
        let pose = Pose::turn(turn);
        let hole = shapes::frustum("hole", 20.0, 6.0, 6.0, 0.005).unwrap();
        let lay = Pose::shift([0.0, 10.0, 60.0]).after(&Pose::turn([90.0, 0.0, 0.0]));
        let plate = shapes::cuboid("bar", [60.0, 5.0, 120.0]).unwrap();
        let mesh = plate.difference(&hole.placed(&lay).unwrap()).unwrap();
        let mesh = mesh.mesh().unwrap().moved(&pose);
        let force = pose.direction([0.0, 0.0, 3000.0]);
        let c = case(face("bar.bottom"), face("bar.top"), force, cells);
        let e = estimate(&mesh, &steel(0.3), 1.0, &c).unwrap();
        (e.peak.stress / 10.0, e)
    }

    /// Errors in percent of the deflection and of the stress at a quarter of
    /// the length, for a square cantilever turned by `turn` degrees.
    fn cantilever(cells: usize, turn: V) -> (f64, f64, Estimate) {
        let (a, l, f) = (10.0, 100.0, 100.0);
        let pose = Pose::turn(turn);
        let mesh = bar(a, a, l).moved(&pose);
        let force = pose.direction([f, 0.0, 0.0]);
        let m = steel(0.3);
        let c = case(face("bar.bottom"), face("bar.top"), force, Some(cells));
        let e = estimate(&mesh, &m, 1.0, &c).unwrap();
        let i = a.powi(4) / 12.0;
        let shear = m.young / 2.6 * a * a * 10.0 * 1.3 / (12.0 + 11.0 * 0.3);
        let bend = f * l.powi(3) / (3.0 * m.young * i) + f * l / shear;
        let end = (0..e.mesh.positions.len())
            .filter(|&i| (pose.inverse().point(e.mesh.positions[i])[2] - l).abs() < 1e-6)
            .map(|i| dot(e.moved[i], pose.direction([1.0, 0.0, 0.0])))
            .collect::<Vec<_>>();
        let end = end.iter().sum::<f64>() / end.len() as f64;
        let want = |z: f64| f * (l - z) * a / 2.0 / i;
        let mut worst: f64 = 0.0;
        for (p, s) in e.mesh.positions.iter().zip(&e.stress) {
            let p = pose.inverse().point(*p);
            if (p[0].abs() - a / 2.0).abs() < 1e-6 && (20.0..80.0).contains(&p[2]) {
                worst = worst.max((f64::from(*s) / want(p[2]) - 1.0).abs());
            }
        }
        (100.0 * (end / bend - 1.0), 100.0 * worst, e)
    }

    #[test]
    fn a_cantilever_bends_as_in_the_book() {
        for (turn, cells, bend, stress) in [
            ([0.0; 3], 10, 2.0, 8.0),
            ([0.0; 3], 30, 1.5, 2.5),
            ([20.0, 35.0, 10.0], 50, 5.0, 8.0),
        ] {
            let (d, s, e) = cantilever(cells, turn);
            println!("cantilever {turn:?} n={cells}: deflection {d:+.2} %, stress {s:.2} %");
            assert!(d.abs() < bend && s < stress, "{d} {s}");
            assert!((e.volume / 1e4 - 1.0).abs() < 1e-3 && e.residual < 1e-5);
            // The clamp's rim is singular. The peak keeps away from it.
            assert!(e.peak.stress < 62.0 && e.raw.stress >= e.peak.stress);
            assert!((e.safety * e.peak.stress / 250.0 - 1.0).abs() < 1e-9);
        }
    }

    #[test]
    fn a_pulled_bar_stretches_evenly() {
        for (turn, cells, most) in [([0.0; 3], 10, 0.1), ([20.0, 35.0, 10.0], 25, 4.0)] {
            let (u, s) = pulled(cells, turn);
            println!("pulled bar {turn:?} n={cells}: stretch {u:+.3} %, stress {s:.3} %");
            assert!(u.abs() < 1.0 && s < most, "{u} {s}");
        }
    }

    #[test]
    fn reversing_and_doubling_a_load_reverses_deflection_and_halves_safety() {
        let mesh = bar(10.0, 10.0, 40.0);
        let solve = |force| {
            let case = case(face("bar.bottom"), face("bar.top"), force, Some(12));
            estimate(&mesh, &steel(0.3), 1.0, &case).unwrap()
        };
        let force = [8.0, 4.0, 0.0];
        let a = solve(force);
        let b = solve(mul(force, -2.0));
        assert!(norm(add(a.reaction, force)) < 1e-3);
        assert!(norm(sub(b.reaction, mul(force, 2.0))) < 1e-3);
        assert!((a.safety / b.safety - 2.0).abs() < 1e-5);
        assert_eq!(a.mesh.positions, b.mesh.positions);
        for (u, v) in a.moved.iter().zip(&b.moved) {
            assert!(norm(add(mul(*u, 2.0), *v)) < 1e-5 * a.deflection);
        }
    }

    #[test]
    fn a_square_bar_twists_as_in_the_book() {
        let (u, s) = twisted(40, [0.0; 3]);
        println!("twisted bar n=40: twist {u:+.2} %, stress {s:+.2} %");
        assert!(u.abs() < 5.0 && s.abs() < 13.0, "{u} {s}");
    }

    #[test]
    fn a_hole_concentrates_the_stress() {
        let (k, e) = holed(Some(100), [0.0; 3]);
        println!("plate with hole n=100: {k:.3} for {HEYWOOD:.2}");
        assert!((k / HEYWOOD - 1.0).abs() < 0.1, "{k}");
        assert!((e.peak.at[2] - 60.0).abs() < 2.0 && e.peak.face.starts_with("hole"));
    }

    #[test]
    fn foam_is_softer_and_weaker() {
        let mesh = bar(10.0, 10.0, 60.0);
        let c = case(
            face("bar.bottom"),
            face("bar.top"),
            [10.0, 0.0, 0.0],
            Some(12),
        );
        let run = |infill| estimate(&mesh, &steel(0.3), infill, &c).unwrap();
        let (solid, foam, air) = (run(1.0), run(0.25), run(0.01));
        assert!((foam.deflection / solid.deflection / 16.0 - 1.0).abs() < 1e-6);
        assert!((solid.safety / foam.safety / 8.0 - 1.0).abs() < 1e-6);
        assert!(
            air.warnings[0].starts_with("An infill of 1 %"),
            "{:?}",
            air.warnings
        );
    }

    #[test]
    fn says_what_is_wrong_with_a_case() {
        let mesh = bar(10.0, 10.0, 60.0);
        let away = || Region::Sphere([50.0, 0.0, 0.0], 5.0);
        let side = [10.0, 0.0, 0.0];
        let run = |mesh: &Mesh, c: &model::Stress| estimate(mesh, &steel(0.3), 1.0, c);
        let has = |e: &Estimate, text: &str| {
            assert!(
                e.warnings.iter().any(|w| w.contains(text)),
                "{:?}",
                e.warnings
            );
        };
        let good = case(face("bar.bottom"), face("bar.top"), side, Some(12));

        let mut c = good.clone();
        c.loads.push(Load {
            at: away(),
            force: side,
        });
        c.fixed.push(away());
        let e = run(&mesh, &c).unwrap();
        has(&e, "Load 2 touches no material");
        has(&e, "Support 2 touches no material");
        assert!(norm(sub(e.load, side)) < 1e-12);

        let mut c = good.clone();
        c.loads[0].force = [1e6, 0.0, 0.0];
        has(&run(&mesh, &c).unwrap(), "bends too far");

        let far = bar(10.0, 10.0, 20.0).moved(&Pose::shift([30.0, 0.0, 0.0]));
        let mut two = mesh.clone();
        let (points, faces) = (two.positions.len() as u32, two.faces.len() as u32);
        two.positions.extend(&far.positions);
        two.triangles
            .extend(far.triangles.iter().map(|t| t.map(|i| i + points)));
        two.face.extend(far.face.iter().map(|f| f + faces));
        two.faces.extend(far.faces.clone());
        let mut c = good.clone();
        c.fixed = vec![Region::Box([[-6.0, -6.0, -1.0], [6.0, 6.0, 0.1]])];
        c.loads[0].at = Region::Sphere([0.0, 0.0, 60.0], 8.0);
        has(&run(&two, &c).unwrap(), "loose piece");

        let sheet = bar(60.0, 1.0, 60.0);
        has(&run(&sheet, &good).unwrap(), "thinnest wall");

        let mut cancelled = good.clone();
        cancelled.loads.push(Load {
            at: face("bar.top"),
            force: mul(side, -1.0),
        });
        for (c, text) in [
            (case(away(), face("bar.top"), side, Some(12)), "No support"),
            (case(face("bar.bottom"), away(), side, Some(12)), "No load"),
            (
                case(face("bar.bottom"), face("bar.top"), [0.0; 3], Some(12)),
                "The load is zero",
            ),
            (cancelled, "The load is zero"),
            (
                case(face("lid"), face("bar.top"), side, Some(12)),
                "no face \"lid\"",
            ),
        ] {
            let error = run(&mesh, &c).unwrap_err().to_string();
            assert!(error.contains(text), "{error}");
        }
        let mut flat = mesh.clone();
        flat.positions.iter_mut().for_each(|p| p[1] = 0.0);
        let mut broken = mesh.clone();
        broken.positions[0][0] = f64::NAN;
        for bad in [Mesh::default(), flat, broken] {
            assert!(run(&bad, &good).is_err());
        }
        // An open surface has no inside, so any answer will do but a panic.
        let mut open = mesh.clone();
        open.triangles.pop();
        open.face.pop();
        let _ = run(&open, &good);
    }

    const SLENDER: [(V, &str, Option<usize>); 6] = [
        ([200.0, 30.0, 2.0], "steel", Some(80)),
        ([500.0, 50.0, 3.0], "aluminum", Some(80)),
        ([200.0, 100.0, 2.0], "steel", Some(40)),
        ([1000.0, 10.0, 1.0], "steel", Some(200)),
        // These need the multigrid cycle.
        ([200.0, 100.0, 2.0], "steel", None),
        ([500.0, 300.0, 1.0], "steel", None),
    ];

    /// A plate held on its left side with 1 N down on its right. Errors in
    /// percent of the peak against 6 F x / b t² there, and of the deflection.
    fn plate(size: V, metal: &str, cells: Option<usize>, turn: V) -> Result<(f64, f64, Estimate)> {
        let ([l, b, t], pose) = (size, Pose::turn(turn));
        let mesh = shapes::cuboid("bar", size).unwrap().mesh().unwrap();
        let force = pose.direction([0.0, 0.0, -1.0]);
        let c = case(face("bar.left"), face("bar.right"), force, cells);
        let m = &model::materials()[metal];
        let e = estimate(&mesh.moved(&pose), m, 1.0, &c)?;
        let arm = l / 2.0 - pose.inverse().point(e.peak.at)[0];
        let peak = e.peak.stress / (6.0 * arm / (b * t * t)) - 1.0;
        let bend = e.deflection / (4.0 * l.powi(3) / (m.young * b * t.powi(3))) - 1.0;
        Ok((100.0 * peak, 100.0 * bend, e))
    }

    #[test]
    fn a_slender_plate_bends_as_in_the_book() {
        for (size, metal, cells) in SLENDER {
            let (peak, bend, e) = plate(size, metal, cells, [0.0; 3]).unwrap();
            println!(
                "plate {size:?} {metal}: peak {peak:+.1} %, deflection {bend:+.1} %, {} steps",
                e.iterations
            );
            // A wide plate cannot curl beside its clamp, which stiffens it.
            assert!(peak.abs() < 4.0 && (-7.0..1.0).contains(&bend));
        }
    }

    #[test]
    fn a_wall_across_the_grid_is_named() {
        let (peak, bend, e) =
            plate([60.0, 20.0, 2.0], "steel", Some(40), [0.0, 30.0, 0.0]).unwrap();
        println!(
            "slanted plate: peak {peak:+.1} %, deflection {bend:+.1} %, {:?}",
            e.warnings
        );
        assert!(e.warnings[0].contains("at an angle with 1.5 cells"));
        assert!(peak > -43.0 && bend > -43.0);
        let (_, _, e) = plate([60.0, 20.0, 2.0], "steel", Some(20), [0.0, 30.0, 0.0]).unwrap();
        assert!(e.warnings[0].contains("do not trust"), "{:?}", e.warnings);
    }

    #[test]
    fn an_unsolved_case_is_an_error() {
        let mesh = bar(10.0, 10.0, 60.0);
        // Springs on a thousandth of a millimetre do not hold a turn.
        let c = case(
            Region::Sphere([5.0, 5.0, 0.0], 1e-3),
            face("bar.top"),
            [10.0, 0.0, 0.0],
            Some(12),
        );
        let e = estimate(&mesh, &steel(0.3), 1.0, &c);
        let text = e.map(|e| e.peak.stress).unwrap_err().to_string();
        assert!(text.contains("could not be solved"), "{text}");
    }

    #[test]
    #[ignore = "prints the figures of the report; run in release"]
    fn figures() {
        for (size, metal) in [
            ([200.0, 30.0, 2.0], "steel"),
            ([500.0, 50.0, 3.0], "aluminum"),
            ([300.0, 20.0, 2.0], "pla"),
            ([300.0, 20.0, 2.0], "steel"),
            ([200.0, 100.0, 2.0], "steel"),
            ([300.0, 200.0, 1.0], "steel"),
            ([500.0, 300.0, 1.0], "steel"),
            ([1000.0, 500.0, 2.0], "steel"),
            ([3000.0, 20.0, 2.0], "steel"),
            ([2000.0, 1000.0, 1.0], "steel"),
        ] {
            for turn in [[0.0; 3], [20.0, 35.0, 10.0]] {
                match plate(size, metal, None, turn) {
                    Ok((peak, bend, e)) => println!(
                        "plate {size:?} {metal} {turn:?}: {:.2} MPa {peak:+.1}% deflection {bend:+.1}% \
                         cells {} it {} {:.0} ms {:?}",
                        e.peak.stress, e.cells, e.iterations, e.milliseconds, e.warnings
                    ),
                    Err(e) => println!("plate {size:?} {metal} {turn:?}: {e}"),
                }
            }
        }
        for turn in [[0.0; 3], [0.0, 30.0, 0.0], [20.0, 35.0, 10.0]] {
            for cells in [10, 20, 30, 50, 80, 120, 160] {
                let (d, s, e) = cantilever(cells, turn);
                println!(
                    "cantilever {turn:?} n={cells}: across {:.1} deflection {d:+.2}% stress {s:.2}% \
                     peak {:.2} raw {:.2} (root 60) cells {} it {} {:.0} ms bal {:.6} vol {:.2e}",
                    10.0 / e.cell[0],
                    e.peak.stress,
                    e.raw.stress,
                    e.cells,
                    e.iterations,
                    e.milliseconds,
                    e.balance,
                    e.volume / 1e4 - 1.0
                );
            }
        }
        for turn in [[0.0; 3], [20.0, 35.0, 10.0]] {
            for cells in [10, 20, 40, 80] {
                let (u, s) = pulled(cells, turn);
                println!("pulled bar {turn:?} n={cells}: stretch {u:+.3}% stress {s:.3}%");
                let (u, s) = twisted(cells, turn);
                println!("twisted bar {turn:?} n={cells}: twist {u:+.2}% stress {s:+.2}%");
            }
            for cells in [Some(30), Some(60), Some(120), Some(200), None] {
                let (k, e) = holed(cells, turn);
                println!(
                    "plate with hole {turn:?} n={cells:?}: Kt {k:.3} ({:+.1}%) at {:.1?} cells {} \
                     h {:.2} wall {:.2?} it {} {:.0} ms {:?}",
                    100.0 * (k / HEYWOOD - 1.0),
                    e.peak.at,
                    e.cells,
                    e.cell[0],
                    e.wall,
                    e.iterations,
                    e.milliseconds,
                    e.warnings
                );
            }
        }
    }
}
