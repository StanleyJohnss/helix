//! Mix damaged .hcad text with valid JSON that reaches the expression and graph readers.
#[path = "../../../scripts/fuzz.rs"]
mod fuzz;

use fuzz::Rng;
use helix_cad_schema::{Model, fields::Scope, revise};
use serde_json::json;
use std::collections::BTreeMap;

const MODEL: &str = r#"{
    "schema_version": 1, "params": {"w":8,"r":"w / 2"},
    "parts": [
        {"id":"a","shape":{"op":"box","size":["w",4,2]}},
        {"id":"b","shape":{"op":"sphere","r":"r"}},
        {"id":"c","shape":{"op":"use","shape":"gear"}}
    ],
    "shapes": {"gear":{"op":"gear","module":1,"teeth":24,"h":4}}
}"#;

fn expression(rng: &mut Rng) -> String {
    let depth = rng.below(129);
    let samples = [
        "if(1e-2 < 2, abs(-7 % 5), atan2(0, 1))",
        "clamp(sqrt(-1), 0, 1)",
        "1e308 * 9",
        "hypot(1, 2) / (3 - 3)",
        "NaN + Inf",
        "w - 2 * r",
        "π + 1",
    ];
    match rng.below(4) {
        0 => format!("{}1{}", "abs(".repeat(depth), ")".repeat(depth)),
        1 => "2^".repeat(depth) + "1",
        _ => {
            let sample = samples[rng.below(samples.len())];
            String::from_utf8_lossy(&rng.mutate(sample.as_bytes())).into_owned()
        }
    }
}

fn document(seed: u64, rng: &mut Rng, formula: &str) -> String {
    let mut model: serde_json::Value = serde_json::from_str(MODEL).unwrap();
    match seed % 7 {
        0 => return String::from_utf8_lossy(&rng.mutate(MODEL.as_bytes())).into_owned(),
        1 => {
            let depth = rng.below(512);
            let nested = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
            return MODEL.replace("[\"w\",4,2]", &nested);
        }
        2 => {
            let count = 1 + rng.below(120);
            let depth = rng.below(65);
            for i in 0..count {
                let next = if i + 1 == count && rng.below(2) == 0 {
                    rng.below(count)
                } else {
                    i + 1
                };
                model["params"][format!("p{i}")] =
                    format!("{}p{next}{}", "abs(".repeat(depth), ")".repeat(depth)).into();
            }
            model["params"][format!("p{count}")] = 1.into();
        }
        3 => {
            let numbers = [
                "NaN",
                "Infinity",
                "-Inf",
                "1e999",
                "-1e308",
                "1e-310",
                "100000.01",
            ];
            let n = numbers[rng.below(numbers.len())];
            return MODEL.replace("\"id\":\"a\"", &format!("\"id\":\"a\",\"at\":[0,{n},0]"));
        }
        4 => {
            let values = [0.0, -1.0, 2.0, 1e-30, 1e308];
            let mut value = || values[rng.below(values.len())];
            model["joints"] = json!([
                {"id":"lead","type":"prismatic","parent":"a","child":"b","value":value()},
                {"id":"tail","type":"prismatic","parent":"b","child":"c","value":value(),"follows":"lead","ratio":value()}
            ]);
            if rng.below(3) == 0 {
                model["joints"][0]["follows"] = "tail".into();
            }
        }
        5 => {
            // Shallow declarations can still link to themselves or to a missing shape.
            let count = 1 + rng.below(50);
            for i in 0..count {
                let next = rng.below(count + 1);
                model["shapes"][format!("s{i}")] = json!({"op":"use","shape":format!("s{next}")});
            }
            model["shapes"]["gear"] = json!({"op":"use","shape":"s0"});
        }
        _ => model["parts"][0]["at"] = json!([0, formula, 0]),
    }
    model.to_string()
}

#[test]
#[ignore]
fn fuzz_hcad() {
    fuzz::run(|seed, rng| {
        let formula = expression(rng);
        if let Ok(value) = Scope::default().eval(&formula) {
            assert!(value.is_finite(), "seed {seed}");
        }
        let source = document(seed, rng, &formula);
        if let Ok(model) = Model::parse(&source) {
            assert_eq!(model.params.len(), model.scope.values.len(), "seed {seed}");
            assert!(
                model.params.iter().all(|p| p.value.is_finite()),
                "seed {seed}"
            );
            for joint in &model.joints {
                assert!(joint.value.is_finite(), "seed {seed}: {joint:?}");
                assert!(
                    joint.follows.is_none_or(|(_, ratio)| ratio.is_finite()),
                    "seed {seed}: {joint:?}"
                );
            }
            for pose in model.poses() {
                assert!(
                    pose.0.iter().flatten().all(|x| x.is_finite()),
                    "seed {seed}: {pose:?}, joints {:?}",
                    model.joints
                );
            }
            assert!(
                revise::compare(&source, &source).unwrap().is_empty(),
                "seed {seed}"
            );
            if let Some(param) = model.params.first() {
                let invalid = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY][rng.below(3)];
                let set = BTreeMap::from([(param.name.clone(), invalid)]);
                assert!(Model::with(&source, &set).is_err(), "seed {seed}");
            }
        }
    });
}
