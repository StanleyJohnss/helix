//! Parametric 3D models. A `.hcad` file is read and edited as the text it is;
//! `param=NAME` sets one value in place.
use crate::*;
use anyhow::{Context, ensure};
use helix_cad_schema::{Model, revise};
use serde_json::json;

fn source(bytes: &[u8]) -> Result<String> {
    text::decode(bytes).context("The model is not a text file.")
}

/// What the viewer needs before any geometry is built. A model with a mistake
/// opens too, with the reason.
pub fn open(bytes: &[u8]) -> Result<Opened> {
    let model = match Model::parse(&source(bytes)?) {
        Ok(m) => json!({"kind":"model","title":m.title,"description":m.description,
            "params":m.params,"joints":m.joints,
            "parts":m.parts.iter().map(|p| json!({"id":p.id,"name":p.name,
                "material":p.material.name,"bought":p.bought})).collect::<Vec<_>>(),
            "stress":m.stress.iter().map(|s| &s.name).collect::<Vec<_>>()}),
        Err(error) => json!({"kind":"model","error":format!("{error:#}")}),
    };
    Ok(Opened {
        model,
        media: BTreeMap::new(),
    })
}

fn param(at: Option<&str>) -> Option<String> {
    match Location::parse(at?).ok()?.place {
        address::Place::Solid(solid) => solid.param,
        _ => None,
    }
}

pub fn edit(bytes: &[u8], changes: &[Change]) -> Result<Vec<u8>> {
    let names: Vec<_> = changes.iter().map(|c| param(c.at.as_deref())).collect();
    let next = if names.iter().any(Option::is_some) {
        let mut values = vec![];
        for (change, name) in changes.iter().zip(names) {
            let name = name.context("Set parameters and edit text in separate calls.")?;
            let value = (change.value.as_ref())
                .and_then(Value::as_f64)
                .with_context(|| format!("Set param={name} with a number as value."))?;
            values.push((name, value));
        }
        // Values are ASCII, so bytes outside of them stay as they are.
        let text = std::str::from_utf8(bytes).context("The model is not UTF-8 text.")?;
        revise::set(text, &values)?.into_bytes()
    } else {
        text::edit(bytes, changes)?
    };
    // A broken model may be repaired step by step; a good one stays good.
    if let Err(error) = Model::parse(&source(&next)?) {
        ensure!(
            Model::parse(&source(bytes)?).is_err(),
            "This edit would break the model: {error:#}"
        );
    }
    Ok(next)
}

pub fn compare(
    before: &[u8],
    after: &[u8],
    compare_model: impl FnOnce(&str, &str) -> Result<Vec<revise::Difference>>,
) -> Result<Vec<Difference>> {
    let found = compare_model(&source(before)?, &source(after)?).unwrap_or_default();
    if found.is_empty() {
        return text::compare(before, after);
    }
    Ok(found
        .into_iter()
        .map(|d| Difference {
            revert: d.revert.map(|value| Change {
                at: Some(d.at.clone()),
                value: Some(json!(value)),
                ..Change::default()
            }),
            at: d.at,
            change: d.change,
            before: d.before,
            after: d.after,
            label: d.label,
        })
        .collect())
}

/// `content` is the text of the file, which keeps the order of its parameters.
pub fn create(content: &Value) -> Result<Vec<u8>> {
    let text = match content {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other)?,
    };
    Model::parse(&text)?;
    let end = if text.ends_with('\n') { "" } else { "\n" };
    Ok((text + end).into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"{"schema_version":1,"params":{"w":{"value":20,"min":5,"max":50}},
"parts":[{"id":"a","shape":{"op":"box","size":["w",10,5]}}]}"#;

    fn change(value: Value) -> Vec<Change> {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_model_is_a_document() {
        let path = Path::new("/tmp/a.hcad");
        let bytes = crate::create(path, &json!(SOURCE), &|_| unreachable!()).unwrap();
        assert_eq!(kind(path, &bytes), Kind::Model);
        let opened = crate::open(path, &bytes).unwrap().model;
        assert_eq!(opened["params"][0]["name"], "w");

        let set = change(json!([{"at":"param=w","value":30}]));
        let next = crate::edit(path, &bytes, &set).unwrap();
        let found = crate::compare(path, &bytes, &next).unwrap();
        assert_eq!(found[0].at, "param=w");
        let back = crate::edit(path, &next, &[found[0].revert.clone().unwrap()]).unwrap();
        assert_eq!(back, bytes);

        let broken = change(json!([{"find":"\"box\"","replace":"\"bx\""}]));
        // An unknown operation is found when the part is built, broken JSON at once.
        assert!(crate::edit(path, &bytes, &broken).is_ok());
        let broken = change(json!([{"find":"\"params\"","replace":"params"}]));
        let error = crate::edit(path, &bytes, &broken).unwrap_err();
        assert!(error.to_string().contains("would break the model"));
    }
}
