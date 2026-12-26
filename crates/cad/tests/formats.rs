//! Each exported format is read again by a reader written here, which shares
//! nothing with the writer.
mod common;

use common::*;
use helix_cad::{
    export::{Bed, Fidelity, Item, arrange, glb, step, stl, threemf},
    mesh::Pose,
};
use quick_xml::events::Event;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    io::{Cursor, Read},
};

fn placed() -> (Pose, Pose) {
    (
        Pose::IDENTITY,
        Pose::shift([40.0, -5.0, 2.0]).after(&Pose::turn([90.0, 0.0, 30.0])),
    )
}

/// The two-part assembly the format tests export, and its volume.
fn pair<T>(f: impl FnOnce(&[Item], f64) -> T) -> T {
    let (a, b) = (bored(), hollow());
    let (red, steel) = (material("pla"), material("steel"));
    let (at, turned) = placed();
    let mesh = a.mesh.solid().volume + b.mesh.solid().volume;
    let mut items = [item("plate", &a, at, &red), item("box", &b, turned, &steel)];
    items[0].name = "Plate \"№1\" <it's>";
    f(&items, mesh)
}

fn read_stl(bytes: &[u8]) -> Vec<([f32; 3], [V; 3])> {
    let count = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
    assert_eq!(bytes.len(), 84 + 50 * count);
    assert!(!bytes.starts_with(b"solid"));
    bytes[84..]
        .chunks(50)
        .map(|r| {
            let f: Vec<f32> = r[..48]
                .chunks(4)
                .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                .collect();
            let p = |i: usize| [f[i], f[i + 1], f[i + 2]].map(f64::from);
            ([f[0], f[1], f[2]], [p(3), p(6), p(9)])
        })
        .collect()
}

#[test]
fn stl_is_closed_with_unit_normals() {
    pair(|items, expected| {
        let bytes = stl(items).unwrap();
        assert_eq!(bytes, stl(items).unwrap());
        let facets = read_stl(&bytes);
        let triangles: Vec<_> = facets.iter().map(|f| f.1).collect();
        assert_eq!(open(&triangles), 0);
        close(volume(&triangles), expected, 1e-5);
        for (n, [a, b, c]) in &facets {
            let n = n.map(f64::from);
            let u = [0, 1, 2].map(|i| b[i] - a[i]);
            let v = [0, 1, 2].map(|i| c[i] - a[i]);
            let w = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            let size = w.iter().map(|x| x * x).sum::<f64>().sqrt();
            assert!((n.iter().map(|x| x * x).sum::<f64>() - 1.0).abs() < 1e-5);
            assert!((0..3).map(|i| n[i] * w[i] / size).sum::<f64>() > 0.999);
        }
    });
}

/// Colour group, colour, points and triangles.
type Object = (u32, usize, Vec<V>, Vec<[usize; 3]>);

struct Model {
    unit: String,
    /// Ids of every resource.
    ids: HashSet<u32>,
    bases: HashMap<u32, Vec<(String, String)>>,
    objects: HashMap<u32, Object>,
    items: Vec<(u32, Vec<f64>)>,
}

