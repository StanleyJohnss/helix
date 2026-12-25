//! The reference models hold together over the whole range of every slider:
//! each part stays closed, in one piece, and exact enough for STEP.
use helix_cad::{Cache, Model, analyze};
use std::collections::BTreeMap;

fn sweep(source: &str) {
    let cache = Cache::default();
    let model = Model::parse(source).unwrap();
    let mut sets = vec![BTreeMap::new()];
    for p in &model.params {
        for v in [p.min, p.max].into_iter().flatten() {
            sets.push(BTreeMap::from([(p.name.clone(), v)]));
        }
    }
    for set in sets {
        let model = Model::with(source, &set).unwrap();
        let built = model
            .build(&cache)
            .unwrap_or_else(|e| panic!("{set:?}: {e:#}"));
        for (part, b) in model.parts.iter().zip(&built) {
            let what = format!("{} {set:?}", part.id);
            assert_eq!(b.mesh.open_edges(), 0, "{what}");
            assert_eq!(b.mesh.pieces().1, 1, "{what}");
            let exact = b.body.as_ref().unwrap().exact().unwrap();
            let brep = meshbrep::reconstruct(&exact, &Default::default())
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            let report = meshbrep::validate(&brep, 1e-6);
            assert!(report.is_valid(), "{what}: {report:?}");
        }
    }
}

macro_rules! models {
    ($($name:ident $file:literal)*) => {$(
        #[test]
        fn $name() {
            sweep(include_str!(concat!("../examples/models/", $file, ".hcad")));
        }
    )*};
}

models! {
    headphone_clip "headphone-clip"
    enclosure "enclosure"
    gearbox "gearbox"
    bolt_and_nut "bolt-and-nut"
    phone_stand "phone-stand"
}

/// Every model in every format, read back by our own importers.
#[test]
fn exports_keep_parts_and_volume() {
    use helix_cad::{
        export::{Bed, Format, write},
        import::{self, import},
    };
    let bed = Bed {
        width: 220.0,
        depth: 220.0,
        height: 250.0,
        gap: 5.0,
    };
    for (name, source) in [
        (
            "clip",
            include_str!("../examples/models/headphone-clip.hcad"),
        ),
        (
            "enclosure",
            include_str!("../examples/models/enclosure.hcad"),
        ),
        ("gearbox", include_str!("../examples/models/gearbox.hcad")),
        ("bolt", include_str!("../examples/models/bolt-and-nut.hcad")),
        ("stand", include_str!("../examples/models/phone-stand.hcad")),
    ] {
        let model = Model::parse(source).unwrap();
        let built = model.build(&Cache::default()).unwrap();
        for (ours, theirs) in [
            (Format::Stl, import::Format::Stl),
            (Format::ThreeMf, import::Format::ThreeMf),
            (Format::Glb, import::Format::Gltf),
            (Format::Step, import::Format::Step),
        ] {
            let file = write(&model, &built, ours, None, Some(&bed)).unwrap();
            for (part, how) in file.parts {
                println!("{name} {part}: {how:?}");
            }
            let printed = matches!(ours, Format::Stl | Format::ThreeMf);
            let kept =
                || (model.parts.iter().zip(&built)).filter(move |(p, _)| !(printed && p.bought));
            let expected: f64 = kept().map(|(_, b)| b.mesh.solid().volume).sum();
            let bodies =
                import(&file.bytes, theirs).unwrap_or_else(|e| panic!("{name} {ours:?}: {e:#}"));
            if ours != Format::Stl {
                assert_eq!(bodies.len(), kept().count(), "{name} {ours:?}");
            }
            let volume: f64 = bodies.iter().map(|b| b.mesh.solid().volume).sum();
            assert!(
                (volume / expected - 1.0).abs() < 0.004,
                "{name} {ours:?}: {volume} instead of {expected}"
            );
            assert!(
                bodies.iter().all(|b| b.mesh.open_edges() == 0),
                "{name} {ours:?}"
            );
        }
    }
}

#[test]
fn the_guide_shows_a_model_that_prints() {
    let start = helix_cad::GUIDE.find("\n{\"schema_version\"").unwrap() + 1;
    let end = start + helix_cad::GUIDE[start..].find("\n\n").unwrap();
    let model = Model::parse(&helix_cad::GUIDE[start..end]).unwrap();
    let built = model.build(&Cache::default()).unwrap();
    let limits = analyze::Limits::default();
    for pair in analyze::clearance(&model, &built, &model.poses(), &limits).unwrap() {
        assert!(pair.warning.is_none(), "{pair:?}");
    }
}
