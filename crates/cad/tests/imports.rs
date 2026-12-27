//! Round trips through the exporters, and files other programs would write.
mod common;

use common::*;
use helix_cad::{
    export::{glb, step, stl, threemf},
    import::{Body, Format, Limits, import, import_with},
    mesh::Pose,
};
use std::io::{Cursor, Write};

fn world(body: &Body) -> Vec<[V; 3]> {
    corners(&body.mesh, &body.pose)
}

fn round_trip(format: Format, write: fn(&[helix_cad::export::Item]) -> Vec<u8>, within: f64) {
    let (a, b) = (bored(), hollow());
    let (pla, steel) = (material("pla"), material("steel"));
    let turned = Pose::shift([40.0, -5.0, 2.0]).after(&Pose::turn([90.0, 0.0, 30.0]));
    let items = [
        item("plate", &a, Pose::IDENTITY, &pla),
        item("box", &b, turned, &steel),
    ];
    let bodies = import(&write(&items), format).unwrap();
    assert_eq!(bodies.len(), 2);
    for (body, item) in bodies.iter().zip(&items) {
        assert_eq!(body.name, item.name);
        assert_eq!(body.mesh.open_edges(), 0, "{format:?} {}", body.name);
        assert_eq!(body.mesh.face.len(), body.mesh.triangles.len());
        close(volume(&world(body)), item.mesh.solid().volume, within);
        assert_eq!(body.material.as_deref(), Some(item.material.name.as_str()));
        let color = body.color.unwrap();
        for i in 0..3 {
            assert!(
                (color[i] - item.material.color[i]).abs() < 0.005,
                "{color:?}"
            );
        }
        // The same place: the centre of the box around it.
        let middle = |t: &[[V; 3]]| {
            [0, 1, 2].map(|i| {
                let all = t.iter().flatten().map(|p| p[i]);
                (all.clone().fold(f64::INFINITY, f64::min) + all.fold(f64::NEG_INFINITY, f64::max))
                    / 2.0
            })
        };
        let (read, wrote) = (
            middle(&world(body)),
            middle(&corners(item.mesh, &item.pose)),
        );
        for i in 0..3 {
            assert!((read[i] - wrote[i]).abs() < 0.05, "{read:?} {wrote:?}");
        }
    }
}

#[test]
fn threemf_round_trip() {
    round_trip(Format::ThreeMf, |i| threemf(i, None).unwrap(), 1e-9);
}

#[test]
fn glb_round_trip() {
    round_trip(Format::Gltf, |i| glb(i).unwrap(), 1e-5);
}

#[test]
fn step_round_trip() {
    round_trip(Format::Step, |i| step(i, "pair").unwrap().bytes, 3e-3);
}

#[test]
fn step_reads_every_surface_and_the_faceted_form() {
    let solids = assorted();
    let pla = material("pla");
    for faceted in [false, true] {
        for (solid, name) in solids.iter().zip(["ring", "cone", "two"]) {
            let mut it = item(name, solid, Pose::IDENTITY, &pla);
            if faceted {
                it.brep = None;
            }
            let bytes = step(&[it], name).unwrap().bytes;
            let bodies = import(&bytes, Format::Step).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            let total: f64 = bodies.iter().map(|b| volume(&world(b))).sum();
            assert!(bodies.iter().all(|b| b.mesh.open_edges() == 0), "{name}");
            close(total, solid.mesh.solid().volume, 0.01);
        }
    }
}

#[test]
fn stl_round_trip() {
    let a = bored();
    let pla = material("pla");
    let bytes = stl(&[item("plate", &a, Pose::IDENTITY, &pla)]).unwrap();
    let bodies = import(&bytes, Format::Stl).unwrap();
    assert_eq!((bodies.len(), bodies[0].mesh.open_edges()), (1, 0));
    close(volume(&world(&bodies[0])), a.mesh.solid().volume, 1e-5);
    assert!(import(&bytes[..bytes.len() - 7], Format::Stl).is_err());
}

const TETRAHEDRON: [V; 4] = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
const SIDES: [[usize; 3]; 4] = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];