fn read_3mf(bytes: &[u8]) -> Model {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut files = HashMap::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let mut text = String::new();
        f.read_to_string(&mut text).unwrap();
        files.insert(f.name().unwrap().into_owned(), text);
    }
    assert!(files["[Content_Types].xml"].contains("3dmanufacturing-3dmodel+xml"));
    assert!(files["_rels/.rels"].contains("Target=\"/3D/3dmodel.model\""));
    let mut m = Model {
        unit: String::new(),
        ids: HashSet::new(),
        bases: HashMap::new(),
        objects: HashMap::new(),
        items: vec![],
    };
    let mut reader = quick_xml::Reader::from_str(&files["3D/3dmodel.model"]);
    let (mut group, mut object) = (0, 0);
    loop {
        let e = match reader.read_event().unwrap() {
            Event::Start(e) | Event::Empty(e) => e,
            Event::Eof => break,
            _ => continue,
        };
        let a: HashMap<String, String> = e
            .attributes()
            .map(|a| {
                let a = a.unwrap();
                (
                    String::from_utf8(a.key.as_ref().to_vec()).unwrap(),
                    a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        .unwrap()
                        .into_owned(),
                )
            })
            .collect();
        let n = |k: &str| a[k].parse::<f64>().unwrap();
        match e.name().as_ref() {
            b"model" => m.unit = a["unit"].clone(),
            b"basematerials" => {
                group = a["id"].parse().unwrap();
                assert!(m.ids.insert(group));
            }
            b"base" => m
                .bases
                .entry(group)
                .or_default()
                .push((a["name"].clone(), a["displaycolor"].clone())),
            b"object" => {
                object = a["id"].parse().unwrap();
                assert!(object > 0 && m.ids.insert(object));
                let pid = a["pid"].parse().unwrap();
                let index = a["pindex"].parse().unwrap();
                m.objects.insert(object, (pid, index, vec![], vec![]));
            }
            b"vertex" => m
                .objects
                .get_mut(&object)
                .unwrap()
                .2
                .push([n("x"), n("y"), n("z")]),
            b"triangle" => m.objects.get_mut(&object).unwrap().3.push([
                n("v1") as usize,
                n("v2") as usize,
                n("v3") as usize,
            ]),
            b"item" => m.items.push((
                n("objectid") as u32,
                a["transform"]
                    .split(' ')
                    .map(|x| x.parse().unwrap())
                    .collect(),
            )),
            _ => {}
        }
    }
    for (pid, index, vertices, triangles) in m.objects.values() {
        assert!(*index < m.bases[pid].len());
        for t in triangles {
            assert!(t.iter().all(|&i| i < vertices.len()));
            assert!(t[0] != t[1] && t[1] != t[2] && t[0] != t[2]);
        }
    }
    m
}

fn built(m: &Model) -> Vec<Vec<[V; 3]>> {
    m.items
        .iter()
        .map(|(id, t)| {
            let (_, _, vertices, triangles) = &m.objects[id];
            // Row vector times a 4 × 3 matrix.
            let at = |p: V| {
                [0, 1, 2].map(|j| p[0] * t[j] + p[1] * t[3 + j] + p[2] * t[6 + j] + t[9 + j])
            };
            triangles
                .iter()
                .map(|t| t.map(|i| at(vertices[i])))
                .collect()
        })
        .collect()
}

#[test]
fn threemf_has_valid_references_units_and_places() {
    pair(|items, expected| {
        let bytes = threemf(items, None).unwrap();
        assert_eq!(bytes, threemf(items, None).unwrap());
        let m = read_3mf(&bytes);
        assert_eq!((m.unit.as_str(), m.items.len()), ("millimeter", 2));
        assert_eq!(m.bases[&1][1].0, "Steel");
        assert_eq!(m.bases[&1][0].1, "#E8733DFF");
        let parts = built(&m);
        let mut total = 0.0;
        for (part, item) in parts.iter().zip(items) {
            assert_eq!(open(part), 0);
            total += volume(part);
            for (read, wrote) in part.iter().zip(corners(item.mesh, &item.pose)) {
                for (a, b) in read.iter().flatten().zip(wrote.iter().flatten()) {
                    assert!((a - b).abs() < 1e-9);
                }
            }
        }
        close(total, expected, 1e-9);
    });
}

fn bounds(triangles: &[[V; 3]]) -> (V, V) {
    let all = || triangles.iter().flatten();
    (
        [0, 1, 2].map(|i| all().map(|p| p[i]).fold(f64::INFINITY, f64::min)),
        [0, 1, 2].map(|i| all().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max)),
    )
}

