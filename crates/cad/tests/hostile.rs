//! Files made to be slow. Each must be answered in bounded time.
use helix_cad::import::{Format, import};
use std::time::Instant;

fn step_face(points: impl Iterator<Item = (f64, f64)>, faces: usize) -> String {
    let mut s = String::from(
        "ISO-10303-21;\nDATA;\n#1=(GLOBAL_UNIT_ASSIGNED_CONTEXT((#2))REPRESENTATION_CONTEXT('',''));\n#2=(LENGTH_UNIT()SI_UNIT(.MILLI.,.METRE.));\n#3=CARTESIAN_POINT('',(0.,0.,0.));\n#4=AXIS2_PLACEMENT_3D('',#3,$,$);\n#5=PLANE('',#4);\n",
    );
    let mut refs = vec![];
    for (i, (x, y)) in points.enumerate() {
        s.push_str(&format!(
            "#{}=CARTESIAN_POINT('',({x:?},{y:?},0.));\n",
            100 + i
        ));
        refs.push(format!("#{}", 100 + i));
    }
    s.push_str(&format!("#6=POLY_LOOP('',({}));\n#7=FACE_OUTER_BOUND('',#6,.T.);\n#8=FACE_SURFACE('',(#7),#5,.T.);\n", refs.join(",")));
    s.push_str(&format!(
        "#9=CLOSED_SHELL('',({}));\n#10=FACETED_BREP('',#9);\nENDSEC;\n",
        vec!["#8"; faces].join(",")
    ));
    s
}

#[track_caller]
fn answered(bytes: &[u8], format: Format, name: &str) {
    let start = Instant::now();
    let result = import(bytes, format).map(|b| b.len());
    println!(
        "{name}: {:?} in {:?}",
        result.map_err(|e| e.to_string()),
        start.elapsed()
    );
    assert!(start.elapsed().as_secs() < 60, "{name}");
}

#[test]
fn large_degenerate_polygons() {
    let n = 10_000;
    type Curve = fn(usize) -> (f64, f64);
    let shapes: [(&str, Curve); 4] = [
        ("one point", |_| (1.0, 1.0)),
        ("a line", |i| (i as f64, 0.0)),
        ("a star", |i| {
            let a = i as f64 * 2.4;
            (
                a.cos() * (1.0 + (i % 7) as f64),
                a.sin() * (1.0 + (i % 5) as f64),
            )
        }),
        ("a comb", |i| {
            ((i / 2) as f64, if i % 4 < 2 { 0.0 } else { 100.0 })
        }),
    ];
    for (name, shape) in shapes {
        let file = step_face((0..n).map(shape), 1000);
        answered(file.as_bytes(), Format::Step, name);
        let mut obj = String::new();
        for i in 0..4096 {
            let (x, y) = shape(i);
            obj.push_str(&format!("v {x} {y} 0\n"));
        }
        let face: Vec<String> = (1..=4096).map(|i| i.to_string()).collect();
        obj.push_str(&format!("f {}\n", face.join(" ")).repeat(1000));
        answered(obj.as_bytes(), Format::Obj, name);
    }
}

#[test]
fn many_links() {
    let mut s = String::from(
        "ISO-10303-21;\nDATA;\n#1=(GLOBAL_UNIT_ASSIGNED_CONTEXT((#2))REPRESENTATION_CONTEXT('',''));\n#2=(LENGTH_UNIT()SI_UNIT(.MILLI.,.METRE.));\n",
    );
    for i in 10..100_000 {
        s.push_str(&format!(
            "#{i}=SHAPE_REPRESENTATION_RELATIONSHIP('','',#3,#4);\n"
        ));
    }
    s.push_str("ENDSEC;\n");
    answered(s.as_bytes(), Format::Step, "links");
    let strings = format!(
        "ISO-10303-21;\nDATA;\n#1=A('{}');\nENDSEC;\n",
        "\\X2\\".repeat(1_000_000)
    );
    answered(strings.as_bytes(), Format::Step, "escapes");
    let primitives = vec!["{\"mode\":0}"; 4096].join(",");
    let children = vec!["1"; 60_000].join(",");
    let gltf = format!(
        "{{\"asset\":{{\"version\":\"2.0\"}},\"nodes\":[{{\"children\":[{children}]}},{{\"mesh\":0}}],\"meshes\":[{{\"primitives\":[{primitives}]}}]}}"
    );
    answered(gltf.as_bytes(), Format::Gltf, "empty instances");
}
