//! glTF 2.0, binary or JSON with embedded buffers: triangle meshes of the
//! default scene. glTF is Y-up metres.
use super::{Body, Budget, Soup};
use crate::mesh::{Pose, V};
use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use meshbrep::Surface;
use serde_json::Value;

const JSON_LIMIT: usize = 32 << 20;
type Matrix = [[f64; 4]; 3];

struct File<'a> {
    json: Value,
    buffers: Vec<std::borrow::Cow<'a, [u8]>>,
}

pub(super) fn read(bytes: &[u8], budget: &mut Budget) -> Result<Vec<Body>> {
    let (json, bin) = if bytes.starts_with(b"glTF") {
        chunks(bytes)?
    } else {
        (bytes, None)
    };
    ensure!(
        json.len() <= JSON_LIMIT,
        "The glTF description is too large."
    );
    let json: Value = serde_json::from_slice(json).context("This is not a glTF file.")?;
    ensure!(
        json["asset"]["version"]
            .as_str()
            .is_some_and(|v| v.starts_with('2')),
        "Only glTF 2.0 is supported."
    );
    if let Some(needed) = list(&json["extensionsRequired"])
        .iter()
        .filter_map(Value::as_str)
        .find(|e| !e.starts_with("KHR_materials_") && !e.starts_with("KHR_texture_"))
    {
        bail!("The glTF needs the extension {needed}, which is not supported.");
    }
    let mut buffers = vec![];
    let mut left = budget.limits.unpacked;
    for (i, buffer) in list(&json["buffers"]).iter().enumerate() {
        let data = match buffer["uri"].as_str() {
            None => std::borrow::Cow::Borrowed(
                bin.filter(|_| i == 0)
                    .context("The glTF has a buffer without data.")?,
            ),
            Some(uri) if uri.starts_with("data:") => {
                let (kind, text) = uri.split_once(',').context("A broken data: URI.")?;
                ensure!(kind.ends_with(";base64"), "A data: URI that is not base64.");
                ensure!(text.len() / 4 * 3 <= left, "The glTF holds too much data.");
                base64::engine::general_purpose::STANDARD
                    .decode(text)
                    .context("A broken data: URI.")?
                    .into()
            }
            Some(uri) => bail!(
                "This glTF keeps its data in a separate file ({}). Export it as GLB, or with the data embedded.",
                uri.chars().take(100).collect::<String>()
            ),
        };
        left = left
            .checked_sub(data.len())
            .context("The glTF holds too much data.")?;
        buffers.push(data);
    }
    File { json, buffers }.scene(budget)
}