fn ascii_stl() -> String {
    let mut s = String::from("solid tetra\n");
    for t in SIDES {
        s.push_str(" facet normal 0 0 0\n  outer loop\n");
        for i in t {
            let [x, y, z] = TETRAHEDRON[i];
            s.push_str(&format!("   vertex {x} {y} {z}\n"));
        }
        s.push_str("  endloop\n endfacet\n");
    }
    s.push_str("endsolid tetra\n");
    s
}

#[test]
fn text_and_binary_stl_whatever_the_first_word() {
    let text = import(ascii_stl().as_bytes(), Format::Stl).unwrap();
    assert_eq!(
        (text[0].name.as_str(), text[0].mesh.open_edges()),
        ("tetra", 0)
    );
    close(volume(&world(&text[0])), 1.0 / 6.0, 1e-12);
    let a = bored();
    let pla = material("pla");
    let mut binary = stl(&[item("p", &a, Pose::IDENTITY, &pla)]).unwrap();
    binary[..11].copy_from_slice(b"solid facet");
    assert_eq!(
        import(&binary, Format::Stl).unwrap()[0].mesh.open_edges(),
        0
    );
    let cut = &ascii_stl()[..200];
    assert!(import(cut.as_bytes(), Format::Stl).is_err());
    // An open mesh is read and says so.
    let open = ascii_stl().replacen("facet normal", "nothing", 1);
    let open = open.replacen("endfacet", "", 1);
    let open: String = open
        .lines()
        .filter(|l| !l.contains("vertex 0 0 0"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(import(open.as_bytes(), Format::Stl).is_err());
}

#[test]
fn obj_with_concave_faces_names_and_negative_indices() {
    // An L-shaped prism of volume 3, and a lone triangle.
    let outline = [(0, 0), (2, 0), (2, 1), (1, 1), (1, 2), (0, 2)];
    let mut s = String::from("o ell\nusemtl wood\n");
    for z in [0, 1] {
        for (x, y) in outline {
            s.push_str(&format!("v {x} {y} {z}\n"));
        }
    }
    s.push_str("g bottom\nf 6 5 4 3 2 1\ng top\nf 7/1/1 8/2/1 9 10 11 12\ng sides\n");
    for i in 0..6 {
        let j = (i + 1) % 6;
        s.push_str(&format!("f {} {} {} {}\n", i + 1, j + 1, j + 7, i + 7));
    }
    s.push_str("o flap\nv 5 0 0\nv 6 0 0\nv 5 1 0\nf -3 -2 -1\n");
    let bodies = import(s.as_bytes(), Format::Obj).unwrap();
    assert_eq!(bodies.len(), 2);
    let ell = &bodies[0];
    assert_eq!((ell.name.as_str(), ell.mesh.open_edges()), ("ell", 0));
    assert_eq!(ell.material.as_deref(), Some("wood"));
    let labels: Vec<_> = ell.mesh.faces.iter().map(|f| f.label.as_str()).collect();
    assert_eq!(labels, ["bottom", "top", "sides"]);
    close(volume(&world(ell)), 3.0, 1e-12);
    close(ell.mesh.faces[0].area, 3.0, 1e-12);
    assert_eq!(bodies[1].mesh.open_edges(), 3);
    assert!(import(b"v 0 0 0\nf 1 2 3\n", Format::Obj).is_err());
}

#[test]
fn an_imported_obj_assembly_keeps_its_geometry_in_every_export_format() {
    use helix_cad::{export, import, mesh::Bounds};

    // A 2 × 3 × 5 block and a tetrahedron with perpendicular edges 3, 4, 6.
    // OBJ has global vertex numbers. The second object counts from the end.
    let obj = b"o Block
v -2 0 0
v 0 0 0
v 0 3 0
v -2 3 0
v -2 0 5
v 0 0 5
v 0 3 5
v -2 3 5
f 4 3 2 1
f 5 6 7 8
f 1 2 6 5
f 2 3 7 6
f 3 4 8 7
f 4 1 5 8
o Wedge
v 7 1 -1
v 10 1 -1
v 7 5 -1
v 7 1 5
f -4 -2 -3
f -4 -3 -1
f -4 -1 -2
f -3 -2 -1
";
    let (model, built) = import::model("Pair", import(obj, Format::Obj).unwrap());
    for (write, read) in [
        (export::Format::Step, Format::Step),
        (export::Format::ThreeMf, Format::ThreeMf),
        (export::Format::Glb, Format::Gltf),
        (export::Format::Stl, Format::Stl),
    ] {
        let file = export::write(&model, &built, write, None, None).unwrap();
        let bodies = import(&file.bytes, read).unwrap();
        // STL flattens the assembly into one mesh with two distinct shells.
        if read == Format::Stl {
            assert_eq!(bodies.len(), 1);
            assert_eq!(bodies[0].mesh.pieces().1, 2);
        } else {
            assert_eq!(bodies.len(), 2);
            for (body, (name, expected)) in bodies.iter().zip([("Block", 30.0), ("Wedge", 12.0)]) {
                assert_eq!(body.name, name, "{read:?}");
                close(volume(&world(body)), expected, 1e-6);
            }
        }
        let triangles: Vec<_> = bodies.iter().flat_map(world).collect();
        assert_eq!(open(&triangles), 0, "{read:?}");
        close(volume(&triangles), 42.0, 1e-6);
        let bounds = Bounds::of(triangles.into_iter().flatten()).unwrap();
        for (actual, expected) in [
            (bounds.min, [-2.0, 0.0, -1.0]),
            (bounds.max, [10.0, 5.0, 5.0]),
        ] {
            for (a, b) in actual.into_iter().zip(expected) {
                assert!((a - b).abs() < 1e-6, "{read:?}: {bounds:?}");
            }
        }
    }
}

fn archive(model: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("3D/3dmodel.model", options).unwrap();
    zip.write_all(model.as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}

fn model(unit: &str, resources: &str, build: &str) -> Vec<u8> {
    archive(&format!(
        "<?xml version=\"1.0\"?><model unit=\"{unit}\"><resources>{resources}</resources><build>{build}</build></model>"
    ))
}

fn tetrahedron_object(id: u32) -> String {
    let mut s = format!("<object id=\"{id}\" name=\"tetra\"><mesh><vertices>");
    for [x, y, z] in TETRAHEDRON {
        s.push_str(&format!("<vertex x=\"{x}\" y=\"{y}\" z=\"{z}\"/>"));
    }
    s.push_str("</vertices><triangles>");
    for [a, b, c] in SIDES {
        s.push_str(&format!("<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"/>"));
    }
    s + "</triangles></mesh></object>"
}

#[test]
fn threemf_components_units_and_mirrors() {
    let resources = tetrahedron_object(1)
        + "<object id=\"2\"><components><component objectid=\"1\" transform=\"2 0 0 0 2 0 0 0 2 10 0 0\"/><component objectid=\"1\" transform=\"-1 0 0 0 1 0 0 0 1 0 0 0\"/></components></object>";
    let bytes = model("inch", &resources, "<item objectid=\"2\"/>");
    let bodies = import(&bytes, Format::ThreeMf).unwrap();
    assert_eq!(bodies.len(), 2);
    let cube = 25.4f64.powi(3) / 6.0;
    close(volume(&world(&bodies[0])), 8.0 * cube, 1e-12);
    close(volume(&world(&bodies[1])), cube, 1e-12);
    assert_eq!(bodies[0].pose.point([0.0; 3]), [254.0, 0.0, 0.0]);
    assert_eq!(bodies[1].mesh.open_edges(), 0);
}

#[test]
fn hostile_3mf_is_bounded() {
    // Each object places the one before it twice: 2^30 instances.
    let mut resources = tetrahedron_object(1);
    for id in 2..32 {
        let last = id - 1;
        resources.push_str(&format!(
            "<object id=\"{id}\"><components><component objectid=\"{last}\"/><component objectid=\"{last}\"/></components></object>"
        ));
    }
    let bytes = model("millimeter", &resources, "<item objectid=\"31\"/>");
    assert!(import(&bytes, Format::ThreeMf).is_err());
    let cycle = "<object id=\"1\"><components><component objectid=\"1\"/></components></object>";
    assert!(
        import(
            &model("millimeter", cycle, "<item objectid=\"1\"/>"),
            Format::ThreeMf
        )
        .is_err()
    );
    // A small file that unpacks to a large one.
    let bomb = archive(&" ".repeat(4 << 20));
    assert!(bomb.len() < 1 << 20);
    let limits = Limits {
        unpacked: 1 << 20,
        ..Limits::default()
    };
    let error = import_with(&bomb, Format::ThreeMf, &limits).unwrap_err();
    assert!(error.to_string().contains("unpacks"), "{error}");
}

#[test]
fn limits_apply() {
    let a = bored();
    let pla = material("pla");
    let items = [item("p", &a, Pose::IDENTITY, &pla)];
    let few = Limits {
        triangles: 100,
        ..Limits::default()
    };
    for (bytes, format) in [
        (stl(&items).unwrap(), Format::Stl),
        (threemf(&items, None).unwrap(), Format::ThreeMf),
        (glb(&items).unwrap(), Format::Gltf),
        (step(&items, "x").unwrap().bytes, Format::Step),
    ] {
        assert!(import_with(&bytes, format, &few).is_err(), "{format:?}");
    }
    let small = Limits {
        input: 10,
        ..Limits::default()
    };
    assert!(import_with(b"solid x\nfacet", Format::Stl, &small).is_err());
    let deep = format!("ISO-10303-21;\nDATA;\n#1=A({}", "(".repeat(100_000));
    assert!(import(deep.as_bytes(), Format::Step).is_err());
}

fn gltf(uri: &str) -> String {
    format!(
        r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],
"nodes":[{{"mesh":0,"name":"t","translation":[0,1,0],"scale":[2,2,2]}}],
"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}],
"accessors":[{{"bufferView":0,"componentType":5126,"count":4,"type":"VEC3"}},{{"bufferView":1,"componentType":5121,"count":12,"type":"SCALAR"}}],
"bufferViews":[{{"buffer":0,"byteLength":48}},{{"buffer":0,"byteOffset":48,"byteLength":12}}],
"buffers":[{{"byteLength":60,"uri":"{uri}"}}]}}"#
    )
}

#[test]
fn gltf_with_embedded_data_and_without() {
    use base64::Engine as _;
    let mut data: Vec<u8> = TETRAHEDRON
        .iter()
        .flatten()
        .flat_map(|&x| (x as f32).to_le_bytes())
        .collect();
    data.extend(SIDES.iter().flatten().map(|&i| i as u8));
    let data = base64::engine::general_purpose::STANDARD.encode(data);
    let text = gltf(&format!("data:application/octet-stream;base64,{data}"));
    let bodies = import(text.as_bytes(), Format::Gltf).unwrap();
    assert_eq!(bodies[0].mesh.open_edges(), 0);
    // Metres scaled by two, and Y up becomes Z up.
    close(volume(&world(&bodies[0])), 8e9 / 6.0, 1e-12);
    let at = bodies[0].pose.point([0.0; 3]);
    assert!(
        (at[2] - 1000.0).abs() < 1e-9 && at[1].abs() < 1e-9,
        "{at:?}"
    );
    let error = import(gltf("mesh.bin").as_bytes(), Format::Gltf).unwrap_err();
    assert!(
        error.to_string().contains("separate file (mesh.bin)"),
        "{error}"
    );
}

#[test]
fn step_names_what_it_cannot_read() {
    let a = bored();
    let pla = material("pla");
    let text = String::from_utf8(
        step(&[item("p", &a, Pose::IDENTITY, &pla)], "x")
            .unwrap()
            .bytes,
    )
    .unwrap();
    let other = text.replace("CYLINDRICAL_SURFACE", "SURFACE_OF_REVOLUTION");
    let error = import(other.as_bytes(), Format::Step).unwrap_err();
    assert!(
        format!("{error:#}").contains("SURFACE_OF_REVOLUTION"),
        "{error:#}"
    );
    assert!(import(b"hello", Format::Step).is_err());
    assert_eq!(Format::of("a/b.STP"), Some(Format::Step));
    assert_eq!(Format::of("a.gltf"), Some(Format::Gltf));
    assert_eq!(Format::of("a.txt"), None);
}
