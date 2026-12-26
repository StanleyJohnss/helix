//! Compare model revisions with optional measurements from the solid engine.
use crate::{Cache, analyze::mass};
use anyhow::Result;
pub use helix_cad_schema::revise::{Difference, number, set};

pub fn compare(before: &str, after: &str) -> Result<Vec<Difference>> {
    helix_cad_schema::revise::compare_with(before, after, |model| {
        let built = model.build(&Cache::default()).ok()?;
        Some(
            model
                .parts
                .iter()
                .zip(built)
                .map(|(part, body)| {
                    let mesh = body.mesh;
                    let grams = mass(part, mesh.solid().volume, mesh.area());
                    let size = mesh.bounds().size().map(|v| format!("{v:.1}")).join(" × ");
                    format!("{size} mm, {grams:.1} g, ")
                })
                .collect(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Model;

    const SOURCE: &str = r#"{
  "schema_version": 1,
  "params": {
    "wall": {"label": "Wall", "value": 2, "min": 1, "max": 5, "unit": "mm"},
    "w":  20.0,
    "half": "w / 2"
  },
  "parts": [{"id": "a", "shape": {"op": "box", "size": ["w", "half", "wall"]}}]
}"#;

    #[test]
    fn a_new_value_leaves_the_rest_of_the_text() {
        let next = set(SOURCE, &[("w".into(), 25.5), ("wall".into(), 3.0)]).unwrap();
        assert_eq!(
            next,
            SOURCE
                .replace("20.0", "25.5")
                .replace("\"value\": 2", "\"value\": 3")
        );
        assert!(set(SOURCE, &[("none".into(), 1.0)]).is_err());
        assert_eq!(number(0.1 + 0.2), "0.3");
    }

    #[test]
    fn compares_what_a_person_would_name() {
        let next = set(SOURCE, &[("w".into(), 30.0)]).unwrap();
        let found = compare(SOURCE, &next).unwrap();
        let places: Vec<_> = found.iter().map(|d| (d.at.as_str(), d.change)).collect();
        assert_eq!(places, [("param=w", "changed"), ("part=a", "changed")]);
        assert_eq!(found[0].revert, Some(20.0));
        assert!(compare(SOURCE, SOURCE).unwrap().is_empty());
    }

    #[test]
    fn a_new_value_does_not_hide_what_else_changed() {
        let holed = |r: f64| {
            format!(
                r#"{{"schema_version": 1, "params": {{"w": {}}},
 "shapes": {{"hole": {{"op": "cylinder", "r": {r}, "h": 9, "at": [0, 0, -1]}}}},
 "parts": [{{"id": "a", "shape": {{"op": "box", "size": [30, 20, 5]}}}},
  {{"id": "b", "at": [0, 40, 0], "shape": {{"op": "difference", "of": [{{"op": "box", "size": [20, 20, 5]}}, {{"op": "use", "shape": "hole"}}]}}}}],
 "joints": [{{"id": "hinge", "type": "revolute", "parent": "a", "child": "b", "axis": [1, 0, 0], "limits": [0, {}]}}]}}"#,
                20.0 + r,
                80.0 + r
            )
        };
        // Too little to change the weight as it is shown.
        let found = compare(&holed(2.0), &holed(2.0005)).unwrap();
        let places: Vec<_> = (found.iter())
            .map(|d| (d.at.as_str(), d.label.as_str()))
            .collect();
        assert_eq!(
            places,
            [("param=w", "w"), ("part=b", "b"), ("part=b", "Joint hinge")]
        );
        assert!(found[1].after.as_ref().unwrap().ends_with("shape changed"));
    }

    #[test]
    fn cases_without_a_name_are_told_apart() {
        let loads = |force: f64| {
            format!(
                r#"{{"schema_version": 1, "parts": [{{"id": "a", "shape": {{"op": "box", "size": [30, 20, 5]}}}}],
 "simulation": {{"stress": [
  {{"part": "a", "fixed": [{{"face": "left"}}], "loads": [{{"at": {{"face": "right"}}, "force": [0, 0, -5]}}]}},
  {{"part": "a", "fixed": [{{"face": "left"}}], "loads": [{{"at": {{"face": "right"}}, "force": [0, 0, {force}]}}]}}]}}}}"#
            )
        };
        assert!(compare(&loads(-50.0), &loads(-50.0)).unwrap().is_empty());
        let found = compare(&loads(-50.0), &loads(-60.0)).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].label, "Stress case (2)");
        assert!(found[0].before.as_ref().unwrap().contains("-50"));
    }

    #[test]
    fn a_part_that_cannot_be_built_does_not_hide_the_others() {
        let model = |height: f64, second: &str| {
            format!(
                r#"{{"schema_version": 1, "parts": [
  {{"id": "a", "shape": {{"op": "box", "size": [30, 20, {height}]}}}},
  {{"id": "b", "at": [0, 40, 0], "shape": {second}}},
  {{"id": "c", "at": [0, 80, 0], "shape": {{"op": "box", "size": [20, 20, 5]}}}}]}}"#
            )
        };
        let plain = r#"{"op": "box", "size": [20, 20, 5]}"#;
        let broken = format!(r#"{{"op": "fillet", "r": 90, "edges": "vertical", "of": {plain}}}"#);
        let broken = model(3.0, &broken);
        assert!(
            Model::parse(&broken)
                .unwrap()
                .build(&Cache::default())
                .is_err()
        );
        let found = compare(&model(5.0, plain), &broken).unwrap();
        let places: Vec<_> = found.iter().map(|d| d.at.as_str()).collect();
        assert_eq!(places, ["part=a", "part=b"]);
    }
}