#[test]
fn parts_are_laid_out_on_the_bed() {
    let block = bored();
    let pla = material("pla");
    let names: Vec<String> = (0..11).map(|i| format!("p{i}")).collect();
    let items: Vec<Item> = names
        .iter()
        .map(|n| item(n, &block, Pose::shift([500.0, 0.0, 9.0]), &pla))
        .collect();
    let bed = Bed {
        width: 70.0,
        depth: 50.0,
        height: 30.0,
        gap: 3.0,
    };
    let places = arrange(&items, &bed).unwrap();
    // Three fit across and two deep.
    assert_eq!(places.iter().map(|p| p.plate).max(), Some(1));
    let boxes: Vec<(usize, V, V)> = places
        .iter()
        .map(|p| {
            let (lo, hi) = bounds(&corners(&block.mesh, &p.pose));
            assert!(lo[0] > -1e-9 && lo[1] > -1e-9 && lo[2].abs() < 1e-9);
            assert!(hi[0] < bed.width + 1e-9 && hi[1] < bed.depth + 1e-9);
            (p.plate, lo, hi)
        })
        .collect();
    for (i, a) in boxes.iter().enumerate() {
        for b in &boxes[i + 1..] {
            let apart = (0..2)
                .any(|k| a.1[k] - b.2[k] >= bed.gap - 1e-9 || b.1[k] - a.2[k] >= bed.gap - 1e-9);
            assert!(a.0 != b.0 || apart, "{a:?} {b:?}");
        }
    }
    let m = read_3mf(&threemf(&items, Some(&bed)).unwrap());
    let right = built(&m).iter().map(|p| bounds(p).1[0]).fold(0.0, f64::max);
    assert!(right > bed.width);
    let small = Bed { width: 15.0, ..bed };
    let error = arrange(&items, &small).unwrap_err().to_string();
    assert!(
        error.contains("p0") && error.contains("does not fit"),
        "{error}"
    );
}

fn chunks(bytes: &[u8]) -> (Value, &[u8]) {
    assert_eq!(&bytes[..4], b"glTF");
    let word = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
    assert_eq!((word(4), word(8)), (2, bytes.len()));
    let json = word(12);
    assert_eq!((json % 4, &bytes[16..20]), (0, &b"JSON"[..]));
    let bin = 20 + json;
    assert_eq!(
        (word(bin) % 4, &bytes[bin + 4..bin + 8]),
        (0, &b"BIN\0"[..])
    );
    assert_eq!(bin + 8 + word(bin), bytes.len());
    (
        serde_json::from_slice(&bytes[20..bin]).unwrap(),
        &bytes[bin + 8..],
    )
}

#[test]
fn glb_is_aligned_bounded_and_y_up_in_metres() {
    pair(|items, expected| {
        let bytes = glb(items).unwrap();
        assert_eq!(bytes, glb(items).unwrap());
        let (json, bin) = chunks(&bytes);
        assert_eq!(json["asset"]["version"], "2.0");
        assert_eq!(
            json["buffers"][0]["byteLength"].as_u64().unwrap() as usize,
            bin.len()
        );
        let n = |v: &Value| v.as_u64().unwrap() as usize;
        let data = |i: usize| {
            let a = &json["accessors"][i];
            let view = &json["bufferViews"][n(&a["bufferView"])];
            let width = if a["type"] == "VEC3" { 12 } else { 4 };
            let (start, length) = (n(&view["byteOffset"]), n(&view["byteLength"]));
            assert_eq!((start % 4, length), (0, width * n(&a["count"])));
            (a.clone(), &bin[start..start + length])
        };
        let matrix = |node: &Value| -> Vec<f64> {
            node["matrix"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_f64().unwrap())
                .collect()
        };
        let apply = |m: &[f64], p: V| {
            [0, 1, 2].map(|i| m[i] * p[0] + m[4 + i] * p[1] + m[8 + i] * p[2] + m[12 + i])
        };
        let root = &json["nodes"][n(&json["scenes"][0]["nodes"][0])];
        let up = matrix(root);
        // Z of the model becomes Y of the file.
        assert_eq!(apply(&up, [0.0, 0.0, 1000.0]), [0.0, 1.0, 0.0]);
        let mut total = 0.0;
        for (child, item) in root["children"].as_array().unwrap().iter().zip(items) {
            let node = &json["nodes"][n(child)];
            assert_eq!(node["name"], item.name);
            let primitive = &json["meshes"][n(&node["mesh"])]["primitives"][0];
            let floats = |b: &[u8]| -> Vec<V> {
                b.chunks(12)
                    .map(|c| {
                        [0, 4, 8]
                            .map(|i| f64::from(f32::from_le_bytes(c[i..i + 4].try_into().unwrap())))
                    })
                    .collect()
            };
            let (accessor, bytes) = data(n(&primitive["attributes"]["POSITION"]));
            let positions = floats(bytes);
            for i in 0..3 {
                let min = positions.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
                let max = positions
                    .iter()
                    .map(|p| p[i])
                    .fold(f64::NEG_INFINITY, f64::max);
                assert_eq!(accessor["min"][i].as_f64().unwrap() as f32, min as f32);
                assert_eq!(accessor["max"][i].as_f64().unwrap() as f32, max as f32);
            }
            let normals = floats(data(n(&primitive["attributes"]["NORMAL"])).1);
            assert_eq!(normals.len(), positions.len());
            assert!(
                normals
                    .iter()
                    .all(|n| (n.iter().map(|x| x * x).sum::<f64>() - 1.0).abs() < 1e-5)
            );
            let own = matrix(node);
            let triangles: Vec<[V; 3]> = data(n(&primitive["indices"]))
                .1
                .chunks(12)
                .map(|t| {
                    [0, 4, 8].map(|i| {
                        let at = u32::from_le_bytes(t[i..i + 4].try_into().unwrap()) as usize;
                        apply(&up, apply(&own, positions[at]))
                    })
                })
                .collect();
            assert_eq!(open(&triangles), 0);
            total += volume(&triangles);
        }
        close(total * 1e9, expected, 1e-5);
    });
}

