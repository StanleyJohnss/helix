//! The reference models hold together over the whole range of every slider:
//! each part stays closed, in one piece, and exact enough for STEP.
use helix_cad::{Cache, Model};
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
            let exact = b.body.exact().unwrap();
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
