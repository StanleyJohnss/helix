//! Changes to a `.hcad` file: one value set in place, so that everything else
//! in the text stays as it was written, and what differs between two versions.
use crate::{Built, Cache, Model, analyze::mass, model::Param};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use std::{
    collections::{BTreeMap, HashMap},
    ops::Range,
};

#[derive(Deserialize)]
struct Outer<'a> {
    #[serde(borrow)]
    params: Option<HashMap<String, &'a RawValue>>,
}

/// A number without the noise of a slider: at most six decimals.
pub fn number(v: f64) -> String {
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// The text with the values of parameters replaced.
pub fn set(source: &str, values: &[(String, f64)]) -> Result<String> {
    let outer: Outer = serde_json::from_str(source.trim_start_matches('\u{feff}'))
        .context("The model is not valid JSON.")?;
    let params = outer.params.unwrap_or_default();
    // `raw` borrows from `source`, so its address gives its place.
    let place = |raw: &RawValue| {
        let start = raw.get().as_ptr() as usize - source.as_ptr() as usize;
        start..start + raw.get().len()
    };
    let mut edits: Vec<(Range<usize>, String)> = vec![];
    for (name, value) in values {
        ensure!(value.is_finite(), "{name} needs a number.");
        let raw = params
            .get(name)
            .with_context(|| format!("The model has no parameter \"{name}\"."))?;
        let target = if raw.get().starts_with('{') {
            let fields: HashMap<String, &RawValue> = serde_json::from_str(raw.get())?;
            place(
                fields
                    .get("value")
                    .with_context(|| format!("params.{name} has no value."))?,
            )
        } else {
            place(raw)
        };
        ensure!(
            edits.iter().all(|(r, _)| *r != target),
            "Set {name} only once."
        );
        edits.push((target, number(*value)));
    }
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    let mut out = source.to_owned();
    for (range, text) in edits {
        out.replace_range(range, &text);
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Difference {
    /// `param=wall` or `part=lid`.
    pub at: String,
    pub change: &'static str,
    pub before: Option<String>,
    pub after: Option<String>,
    pub label: String,
    /// The value that takes a changed parameter back.
    pub revert: Option<f64>,
}

fn shown(p: &Param) -> String {
    let value = number(p.value);
    match (&p.formula, p.unit.as_str()) {
        (Some(f), "") => format!("{f} = {value}"),
        (Some(f), unit) => format!("{f} = {value} {unit}"),
        (None, "") => value,
        (None, unit) => format!("{value} {unit}"),
    }
}

/// The operations of a part, with the shared shapes they use.
fn tree(shape: &Value, shapes: &BTreeMap<String, Value>) -> Vec<Value> {
    fn collect(at: &Value, shapes: &BTreeMap<String, Value>, seen: &mut BTreeMap<String, Value>) {
        if at["op"] == "use"
            && let Some(name) = at["shape"].as_str()
            && let Some(shape) = shapes.get(name)
            && seen.insert(name.to_owned(), shape.clone()).is_none()
        {
            collect(shape, shapes, seen);
        }
        match at {
            Value::Array(list) => list.iter().for_each(|v| collect(v, shapes, seen)),
            Value::Object(map) => map.values().for_each(|v| collect(v, shapes, seen)),
            _ => {}
        }
    }
    let mut seen = BTreeMap::new();
    collect(shape, shapes, &mut seen);
    std::iter::once(shape.clone())
        .chain(seen.into_values())
        .collect()
}

/// Joints, stress cases and the motion setup as they are written, so that a
/// parameter they follow is not reported twice.
fn setup(source: &str) -> Vec<(String, String, Value)> {
    let root: Value =
        serde_json::from_str(source.trim_start_matches('\u{feff}')).unwrap_or_default();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let mut out: Vec<(String, String, Value)> = vec![];
    for joint in root["joints"].as_array().into_iter().flatten() {
        let label = format!("Joint {}", text(&joint["id"]));
        out.push((text(&joint["child"]), label, joint.clone()));
    }
    let simulation = &root["simulation"];
    for case in simulation["stress"].as_array().into_iter().flatten() {
        let label = format!("Stress case {}", text(&case["name"]));
        out.push((text(&case["part"]), label, case.clone()));
    }
    if !simulation["motion"].is_null() {
        let first = text(&root["parts"][0]["id"]);
        out.push((first, "Motion".into(), simulation["motion"].clone()));
    }
    // Names are optional, so those that repeat are told apart by their order.
    let mut seen = BTreeMap::new();
    for (_, label, _) in &mut out {
        let count = seen.entry(label.clone()).or_insert(0);
        *count += 1;
        if *count > 1 {
            *label = format!("{} ({count})", label.trim_end());
        }
    }
    out
}

/// Parameters first, then the parts whose shape, size, weight or place
/// changed, then joints and simulations.
pub fn compare(before: &str, after: &str) -> Result<Vec<Difference>> {
    let (old, new) = (Model::parse(before)?, Model::parse(after)?);
    let (from, to) = (&old, &new);
    let mut out = vec![];
    for p in &new.params {
        let was = old.params.iter().find(|o| o.name == p.name);
        if was.is_some_and(|o| o.value == p.value && o.formula == p.formula) {
            continue;
        }
        // A formula that only follows another parameter is not a change.
        if was.is_some_and(|o| o.formula.is_some() && o.formula == p.formula) {
            continue;
        }
        let plain = |p: &&Param| p.formula.is_none();
        out.push(Difference {
            at: format!("param={}", p.name),
            change: if was.is_some() { "changed" } else { "added" },
            before: was.map(shown),
            after: Some(shown(p)),
            label: p.label.clone(),
            revert: was.filter(plain).filter(|_| plain(&p)).map(|o| o.value),
        });
    }
    for o in &old.params {
        if !new.params.iter().any(|p| p.name == o.name) {
            out.push(Difference {
                at: format!("param={}", o.name),
                change: "removed",
                before: Some(shown(o)),
                after: None,
                label: o.label.clone(),
                revert: None,
            });
        }
    }
    // A version that cannot be built is still compared, without sizes.
    let builds = (
        old.build(&Cache::default()).ok(),
        new.build(&Cache::default()).ok(),
    );
    let (olds, news) = match &builds {
        (Some(old), Some(new)) => (Some(old), Some(new)),
        _ => (None, None),
    };
    let summary = |model: &Model, built: Option<&Vec<Built>>| -> Vec<(String, String, String)> {
        (model.parts.iter().zip(model.poses()).enumerate())
            .map(|(i, (part, pose))| {
                let sizes = built.map_or(String::new(), |built| {
                    let mesh = &built[i].mesh;
                    let grams = mass(part, mesh.solid().volume, mesh.area());
                    let size = mesh.bounds().size().map(|v| format!("{v:.1}")).join(" × ");
                    format!("{size} mm, {grams:.1} g, ")
                });
                let place = [0, 1, 2].map(|i| number((pose.0[i][3] * 100.0).round() / 100.0));
                let text = format!("{sizes}{}, at {}", part.material.name, place.join(", "));
                (part.id.clone(), part.name.clone(), text)
            })
            .collect()
    };
    {
        let (old, new) = (summary(&old, olds), summary(&new, news));
        for (id, name, text) in &new {
            let was = old.iter().find(|o| o.0 == *id);
            let shape = |model: &Model| {
                let part = model.parts.iter().find(|p| p.id == *id)?;
                Some(tree(&part.shape, &model.scope.shapes))
            };
            let reshaped = was.is_some() && shape(from) != shape(to);
            if !reshaped && was.is_some_and(|o| o.2 == *text) {
                continue;
            }
            let note = if reshaped { ", shape changed" } else { "" };
            out.push(Difference {
                at: format!("part={id}"),
                change: if was.is_some() { "changed" } else { "added" },
                before: was.map(|o| o.2.clone()),
                after: Some(format!("{text}{note}")),
                label: name.clone(),
                revert: None,
            });
        }
        for (id, name, text) in &old {
            if !new.iter().any(|n| n.0 == *id) {
                out.push(Difference {
                    at: format!("part={id}"),
                    change: "removed",
                    before: Some(text.clone()),
                    after: None,
                    label: name.clone(),
                    revert: None,
                });
            }
        }
    }
    let (old, new) = (setup(before), setup(after));
    let change =
        |part: &str, label: &str, before: Option<&Value>, after: Option<&Value>| Difference {
            at: format!("part={part}"),
            change: match (before, after) {
                (None, _) => "added",
                (_, None) => "removed",
                _ => "changed",
            },
            before: before.map(Value::to_string),
            after: after.map(Value::to_string),
            label: label.to_owned(),
            revert: None,
        };
    for (part, label, now) in &new {
        let was = old.iter().find(|o| o.1 == *label).map(|o| &o.2);
        if was != Some(now) {
            out.push(change(part, label, was, Some(now)));
        }
    }
    for (part, label, was) in &old {
        if !new.iter().any(|n| n.1 == *label) {
            // Its part may be gone as well.
            let at = to.parts.iter().find(|p| p.id == *part).or(to.parts.first());
            out.push(change(at.map_or(part, |p| &p.id), label, Some(was), None));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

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
