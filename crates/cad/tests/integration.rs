//! Exercise the public model builder, exporters and readers with a small assembly.
use helix_cad::{
    Cache, Model,
    export::{self, Fidelity, Format},
    import::{Format as Input, import},
};

fn assembly() -> Model {
    Model::parse(
        r#"{
        "schema_version": 1,
        "parts": [
            {"id":"plate", "material":"pla", "shape":{"op":"box","size":[20,10,2]}},
            {"id":"cap", "material":"steel", "at":[30,-5,2], "shape":{"op":"box","size":[4,6,8]}}
        ]
    }"#,
    )
    .unwrap()
}

fn round_trip(write: Format, read: Input) {
    let model = assembly();
    let built = model.build(&Cache::default()).unwrap();
    let file = export::write(&model, &built, write, None, None).unwrap();
    if write == Format::Step {
        assert_eq!(
            file.parts,
            [
                ("plate".into(), Fidelity::Exact),
                ("cap".into(), Fidelity::Exact)
            ]
        );
    }
    let parts = import(&file.bytes, read).unwrap();
    assert_eq!(parts.len(), 2);
    for (part, expected) in parts.iter().zip(&model.parts) {
        assert_eq!(part.name, expected.name);
        assert_eq!(part.material.as_ref(), Some(&expected.material.name));
        assert_eq!(part.mesh.open_edges(), 0);
        let (volume, center) = if part.name == model.parts[0].name {
            (400.0, [0.0, 0.0, 1.0])
        } else {
            (192.0, [30.0, -5.0, 6.0])
        };
        let mesh = part.mesh.moved(&part.pose);
        assert!((mesh.solid().volume - volume).abs() < 0.001);
        for (actual, expected) in mesh.bounds().center().into_iter().zip(center) {
            assert!((actual - expected).abs() < 0.001);
        }
    }
}

#[test]
fn threemf_round_trip() {
    round_trip(Format::ThreeMf, Input::ThreeMf);
}

#[test]
fn glb_round_trip() {
    round_trip(Format::Glb, Input::Gltf);
}

#[test]
fn step_round_trip() {
    round_trip(Format::Step, Input::Step);
}

#[test]
fn stl_round_trip() {
    let model = assembly();
    let built = model.build(&Cache::default()).unwrap();
    let bytes = export::write(&model, &built, Format::Stl, Some(0), None)
        .unwrap()
        .bytes;
    let bodies = import(&bytes, Input::Stl).unwrap();
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0].mesh.open_edges(), 0);
    assert!((bodies[0].mesh.solid().volume - 400.0).abs() < 1e-5);
    assert!(import(&bytes[..bytes.len() - 7], Input::Stl).is_err());
}

#[test]
fn obj_keeps_named_parts_and_relative_indices() {
    let obj = b"o plate\nv 0 0 0\nv 4 0 0\nv 4 6 0\nv 0 6 0\nf 1 2 3 4\n\
                o lid\nv 0 0 3\nv 2 0 3\nv 0 2 3\nf -3 -2 -1\n";
    let parts = import(obj, Input::Obj).unwrap();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].name, "plate");
    assert_eq!(parts[0].mesh.area(), 24.0);
    assert_eq!(parts[1].name, "lid");
    assert_eq!(parts[1].mesh.area(), 2.0);
}

#[test]
fn print_layout_refuses_a_part_that_does_not_fit() {
    let model = assembly();
    let built = model.build(&Cache::default()).unwrap();
    let bed = export::Bed {
        width: 5.0,
        depth: 5.0,
        height: 5.0,
        gap: 1.0,
    };
    assert!(export::write(&model, &built, Format::ThreeMf, None, Some(&bed)).is_err());
}
