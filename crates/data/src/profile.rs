//! Count distinct values exactly. SQLite can spill a large GROUP BY to disk.
//! Numeric bins use weighted distinct values, never a second copy of the rows.
use crate::{check, index, query::Query, source::Source, types, vtab};
use anyhow::{Result, ensure};
use chrono::DateTime;
use rusqlite::types::ValueRef;
use serde::Serialize;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

const BINS: usize = 12;
const TOP: usize = 5;

#[derive(Clone, Serialize, Debug)]
pub struct Frequent {
    pub value: String,
    pub count: usize,
}

#[derive(Clone, Serialize, Default, Debug)]
pub struct Profile {
    pub column: usize,
    #[serde(rename = "type")]
    pub kind: String,
    pub nulls: usize,
    pub distinct: usize,
    pub min: Option<String>,
    pub max: Option<String>,
    pub median: Option<String>,
    pub top: Vec<Frequent>,
    pub bins: Vec<usize>,
}

impl Profile {
    pub fn calculate(
        source: &Arc<Source>,
        query: &Query,
        column: usize,
        total: usize,
        cancel: &CancellationToken,
    ) -> Result<Self> {
        let mut profile = Self {
            column,
            kind: source.schema.types[column].clone(),
            ..Self::default()
        };
        let db = vtab::connection(source, Some((query, vec![column])), cancel, None)?;
        let name = format!("c{column}");
        let by = match profile.kind.as_str() {
            "datetime" | "date" => format!("julianday({name}), {name}"),
            _ => name.clone(),
        };
        let mut stmt = db.prepare(&format!(
            "SELECT {name}, COUNT(*) FROM data GROUP BY {name} ORDER BY {by}"
        ))?;
        let mut rows = stmt.query([])?;
        let mut numbers = index::Builder::default();
        let mut count = 0;
        let mut middle = None;
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        while let Some(row) = rows.next()? {
            let frequency = row.get::<_, i64>(1)? as usize;
            let text = match row.get_ref(0)? {
                ValueRef::Null => {
                    profile.nulls = frequency;
                    continue;
                }
                ValueRef::Integer(i) if profile.kind == "boolean" => (i != 0).to_string(),
                ValueRef::Integer(i) => i.to_string(),
                ValueRef::Real(x) => x.to_string(),
                ValueRef::Text(s) => String::from_utf8_lossy(s).into_owned(),
                ValueRef::Blob(b) => format!("BLOB ({} bytes)", b.len()),
            };
            profile.distinct += 1;
            if matches!(
                profile.kind.as_str(),
                "integer" | "number" | "date" | "datetime"
            ) {
                if let Some(x) = numeric(&profile.kind, &text) {
                    if x < min {
                        min = x;
                        profile.min = Some(text.clone());
                    }
                    if x >= max {
                        max = x;
                        profile.max = Some(text.clone());
                    }
                    let size = total.saturating_sub(profile.nulls);
                    let contains = |i| count <= i && i < count + frequency;
                    if contains(size.saturating_sub(1) / 2) {
                        middle = Some((x, text.clone()));
                    }
                    if contains(size / 2)
                        && let Some((a, left)) = &middle
                    {
                        profile.median = Some(midpoint(&profile.kind, (*a, left), (x, &text)));
                    }
                    numbers.push(x.to_bits())?;
                    numbers.push(frequency as u64)?;
                } else {
                    // Inference sampled the first rows; don't report misleading
                    // statistics if a later cell turns out to contain text.
                    profile.kind = "text".into();
                    profile.min = None;
                    profile.max = None;
                    profile.median = None;
                }
            }
            if profile.top.len() < TOP || profile.top.last().is_some_and(|t| t.count < frequency) {
                let i = profile.top.partition_point(|v| v.count >= frequency);
                profile.top.insert(
                    i,
                    Frequent {
                        value: text,
                        count: frequency,
                    },
                );
                profile.top.truncate(TOP);
            }
            count += frequency;
        }
        ensure!(
            count + profile.nulls == total,
            "The data changed while profiling. Reload the table."
        );
        if profile.min.is_some() {
            let values = numbers.finish()?;
            profile.bins = vec![0; BINS];
            for start in (0..values.len()).step_by(8192) {
                check(cancel)?;
                let chunk = values.slice(start, (values.len() - start).min(8192))?;
                for pair in chunk.as_chunks::<2>().0 {
                    let x = f64::from_bits(pair[0]);
                    let span = max - min;
                    let position = if span == 0.0 {
                        0.0
                    } else if span.is_finite() {
                        (x - min) / span
                    } else {
                        (x / 2.0 - min / 2.0) / (max / 2.0 - min / 2.0)
                    };
                    let bin = ((position * BINS as f64) as usize).min(BINS - 1);
                    profile.bins[bin] += pair[1] as usize;
                }
            }
        }
        Ok(profile)
    }
}

fn numeric(kind: &str, text: &str) -> Option<f64> {
    if matches!(kind, "date" | "datetime") {
        let time = types::datetime(text).or_else(|| types::date(text)?.and_hms_opt(0, 0, 0))?;
        Some(time.and_utc().timestamp_millis() as f64)
    } else {
        text.parse::<f64>().ok().filter(|v| v.is_finite())
    }
}

fn midpoint(kind: &str, (a, left): (f64, &str), (b, right): (f64, &str)) -> String {
    if left == right {
        return left.to_owned();
    }
    if kind == "integer"
        && let (Ok(l), Ok(r)) = (left.parse::<i128>(), right.parse::<i128>())
        && let Some(sum) = l.checked_add(r)
    {
        if sum % 2 == 0 {
            return (sum / 2).to_string();
        }
        return format!(
            "{}{}.5",
            if sum < 0 { "-" } else { "" },
            sum.unsigned_abs() / 2
        );
    }
    let mean = a.midpoint(b);
    if matches!(kind, "date" | "datetime")
        && let Some(t) = DateTime::from_timestamp_millis(mean as i64)
    {
        if kind == "date" && t.time() == chrono::NaiveTime::MIN {
            return t.date_naive().to_string();
        }
        return t.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true);
    }
    mean.to_string()
}