/// Statements of the data section by number.
fn statements(text: &str) -> HashMap<u32, String> {
    let data = text.split_once("\nDATA;\n").unwrap().1;
    let data = data.strip_suffix("ENDSEC;\nEND-ISO-10303-21;\n").unwrap();
    let mut out = HashMap::new();
    for line in data.lines() {
        let (id, body) = line.strip_suffix(';').unwrap().split_once('=').unwrap();
        let id = id.strip_prefix('#').unwrap().parse().unwrap();
        assert!(out.insert(id, body.to_owned()).is_none(), "#{id} twice");
    }
    out
}

/// The `#n` outside strings.
fn refs(body: &str) -> Vec<u32> {
    body.split('\'')
        .step_by(2)
        .flat_map(|plain| plain.split('#').skip(1))
        .map(|t| {
            let end = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
            t[..end].parse().unwrap()
        })
        .collect()
}

/// Every reference resolves, every shell is closed with each edge used once
/// each way, and every loop closes. Returns the number of solids.
fn check_step(text: &str) -> usize {
    let s = statements(text);
    for (id, body) in &s {
        for r in refs(body) {
            assert!(s.contains_key(&r), "#{id} refers to missing #{r}");
        }
    }
    let is = |id: u32, kind: &str| s[&id].starts_with(&format!("{kind}("));
    let flag = |id: u32| s[&id].ends_with(".T.)");
    let mut shells = 0;
    for (&shell, body) in &s {
        if !body.starts_with("CLOSED_SHELL(") {
            continue;
        }
        shells += 1;
        let mut uses: HashMap<u32, (u32, u32)> = HashMap::new();
        for face in refs(body) {
            assert!(is(face, "ADVANCED_FACE"), "{shell}");
            let parts = refs(&s[&face]);
            let (_surface, bounds) = parts.split_last().unwrap();
            for &bound in bounds {
                let along = flag(bound);
                let oriented = refs(&s[&refs(&s[&bound])[0]]);
                let ends: Vec<(u32, u32)> = oriented
                    .iter()
                    .map(|&o| {
                        let edge = refs(&s[&o])[0];
                        let vertices = refs(&s[&edge]);
                        assert!(is(edge, "EDGE_CURVE") && is(vertices[0], "VERTEX_POINT"));
                        let count = uses.entry(edge).or_default();
                        if flag(o) == along {
                            count.0 += 1;
                        } else {
                            count.1 += 1;
                        }
                        if flag(o) {
                            (vertices[0], vertices[1])
                        } else {
                            (vertices[1], vertices[0])
                        }
                    })
                    .collect();
                for (i, e) in ends.iter().enumerate() {
                    assert_eq!(e.1, ends[(i + 1) % ends.len()].0, "open loop");
                }
            }
        }
        assert!(
            uses.values().all(|u| *u == (1, 1)),
            "shell #{shell}: {uses:?}"
        );
    }
    assert!(shells > 0);
    s.values()
        .filter(|b| b.starts_with("MANIFOLD_SOLID_BREP(") || b.starts_with("BREP_WITH_VOIDS("))
        .count()
}

