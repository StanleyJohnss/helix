//! Reading JSON objects whose numbers may be expressions. Every error names
//! the place in the document, and unknown fields are refused with the list of
//! the fields that exist, so a misspelt dimension never passes silently.
use crate::expr;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value};
use std::{cell::RefCell, collections::BTreeMap, sync::Arc};

/// Coordinates and sizes beyond this (100 m) are refused.
pub const REACH: f64 = 100_000.0;

/// What expressions and references can see.
#[derive(Clone, Default)]
pub struct Scope {
    pub values: BTreeMap<String, f64>,
    pub shapes: Arc<BTreeMap<String, Value>>,
}

impl Scope {
    pub fn eval(&self, source: &str) -> Result<f64> {
        expr::eval(source, &mut |name| {
            self.values.get(name).copied().with_context(|| {
                let mut known: Vec<_> = self.values.keys().map(String::as_str).collect();
                known.truncate(40);
                format!(
                    "Unknown parameter {name}. Parameters: {}.",
                    known.join(", ")
                )
            })
        })
    }

    pub fn number(&self, value: &Value, path: &str) -> Result<f64> {
        let number = match value {
            Value::Number(n) => n.as_f64().context("Not a finite number."),
            Value::String(s) => self.eval(s),
            _ => bail!("{path}: expected a number or an expression."),
        }
        .with_context(|| path.to_owned())?;
        ensure!(number.is_finite(), "{path}: expected a finite number.");
        Ok(number)
    }

    pub fn numbers<const N: usize>(&self, value: &Value, path: &str) -> Result<[f64; N]> {
        let list = value
            .as_array()
            .filter(|l| l.len() == N)
            .with_context(|| format!("{path}: expected a list of {N} numbers."))?;
        let mut out = [0.0; N];
        for (i, v) in list.iter().enumerate() {
            out[i] = self.number(v, &format!("{path}[{i}]"))?;
        }
        Ok(out)
    }
}

pub struct Fields<'a> {
    pub scope: &'a Scope,
    pub path: String,
    map: &'a Map<String, Value>,
    asked: RefCell<Vec<&'static str>>,
}

impl<'a> Fields<'a> {
    pub fn new(value: &'a Value, path: impl Into<String>, scope: &'a Scope) -> Result<Self> {
        let path = path.into();
        let map = value
            .as_object()
            .with_context(|| format!("{path}: expected an object."))?;
        Ok(Self {
            scope,
            path,
            map,
            asked: RefCell::default(),
        })
    }

    pub fn at(&self, key: &str) -> String {
        format!("{}.{key}", self.path)
    }

    pub fn get(&self, key: &'static str) -> Option<&'a Value> {
        self.asked.borrow_mut().push(key);
        self.map.get(key).filter(|v| !v.is_null())
    }

    pub fn need(&self, key: &'static str) -> Result<&'a Value> {
        self.get(key)
            .with_context(|| format!("{}: \"{key}\" is missing.", self.path))
    }

    pub fn try_num(&self, key: &'static str) -> Result<Option<f64>> {
        self.get(key)
            .map(|v| self.scope.number(v, &self.at(key)))
            .transpose()
    }

    pub fn num_or(&self, key: &'static str, default: f64) -> Result<f64> {
        Ok(self.try_num(key)?.unwrap_or(default))
    }

    /// A length above zero.
    pub fn size(&self, key: &'static str) -> Result<f64> {
        self.need(key)?;
        Ok(self.try_size(key)?.unwrap_or_default())
    }

    pub fn try_size(&self, key: &'static str) -> Result<Option<f64>> {
        let size = self.try_num(key)?;
        if let Some(size) = size {
            check_size(size, &self.at(key))?;
        }
        Ok(size)
    }

    /// `r`, or half of `d`.
    pub fn radius(&self) -> Result<f64> {
        self.try_radius()?.with_context(|| {
            format!(
                "{}: \"r\" (radius) or \"d\" (diameter) is missing.",
                self.path
            )
        })
    }

    pub fn try_radius(&self) -> Result<Option<f64>> {
        match (self.try_size("r")?, self.try_size("d")?) {
            (Some(_), Some(_)) => bail!("{}: use either \"r\" or \"d\".", self.path),
            (r, d) => Ok(r.or(d.map(|d| d / 2.0))),
        }
    }

    pub fn count(&self, key: &'static str, most: usize) -> Result<usize> {
        self.need(key)?;
        Ok(self.try_count(key, most)?.unwrap_or_default())
    }

    pub fn try_count(&self, key: &'static str, most: usize) -> Result<Option<usize>> {
        let Some(n) = self.try_num(key)? else {
            return Ok(None);
        };
        ensure!(
            n.fract().abs() < 1e-9 && n >= 1.0 && n <= most as f64,
            "{}: expected a whole number from 1 to {most}, got {n}.",
            self.at(key)
        );
        Ok(Some(n.round() as usize))
    }

    pub fn try_vec<const N: usize>(&self, key: &'static str) -> Result<Option<[f64; N]>> {
        let Some(value) = self.get(key) else {
            return Ok(None);
        };
        let out = self.scope.numbers::<N>(value, &self.at(key))?;
        ensure!(
            out.iter().all(|v| v.abs() <= REACH),
            "{}: values must stay within {REACH} mm.",
            self.at(key)
        );
        Ok(Some(out))
    }

    pub fn vec_or<const N: usize>(&self, key: &'static str, default: [f64; N]) -> Result<[f64; N]> {
        Ok(self.try_vec(key)?.unwrap_or(default))
    }

    pub fn try_text(&self, key: &'static str) -> Result<Option<&'a str>> {
        self.get(key)
            .map(|v| {
                v.as_str()
                    .with_context(|| format!("{}: expected text.", self.at(key)))
            })
            .transpose()
    }

    pub fn text(&self, key: &'static str) -> Result<&'a str> {
        self.need(key)?;
        Ok(self.try_text(key)?.unwrap_or_default())
    }

    pub fn flag(&self, key: &'static str, default: bool) -> Result<bool> {
        self.get(key).map_or(Ok(default), |v| {
            v.as_bool()
                .with_context(|| format!("{}: expected true or false.", self.at(key)))
        })
    }

    /// A list of objects; missing means empty.
    pub fn list(&self, key: &'static str) -> Result<Vec<(&'a Value, String)>> {
        let Some(value) = self.get(key) else {
            return Ok(vec![]);
        };
        let list = value
            .as_array()
            .with_context(|| format!("{}: expected a list.", self.at(key)))?;
        Ok(list
            .iter()
            .enumerate()
            .map(|(i, v)| (v, format!("{}.{key}[{i}]", self.path)))
            .collect())
    }

    /// Refuses fields nobody asked for.
    pub fn finish(&self) -> Result<()> {
        let mut asked = self.asked.borrow_mut();
        for key in self.map.keys() {
            if !asked.iter().any(|a| a == key) {
                asked.sort_unstable();
                asked.dedup();
                bail!(
                    "{}: unknown field \"{key}\". Fields here: {}.",
                    self.path,
                    asked.join(", ")
                );
            }
        }
        Ok(())
    }
}

pub fn check_size(size: f64, path: &str) -> Result<()> {
    ensure!(
        (1e-3..=REACH).contains(&size),
        "{path}: expected a length from 0.001 to {REACH} mm, got {size}."
    );
    Ok(())
}
