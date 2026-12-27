//! File-level checks for the editor, which works without a geometry engine.
use helix_cad_schema::{Model, fields::Scope, revise};
use serde_json::json;

const MODEL: &str = r#"{
  "schema_version": 1, "title": "Lid — β",
  "params": {
    "width": {"value": 12, "min": 1, "label": "Width (㎜)"},
    "half": "width / 2"
  },
  "parts": [{"id": "lid", "shape": {"op": "box", "size": ["width", "half", 1]}}]
}"#;

fn error(source: &str) -> String {
    format!("{:#}", Model::parse(source).err().expect("invalid model"))
}

#[test]
fn parameter_edit_round_trips_without_reformatting_the_document() {
    let source = format!("\u{feff}{MODEL}\n");
    let edited = revise::set(&source, &[("width".into(), 12.125)]).unwrap();
    assert_eq!(edited, source.replacen("12", "12.125", 1));
    let parsed = Model::parse(&edited).unwrap();
    let params = serde_json::to_value(&parsed.params).unwrap();
    assert_eq!(params[0]["label"], "Width (㎜)");
    assert_eq!(params[1]["formula"], "width / 2");
    assert_eq!(params[1]["value"], 6.0625);
    let changes = revise::compare(&source, &edited).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].at, "param=width");
    let revert = changes[0].revert.unwrap();
    assert_eq!(
        revise::set(&edited, &[("width".into(), revert)]).unwrap(),
        source
    );
}

#[test]
fn duplicate_parameter_maps_cannot_hide_the_sliders() {
    let source = MODEL.replace(r#""params":"#, r#""params": {}, "params":"#);
    let message = error(&source);
    assert!(
        message.contains("duplicate field") && message.contains("params"),
        "{message}"
    );
}

#[test]
fn a_material_color_needs_six_hex_digits() {
    let source = MODEL.replace(
        r#""parts":"#,
        r##""materials": {"ink": {"color": "#+12345"}}, "parts":"##,
    );
    let message = error(&source);
    assert!(
        message.contains("model.materials.ink.color") && message.contains("#rrggbb"),
        "{message}"
    );
}

#[test]
fn expression_errors_locate_the_exact_coordinate() {
    let source = MODEL.replace(r#""id":"#, r#""at": [0, "width / (half - 6)", 0], "id":"#);
    let message = error(&source);
    assert!(
        message.contains("model.parts[0].at[1]") && message.contains("Division by zero"),
        "{message}"
    );
}

#[test]
fn expression_boundaries_include_nested_functions_and_unicode_space() {
    let scope = Scope::default();
    assert_eq!(
        scope
            .eval("if(\u{2003}hypot(3, 4) >= 5, atan2(1, 0), 0)")
            .unwrap(),
        90.0
    );
    let nested = |depth| format!("{}2{}", "abs(".repeat(depth), ")".repeat(depth));
    assert_eq!(scope.eval(&nested(63)).unwrap(), 2.0);
    let message = format!("{:#}", scope.eval(&nested(64)).unwrap_err());
    assert!(message.contains("Too many nested parentheses"), "{message}");
}

fn mechanism(joints: serde_json::Value) -> String {
    let part = |id| json!({"id": id, "shape": {"op": "sphere", "r": 1}});
    json!({
        "schema_version": 1, "parts": [part("a"), part("b"), part("c")],
        "joints": joints
    })
    .to_string()
}

#[test]
fn finite_inputs_must_not_overflow_a_follower() {
    let source = mechanism(json!([
        {"id": "lead", "type": "revolute", "parent": "a", "child": "b", "value": 2},
        {"id": "tail", "type": "revolute", "parent": "a", "child": "c", "follows": "lead", "ratio": 1e308}
    ]));
    let message = error(&source);
    assert!(
        message.contains("model.joints[1].follows") && message.contains("finite"),
        "{message}"
    );
}

#[test]
fn slides_cannot_combine_into_a_nonfinite_placement() {
    let slides = |travel| {
        mechanism(json!([
            {"id": "first", "type": "prismatic", "parent": "a", "child": "b", "value": 1e308},
            {"id": "second", "type": "prismatic", "parent": "b", "child": "c", "value": travel}
        ]))
    };
    let message = error(&slides(1e308));
    assert!(
        message.contains("model.parts[2]") && message.contains("finite"),
        "{message}"
    );
    let model = Model::parse(&slides(-1e308)).unwrap();
    assert_eq!(model.poses()[2].point([0.0; 3]), [0.0; 3]);
}

#[test]
fn comparison_distinguishes_large_finite_slide_positions() {
    let slide = |travel| {
        mechanism(json!([
            {"id": "rail", "type": "prismatic", "parent": "a", "child": "b", "value": travel}
        ]))
    };
    let differences = revise::compare(&slide(1e307), &slide(1e308)).unwrap();
    let movement = differences
        .iter()
        .find(|entry| entry.label == "b")
        .expect("part movement");
    let after = movement.after.as_ref().unwrap();
    assert!(after.ends_with(&revise::number(1e308)), "{after}");
}

#[test]
fn comparison_follows_deep_references_and_stops_on_cycles() {
    // These references form a deep graph even though the JSON itself is shallow.
    let mut model = json!({
        "schema_version": 1,
        "shapes": {},
        "parts": [{"id": "p", "shape": {"op": "use", "shape": "s0"}}]
    });
    for i in 0..8192 {
        model["shapes"][format!("s{i}")] = json!({"op": "use", "shape": format!("s{}", i + 1)});
    }
    model["shapes"]["s8192"] = json!({"op": "use", "shape": "s1"});
    let cycle = model.to_string();
    model["shapes"]["s8192"] = json!({"op": "sphere", "r": 1});
    let changes = revise::compare(&cycle, &model.to_string()).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].at, "part=p");
    assert!(changes[0].after.as_ref().unwrap().contains("shape changed"));
}