fn kinds(text: &str, kind: &str) -> usize {
    statements(text)
        .values()
        .filter(|b| b.starts_with(&format!("{kind}(")))
        .count()
}

#[test]
fn step_is_a_closed_assembly_with_exact_surfaces() {
    pair(|items, _| {
        let out = step(items, "Test assembly").unwrap();
        assert_eq!(out.bytes, step(items, "Test assembly").unwrap().bytes);
        assert!(
            out.parts.iter().all(|p| p.1 == Fidelity::Exact),
            "{:?}",
            out.parts
        );
        let text = String::from_utf8(out.bytes).unwrap();
        assert_eq!(check_step(&text), 2);
        assert_eq!(kinds(&text, "BREP_WITH_VOIDS"), 1);
        assert_eq!(kinds(&text, "NEXT_ASSEMBLY_USAGE_OCCURRENCE"), 2);
        assert_eq!(kinds(&text, "PRODUCT"), 3);
        assert_eq!(kinds(&text, "COLOUR_RGB"), 2);
        assert_eq!(kinds(&text, "CYLINDRICAL_SURFACE"), 5);
        assert_eq!(kinds(&text, "SPHERICAL_SURFACE"), 1);
        assert!(text.contains("SI_UNIT(.MILLI.,.METRE.)"));
        assert!(text.contains("PRODUCT('plate','Plate \"\\X2\\2116\\X0\\1\" <it''s>'"));
    });
}

#[test]
fn step_without_exact_surfaces_is_faceted_and_closed() {
    pair(|items, _| {
        let mut items: Vec<Item> = items.iter().map(|i| Item { brep: None, ..*i }).collect();
        // A refused solid: a face is missing.
        let mut broken = bored();
        broken.brep.faces.pop();
        items[0].brep = Some(broken.brep);
        let out = step(&items, "faceted").unwrap();
        assert!(out.parts.iter().all(|p| p.1 == Fidelity::Faceted));
        let text = String::from_utf8(out.bytes).unwrap();
        assert_eq!(check_step(&text), 2);
        assert_eq!(kinds(&text, "BREP_WITH_VOIDS"), 1);
        assert_eq!(kinds(&text, "CYLINDRICAL_SURFACE"), 0);
        // Coplanar triangles are one face.
        let triangles: usize = items.iter().map(|i| i.mesh.triangles.len()).sum();
        let faces = kinds(&text, "ADVANCED_FACE");
        assert!(faces < triangles, "{faces} faces of {triangles} triangles");
    });
    // Open meshes have no solid.
    let mut a = bored();
    a.mesh.triangles.pop();
    let pla = material("pla");
    let mut open = item("open", &a, Pose::IDENTITY, &pla);
    open.brep = None;
    let error = step(&[open], "x").err().unwrap();
    assert!(format!("{error:#}").contains("not closed"), "{error:#}");
}

#[test]
fn step_writes_every_surface_kind_and_several_shells() {
    let solids = assorted();
    let pla = material("pla");
    let items: Vec<Item> = solids
        .iter()
        .zip(["ring", "cone", "two"])
        .map(|(s, n)| item(n, s, Pose::IDENTITY, &pla))
        .collect();
    let out = step(&items, "assorted").unwrap();
    assert!(out.parts.iter().all(|p| p.1 == Fidelity::Exact));
    let text = String::from_utf8(out.bytes).unwrap();
    // The two blocks are two solids of one part.
    assert_eq!(check_step(&text), 4);
    assert_eq!(kinds(&text, "TOROIDAL_SURFACE"), 1);
    assert_eq!(kinds(&text, "CONICAL_SURFACE"), 1);
}

#[test]
fn bad_input_is_refused() {
    let a = bored();
    let pla = material("pla");
    assert!(stl(&[]).is_err());
    let twice = [
        item("a", &a, Pose::IDENTITY, &pla),
        item("a", &a, Pose::IDENTITY, &pla),
    ];
    assert!(glb(&twice).is_err());
    let mut scaled = Pose::IDENTITY;
    scaled.0[0][0] = 2.0;
    assert!(threemf(&[item("a", &a, scaled, &pla)], None).is_err());
}
