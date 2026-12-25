//! Changes to a `.hcad` file: one value set in place, so that everything else
//! in the text stays as it was written, and what differs between two versions.
use crate::{Cache, Model, analyze::mass, model::Param};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{collections::HashMap, ops::Range};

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

/// Parameters first, then the parts whose size, weight or place changed.
pub fn compare(before: &str, after: &str) -> Result<Vec<Difference>> {
    let (old, new) = (Model::parse(before)?, Model::parse(after)?);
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
    let summary = |model: &Model| -> Result<Vec<(String, String, String)>> {
        let built = model.build(&Cache::default())?;
        Ok(model
            .parts
            .iter()
            .zip(built.iter().zip(model.poses()))
            .map(|(part, (b, pose))| {
                let grams = mass(part, b.mesh.solid().volume, b.mesh.area());
                let size = b
                    .mesh
                    .bounds()
                    .size()
                    .map(|v| format!("{v:.1}"))
                    .join(" × ");
                let place = [0, 1, 2].map(|i| number((pose.0[i][3] * 100.0).round() / 100.0));
                let text = format!(
                    "{size} mm, {grams:.1} g, {}, at {}",
                    part.material.name,
                    place.join(", ")
                );
                (part.id.clone(), part.name.clone(), text)
            })
            .collect())
    };
    // A version that cannot be built still has its parameters compared.
    if let (Ok(old), Ok(new)) = (summary(&old), summary(&new)) {
        for (id, name, text) in &new {
            let was = old.iter().find(|o| o.0 == *id);
            if was.is_some_and(|o| o.2 == *text) {
                continue;
            }
            out.push(Difference {
                at: format!("part={id}"),
                change: if was.is_some() { "changed" } else { "added" },
                before: was.map(|o| o.2.clone()),
                after: Some(text.clone()),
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
}
