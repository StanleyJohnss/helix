//! Validate declarative artifacts before storing any model output or view state.
//! The service owns the entry point, export formats and state schema.
//! No script, external resource or bridge can be requested.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

pub fn help() -> Value {
    json!({
        "description": "Create one interactive object in the reply. Pass type, title, description (accessible summary) and data. Use literal data only. No scripts, URLs, resource loads or actions outside the preview.",
        "limits": "128 KiB total. UTF-8 bytes: title 128, description 2048, labels 80, units 32. Magnitude <= 1e12. Every displayed label must be nonempty.",
        "chart": {"labels":["Mon","Tue","Wed","Thu","Fri"],"series":[
            {"name":"Walked","values":[3.5,6,4,7.5,5]},
            {"name":"Planned","values":[3,5,4.5,6,6]}],"unit":"km","xAxis":"Day","yAxis":"Distance"},
        "chart_rules": "1-512 labels, 1-8 series, one number per label. xAxis, yAxis and unit are optional.",
        "diagram": {"nodes":[
            {"id":"a","label":"Briefing","detail":"The two samples differ by six items."},
            {"id":"b","label":"Source 1","detail":"The first sample contains 17 items."},
            {"id":"c","label":"Source 2","detail":"The second sample contains 11 items."}],
            "edges":[{"from":"b","to":"a"},{"from":"c","to":"a"}]},
        "diagram_rules": "1-24 nodes with unique IDs, up to 96 unique directed edges between distinct nodes. Detail <= 1024 bytes.",
        "simulation": {"parameter":"Annual growth","unit":"%","min":0,"max":10,"step":0.5,"initial":4,"formula":"compound","base":100,"steps":20,"xAxis":"Year","yAxis":"Output","outputUnit":"units"},
        "simulation_rules": "Use linear (base + parameter * t), compound (base * (1 + parameter / 100)^t) or projectile (height in m with base height and parameter initial speed in m/s, gravity 9.81 m/s², stops at ground). Integer times from 0 to steps (1-365). Align initial and max to the step grid (<= 1000 intervals). Outputs <= 1e24 in magnitude. unit, xAxis, yAxis and outputUnit are optional.",
        "mockup": {"fields":[{"label":"Destination","value":"Kyoto"}],"actions":[
            {"label":"Morning","result":"Walk along the river and stop for tea."},
            {"label":"Afternoon","result":"Explore the market and visit a museum."}]},
        "mockup_rules": "0-8 editable fields (512 bytes each) and 1-6 buttons showing local results (1024 bytes each). Use sample data only. No credential fields."
    })
}

fn keys(v: &Value, allowed: &[&str]) -> Result<()> {
    let fields = v.as_object().context("Expected an object")?;
    ensure!(
        fields.keys().all(|k| allowed.contains(&k.as_str())),
        "Unexpected field in artifact"
    );
    Ok(())
}

fn items<'a>(v: &'a Value, name: &str, min: usize, max: usize) -> Result<&'a [Value]> {
    let list = v[name]
        .as_array()
        .with_context(|| format!("Expected {name} array"))?;
    ensure!(
        (min..=max).contains(&list.len()),
        "{name} needs {min} to {max} items"
    );
    Ok(list)
}

fn text(v: &Value, max: usize, allow_empty: bool) -> Result<&str> {
    let s = v.as_str().context("Expected text in artifact")?;
    ensure!(
        s.len() <= max
            && (allow_empty || !s.trim().is_empty())
            && !s.chars().any(|c| matches!(c, '\u{fffe}' | '\u{ffff}')
                || c.is_control() && !matches!(c, '\t' | '\n' | '\r')),
        "Expected valid text up to {max} bytes"
    );
    Ok(s)
}

fn number(v: &Value) -> Result<f64> {
    v.as_f64()
        .filter(|v| v.abs() <= 1e12)
        .context("Expected a number with magnitude <= 1e12")
}

fn index(v: &Value, last: usize) -> Result<usize> {
    let n = v.as_u64().context("Expected a nonnegative integer")?;
    ensure!(n <= last as u64, "Index exceeds range");
    Ok(n as usize)
}

fn intervals(data: &Value) -> Result<usize> {
    let lo = number(&data["min"])?;
    let hi = number(&data["max"])?;
    let step = number(&data["step"])?;
    let initial = number(&data["initial"])?;
    ensure!(
        lo < hi && step > 0.0 && lo + step > lo && (lo..=hi).contains(&initial),
        "Invalid simulation range"
    );
    let count = (hi - lo) / step;
    let start = (initial - lo) / step;
    ensure!(
        (1.0..=1000.0).contains(&count.round())
            && (count - count.round()).abs() < 1e-7
            && (start - start.round()).abs() < 1e-7,
        "Use a step grid with 1 to 1000 intervals"
    );
    Ok(count.round() as usize)
}

