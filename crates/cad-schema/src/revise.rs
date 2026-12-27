//! Changes to a `.hcad` file: one value set in place, so that everything else
//! in the text stays as it was written, and what differs between two versions.
use crate::{Model, model::Param};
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
fn tree<'a>(model: &'a Model, id: &str) -> Option<Vec<&'a Value>> {
    let root = &model.parts.iter().find(|part| part.id == id)?.shape;
    // A shallow JSON file can link thousands of shapes, including cycles.
    let mut pending = vec![root];
    let mut seen = BTreeMap::new();
    while let Some(at) = pending.pop() {
        if at["op"] == "use"
            && let Some(name) = at["shape"].as_str()
            && let Some(shape) = model.scope.shapes.get(name)
            && seen.insert(name, shape).is_none()
        {
            pending.push(shape);
        }
        match at {
            Value::Array(list) => pending.extend(list),
            Value::Object(map) => pending.extend(map.values()),
            _ => {}
        }
    }
    Some(std::iter::once(root).chain(seen.into_values()).collect())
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

/// Compare the source without evaluating solids.
pub fn compare(before: &str, after: &str) -> Result<Vec<Difference>> {
    compare_with(before, after, |_| None)
}

/// Include dimensions and weight only when both revisions can be measured.
pub fn compare_with(
    before: &str,
    after: &str,
    measure: impl Fn(&Model) -> Option<Vec<String>>,
) -> Result<Vec<Difference>> {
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
    let builds = (measure(&old), measure(&new));
    let (olds, news) = match &builds {
        (Some(old), Some(new)) => (Some(old), Some(new)),
        _ => (None, None),
    };
    let summary = |model: &Model, built: Option<&Vec<String>>| -> Vec<(String, String, String)> {
        (model.parts.iter().zip(model.poses()).enumerate())
            .map(|(i, (part, pose))| {
                let sizes = built
                    .and_then(|values| values.get(i))
                    .map_or("", String::as_str);
                let place = pose.0.map(|row| {
                    let coordinate = row[3];
                    // Scaling an already integral coordinate can overflow.
                    if coordinate.fract() == 0.0 {
                        number(coordinate)
                    } else {
                        number((coordinate * 100.0).round() / 100.0)
                    }
                });
                let text = format!("{sizes}{}, at {}", part.material.name, place.join(", "));
                (part.id.clone(), part.name.clone(), text)
            })
            .collect()
    };
    {
        let (old, new) = (summary(&old, olds), summary(&new, news));
        for (id, name, text) in &new {
            let was = old.iter().find(|o| o.0 == *id);
            let reshaped = was.is_some() && tree(from, id) != tree(to, id);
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
    use crate::{Model, revise};

    const MODEL: &str = r#"{
      "schema_version": 1, "title": "Lid — β",
      "params": {
        "width": {"value": 12, "min": 1, "label": "Width (㎜)"},
        "half": "width / 2"
      },
      "parts": [{"id": "lid", "shape": {"op": "box", "size": ["width", "half", 1]}}]
    }"#;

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
}
