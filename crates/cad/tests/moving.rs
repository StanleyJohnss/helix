//! The example models under load and in motion.
use helix_cad::{Cache, Mesh, Model, motion, stress};

fn load(source: &str) -> (Model, Vec<Mesh>) {
    let model = Model::parse(source).unwrap();
    let built = model.build(&Cache::default()).unwrap();
    (model, built.into_iter().map(|b| b.mesh).collect())
}

#[test]
fn the_hook_holds_two_kilograms() {
    let (model, meshes) = load(include_str!("../examples/models/headphone-clip.hcad"));
    let case = &model.stress[0];
    let part = &model.parts[case.part];
    let found = stress::estimate(&meshes[case.part], &part.material, part.infill, case).unwrap();
    println!(
        "{:.2} MPa, safety {:.1}, bends {:.3} mm, {} cells, {:.0} ms {:?}",
        found.peak.stress,
        found.safety,
        found.deflection,
        found.cells,
        found.milliseconds,
        found.warnings
    );
    assert!((found.load[1] + 20.0).abs() < 0.1);
    assert!((found.reaction[1] - 20.0).abs() < 0.1);
    assert!((1.5..50.0).contains(&found.safety), "{}", found.safety);
    assert!((0.05..5.0).contains(&found.deflection));
}

#[test]
fn the_stand_with_a_phone_does_not_tip() {
    let (model, meshes) = load(include_str!("../examples/models/phone-stand.hcad"));
    let found = motion::stability(&model, &meshes).unwrap();
    println!("{found:?}");
    assert!((0.25..0.6).contains(&found.mass), "{}", found.mass);
    assert!(found.margin > 5.0, "{}", found.margin);
    let push = motion::shove(&model, &meshes, found.toward, found.impulse * 0.5).unwrap();
    println!("{push:?}");
    assert!(!push.fell && push.slid > 1.0, "{push:?}");
    let push = motion::shove(&model, &meshes, found.toward, found.impulse * 2.0).unwrap();
    println!("{push:?}");
    assert!(push.slid > 10.0, "{push:?}");
}

fn within_limits(name: &str, model: &Model, world: &motion::World) {
    for (joint, value) in model.joints.iter().zip(world.values()) {
        if let Some([low, high]) = joint.limits {
            assert!(
                (low - 0.5..=high + 0.5).contains(&value),
                "{name} {}: {value}",
                joint.id
            );
        }
    }
}

/// The pin sits in the bore of the rest, right on the hinge: that contact once
/// threw the rest around by more than a turn.
#[test]
fn a_free_hinge_falls_to_its_stop() {
    let source = include_str!("../examples/models/phone-stand.hcad");
    let (model, meshes) = load(source);
    let mut held = motion::World::new(&model, &meshes).unwrap();
    let free = source.replace(", \"friction\": 400", "");
    assert_ne!(free, source);
    let model = Model::parse(&free).unwrap();
    let mut loose = motion::World::new(&model, &meshes).unwrap();
    for _ in 0..90 {
        held.step(1.0 / 60.0);
        loose.step(1.0 / 60.0);
        within_limits("stand", &model, &loose);
    }
    assert!((held.values()[0] - 68.0).abs() < 1.0, "{:?}", held.values());
    assert!(loose.values()[0].abs() < 0.5, "{:?}", loose.values());
}

#[test]
fn every_example_moves_without_flying_apart() {
    for (name, source) in [
        (
            "enclosure",
            include_str!("../examples/models/enclosure.hcad"),
        ),
        ("gearbox", include_str!("../examples/models/gearbox.hcad")),
        ("bolt", include_str!("../examples/models/bolt-and-nut.hcad")),
        ("stand", include_str!("../examples/models/phone-stand.hcad")),
    ] {
        let (model, meshes) = load(source);
        let start = std::time::Instant::now();
        let mut world = motion::World::new(&model, &meshes).unwrap();
        let made = start.elapsed();
        let before = world.poses();
        let start = std::time::Instant::now();
        let mut slowest = 0.0f64;
        for _ in 0..90 {
            let frame = std::time::Instant::now();
            world.step(1.0 / 60.0);
            slowest = slowest.max(frame.elapsed().as_secs_f64() * 1e3);
            within_limits(name, &model, &world);
        }
        println!(
            "{name}: made in {made:.0?}, {:.2} ms a frame, slowest {slowest:.1}, values {:.1?}, {:?}",
            start.elapsed().as_secs_f64() * 1e3 / 90.0,
            world.values(),
            world.notes
        );
        for (part, (a, b)) in model.parts.iter().zip(before.iter().zip(world.poses())) {
            let [a, b] = [a, &b].map(|p| p.point([0.0; 3]));
            let far = helix_cad::mesh::norm(helix_cad::mesh::sub(a, b));
            assert!(far < 150.0, "{name} {}: {far} mm", part.id);
        }
        if name == "gearbox" {
            let turned = world.values();
            assert!(turned[0].abs() > 30.0, "{turned:?}");
        }
    }
}