pub fn manifest(v: &Value) -> Result<Value> {
    ensure!(
        serde_json::to_vec(v)?.len() <= 128 * 1024,
        "Artifact exceeds 128 KiB"
    );
    keys(v, &["type", "title", "description", "data"])?;
    let kind = v["type"].as_str().context("Expected artifact type")?;
    text(&v["title"], 128, false)?;
    text(&v["description"], 2048, false)?;
    let d = &v["data"];
    for key in ["unit", "outputUnit", "xAxis", "yAxis"] {
        if let Some(val) = d.get(key) {
            text(val, if key.ends_with("Axis") { 80 } else { 32 }, true)?;
        }
    }
    match kind {
        "chart" => {
            keys(d, &["labels", "unit", "series", "xAxis", "yAxis"])?;
            let labels = items(d, "labels", 1, 512)?;
            for label in labels {
                text(label, 80, false)?;
            }
            for series in items(d, "series", 1, 8)? {
                keys(series, &["name", "values"])?;
                text(&series["name"], 80, false)?;
                for y in items(series, "values", labels.len(), labels.len())? {
                    number(y)?;
                }
            }
        }
        "diagram" => {
            keys(d, &["nodes", "edges"])?;
            let mut ids = std::collections::HashSet::new();
            for node in items(d, "nodes", 1, 24)? {
                keys(node, &["id", "label", "detail"])?;
                let id = text(&node["id"], 80, false)?;
                ensure!(ids.insert(id), "Duplicate node ID");
                text(&node["label"], 80, false)?;
                text(&node["detail"], 1024, true)?;
            }
            let mut seen = std::collections::HashSet::new();
            for edge in items(d, "edges", 0, 96)? {
                keys(edge, &["from", "to"])?;
                let a = text(&edge["from"], 80, false)?;
                let b = text(&edge["to"], 80, false)?;
                ensure!(
                    a != b && ids.contains(a) && ids.contains(b) && seen.insert((a, b)),
                    "Invalid or duplicate edge"
                );
            }
        }
        "simulation" => {
            keys(
                d,
                &[
                    "parameter",
                    "min",
                    "max",
                    "step",
                    "initial",
                    "base",
                    "steps",
                    "formula",
                    "unit",
                    "xAxis",
                    "yAxis",
                    "outputUnit",
                ],
            )?;
            text(&d["parameter"], 80, false)?;
            intervals(d)?;
            let steps = index(&d["steps"], 365)?;
            ensure!(steps > 0, "Expected at least one simulation step");
            let base = number(&d["base"])?;
            match d["formula"].as_str() {
                Some("linear" | "projectile") => (),
                Some("compound") => {
                    for v in [&d["min"], &d["max"]] {
                        let factor = 1.0 + number(v)? / 100.0;
                        ensure!(
                            (base * factor.powi(steps as i32)).abs() <= 1e24,
                            "Compound output exceeds the supported range"
                        );
                    }
                }
                _ => bail!("Unknown simulation formula"),
            }
        }
        "mockup" => {
            keys(d, &["fields", "actions"])?;
            for field in items(d, "fields", 0, 8)? {
                keys(field, &["label", "value"])?;
                text(&field["label"], 80, false)?;
                text(&field["value"], 512, true)?;
            }
            for action in items(d, "actions", 1, 6)? {
                keys(action, &["label", "result"])?;
                text(&action["label"], 80, false)?;
                text(&action["result"], 1024, false)?;
            }
        }
        _ => bail!("Unknown artifact type"),
    }
    let mut record = v.clone();
    record["entrypoint"] = json!(format!("native.{kind}"));
    record["resources"] = json!([]);
    record["state_version"] = json!(1);
    record["exports"] = match kind {
        "mockup" => json!(["html", "png"]),
        "diagram" => json!(["html", "png", "svg"]),
        _ => json!(["html", "png", "svg", "csv"]),
    };
    ensure!(
        serde_json::to_vec(&record)?.len() <= 128 * 1024,
        "Artifact exceeds 128 KiB including metadata"
    );
    Ok(record)
}

/// An empty object requests the default view. All other states are versioned.
pub fn state(manifest: &Value, v: &Value) -> Result<()> {
    ensure!(serde_json::to_vec(v)?.len() <= 8192, "State exceeds 8 KiB");
    if v == &json!({}) {
        return Ok(());
    }
    ensure!(v["version"] == 1, "Unsupported view state");
    let d = &manifest["data"];
    match manifest["type"].as_str() {
        Some("chart") => {
            keys(v, &["version", "series", "start", "end", "index"])?;
            index(&v["series"], items(d, "series", 1, 8)?.len() - 1)?;
            let last = items(d, "labels", 1, 512)?.len() - 1;
            let start = index(&v["start"], last)?;
            let end = index(&v["end"], last)?;
            ensure!(start <= index(&v["index"], end)?, "Invalid chart range");
        }
        Some("diagram") => {
            keys(v, &["version", "node"])?;
            index(&v["node"], items(d, "nodes", 1, 24)?.len() - 1)?;
        }
        Some("simulation") => {
            keys(v, &["version", "tick", "index"])?;
            index(&v["tick"], intervals(d)?)?;
            index(&v["index"], index(&d["steps"], 365)?)?;
        }
        Some("mockup") => {
            keys(v, &["version", "action", "fields"])?;
            if v.get("action").is_some() {
                index(&v["action"], items(d, "actions", 1, 6)?.len() - 1)?;
            }
            let count = items(d, "fields", 0, 8)?.len();
            for value in items(v, "fields", count, count)? {
                text(value, 512, true)?;
            }
        }
        _ => bail!("Unknown artifact type"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strictly_data_only_even_in_private_state() {
        let mut artifact = json!({"type":"mockup","title":"Draft","description":"Sample",
            "data":help()["mockup"]});
        let saved = manifest(&artifact).unwrap();
        assert_eq!(saved["entrypoint"], "native.mockup");
        assert_eq!(saved["exports"], json!(["html", "png"]));
        assert!(manifest(&saved).is_err());
        assert!(state(&saved, &json!({"version":1,"action":2,"fields":["value"]})).is_err());
        artifact["data"]["actions"][0]["command"] = json!("gmail");
        assert!(manifest(&artifact).is_err());
    }
}