fn chunks(bytes: &[u8]) -> Result<(&[u8], Option<&[u8]>)> {
    let word = |at: usize| {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .context("The GLB file is cut short.")
    };
    ensure!(word(4)? == 2, "Only GLB version 2 is supported.");
    ensure!(
        word(8)? as usize <= bytes.len(),
        "The GLB file is cut short."
    );
    let chunk = |at: usize, kind: &[u8]| -> Result<Option<(&[u8], usize)>> {
        if at + 8 > bytes.len() || bytes.get(at + 4..at + 8) != Some(kind) {
            return Ok(None);
        }
        let end = (at + 8)
            .checked_add(word(at)? as usize)
            .context("The GLB file is cut short.")?;
        let data = bytes
            .get(at + 8..end)
            .context("The GLB file is cut short.")?;
        Ok(Some((data, end)))
    };
    let (json, next) = chunk(12, b"JSON")?.context("The GLB has no description.")?;
    Ok((json, chunk(next, b"BIN\0")?.map(|c| c.0)))
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn index(v: &Value) -> Option<usize> {
    v.as_u64().and_then(|n| usize::try_from(n).ok())
}

fn numbers<const N: usize>(v: &Value, or: [f64; N]) -> [f64; N] {
    let mut out = or;
    for (out, v) in out.iter_mut().zip(list(v)) {
        *out = v.as_f64().unwrap_or(*out);
    }
    out
}

/// A node's own transform: a column-major matrix, or translation, rotation
/// and scale.
fn local(node: &Value) -> Matrix {
    if node["matrix"].is_array() {
        let mut identity = [0.0; 16];
        for i in [0, 5, 10, 15] {
            identity[i] = 1.0;
        }
        let m = numbers(&node["matrix"], identity);
        return [0, 1, 2].map(|i| [m[i], m[4 + i], m[8 + i], m[12 + i]]);
    }
    let t = numbers(&node["translation"], [0.0; 3]);
    let [x, y, z, w] = numbers(&node["rotation"], [0.0, 0.0, 0.0, 1.0]);
    let s = numbers(&node["scale"], [1.0; 3]);
    let n = x * x + y * y + z * z + w * w;
    let k = if n > 0.0 { 2.0 / n } else { 0.0 };
    let r = [
        [
            1.0 - k * (y * y + z * z),
            k * (x * y - z * w),
            k * (x * z + y * w),
        ],
        [
            k * (x * y + z * w),
            1.0 - k * (x * x + z * z),
            k * (y * z - x * w),
        ],
        [
            k * (x * z - y * w),
            k * (y * z + x * w),
            1.0 - k * (x * x + y * y),
        ],
    ];
    [0, 1, 2].map(|i| [r[i][0] * s[0], r[i][1] * s[1], r[i][2] * s[2], t[i]])
}

impl File<'_> {
    /// An accessor's elements as their little-endian bytes.
    fn elements<'b>(
        &'b self,
        accessor: &Value,
        budget: &mut Budget,
        size: fn(u64) -> Result<usize>,
    ) -> Result<(u64, impl Iterator<Item = &'b [u8]> + use<'b>)> {
        let a = &self.json["accessors"][index(accessor).context("The glTF lacks an accessor.")?];
        ensure!(
            a["sparse"].is_null(),
            "Sparse glTF accessors are not supported."
        );
        let kind = a["componentType"].as_u64().unwrap_or(0);
        let size = size(kind)?;
        let count = index(&a["count"]).context("A glTF accessor has no count.")?;
        budget.points(count)?;
        let view = &self.json["bufferViews"]
            [index(&a["bufferView"]).context("A glTF accessor without data is not supported.")?];
        let buffer = index(&view["buffer"])
            .and_then(|b| self.buffers.get(b))
            .context("A glTF view has no buffer.")?;
        let outside = || "The glTF points outside its data.";
        let start = index(&view["byteOffset"]).unwrap_or(0);
        let length = index(&view["byteLength"]).context(outside())?;
        let view_data = start
            .checked_add(length)
            .and_then(|end| buffer.get(start..end))
            .context(outside())?;
        let offset = index(&a["byteOffset"]).unwrap_or(0);
        let stride = index(&view["byteStride"]).unwrap_or(size);
        ensure!(stride >= size && stride <= 252, "A broken glTF stride.");
        let needed = count.checked_sub(1).map_or(Some(0), |n| {
            n.checked_mul(stride)?.checked_add(offset + size)
        });
        let needed = needed
            .filter(|n| *n <= view_data.len())
            .context(outside())?;
        let data = if count == 0 {
            &view_data[..0]
        } else {
            &view_data[offset..needed]
        };
        Ok((kind, data.chunks(stride).map(move |c| &c[..size])))
    }

    fn scene(&self, budget: &mut Budget) -> Result<Vec<Body>> {
        let nodes = list(&self.json["nodes"]);
        let scene = index(&self.json["scene"]).unwrap_or(0);
        let mut roots: Vec<usize> = list(&self.json["scenes"][scene]["nodes"])
            .iter()
            .filter_map(index)
            .collect();
        if roots.is_empty() {
            let mut child = vec![false; nodes.len()];
            for c in nodes.iter().flat_map(|n| list(&n["children"])) {
                if let Some(flag) = index(c).and_then(|c| child.get_mut(c)) {
                    *flag = true;
                }
            }
            roots = (0..nodes.len()).filter(|&i| !child[i]).collect();
        }
        // To millimetres, Z up: (x, y, z) → 1000 (x, -z, y).
        let up = [
            [1000.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, -1000.0, 0.0],
            [0.0, 1000.0, 0.0, 0.0],
        ];
        let mut stack: Vec<(usize, Matrix, usize)> =
            roots.into_iter().rev().map(|r| (r, up, 0)).collect();
        let mut bodies = vec![];
        let mut visits = 0;
        while let Some((i, parent, depth)) = stack.pop() {
            visits += 1;
            ensure!(visits <= 1 << 16, "The glTF places too many nodes.");
            ensure!(depth <= budget.limits.depth, "The glTF nests too deeply.");
            let node = nodes.get(i).context("The glTF refers to a missing node.")?;
            let m = Pose(parent).after(&Pose(local(node))).0;
            for child in list(&node["children"]).iter().rev().filter_map(index) {
                ensure!(stack.len() < 1 << 16, "The glTF places too many nodes.");
                stack.push((child, m, depth + 1));
            }
            if let Some(mesh) = index(&node["mesh"]) {
                // Primitives that are skipped cost time all the same.
                visits += list(&self.json["meshes"][mesh]["primitives"]).len() / 16;
                budget.part(&bodies)?;
                if let Some(body) = self.body(node, mesh, &m, budget)? {
                    bodies.push(body);
                }
            }
        }
        Ok(bodies)
    }

    fn body(
        &self,
        node: &Value,
        mesh: usize,
        m: &Matrix,
        budget: &mut Budget,
    ) -> Result<Option<Body>> {
        let mesh = &self.json["meshes"][mesh];
        let mut soup = Soup::default();
        let mut faces = vec![];
        let mut material = None;
        let primitives = list(&mesh["primitives"]);
        ensure!(
            primitives.len() <= 4096,
            "A glTF mesh has too many primitives."
        );
        for primitive in primitives {
            let mode = primitive["mode"].as_u64().unwrap_or(4);
            if !(4..=6).contains(&mode) {
                continue;
            }
            material = material.or_else(|| index(&primitive["material"]));
            let (_, points) = self.elements(&primitive["attributes"]["POSITION"], budget, |k| {
                ensure!(k == 5126, "Only float glTF positions are supported.");
                Ok(12)
            })?;
            let ids = points
                .map(|p| {
                    let p: V = [0, 4, 8].map(|i| {
                        f64::from(f32::from_le_bytes([p[i], p[i + 1], p[i + 2], p[i + 3]]))
                    });
                    soup.vertex(p)
                })
                .collect::<Result<Vec<_>>>()?;
            let order: Vec<u32> = if primitive["indices"].is_null() {
                ids
            } else {
                let (kind, data) = self.elements(&primitive["indices"], budget, |k| match k {
                    5121 => Ok(1),
                    5123 => Ok(2),
                    5125 => Ok(4),
                    _ => bail!("A broken glTF index type."),
                })?;
                data.map(|b| {
                    let mut word = [0; 4];
                    word[..b.len()].copy_from_slice(b);
                    let i = u32::from_le_bytes(word) as usize;
                    ids.get(i)
                        .copied()
                        .with_context(|| format!("A glTF index of kind {kind} is out of range."))
                })
                .collect::<Result<_>>()?
            };
            let face = faces.len() as u32;
            let count = match mode {
                4 => order.len() / 3,
                _ => order.len().saturating_sub(2),
            };
            budget.triangles(count)?;
            for i in 0..count {
                let t = match mode {
                    4 => [order[3 * i], order[3 * i + 1], order[3 * i + 2]],
                    // A strip turns over every other triangle.
                    5 => [order[i], order[i + 1 + i % 2], order[i + 2 - i % 2]],
                    _ => [order[0], order[i + 1], order[i + 2]],
                };
                soup.triangle(t, face);
            }
            let label = match face {
                0 => "surface".to_owned(),
                n => format!("surface{}", n + 1),
            };
            faces.push((label, Surface::Faceted));
        }
        if soup.triangles.is_empty() {
            return Ok(None);
        }
        let name = node["name"]
            .as_str()
            .or_else(|| mesh["name"].as_str())
            .unwrap_or("mesh");
        let mut body = soup.body(name.to_owned(), m, faces)?;
        if let Some(material) = material.map(|i| &self.json["materials"][i]) {
            body.material = material["name"].as_str().map(str::to_owned);
            let factor = &material["pbrMetallicRoughness"]["baseColorFactor"];
            if factor.is_array() {
                let [r, g, b, _] = numbers(factor, [1.0; 4]);
                body.color = Some([r, g, b].map(srgb));
            }
        }
        Ok(Some(body))
    }
}

fn srgb(c: f64) -> f64 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * libm::pow(c, 1.0 / 2.4) - 0.055
    }
}
