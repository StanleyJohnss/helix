//! Rebase cell and table references in formulas and range rules.
use super::{Axis, Ctx};
use crate::sheets::{
    book::{COLS, ROWS},
    eval::Key,
    formula::{self, Reference, TableRef, Token},
};
use anyhow::{Context, Result, ensure};

/// Where the first cell of a rule's ranges goes. Its relative references are
/// offsets that every cell of the ranges shares.
#[derive(Clone, Copy)]
pub(super) struct Rebase {
    pub(super) old: (u32, u32),
    pub(super) new: (u32, u32),
    /// The far corner of the ranges before the edit.
    pub(super) last: (u32, u32),
}

fn wrap(value: i64, max: u32) -> u32 {
    (value - 1).rem_euclid(i64::from(max)) as u32 + 1
}

/// The offset to a relative part, taken from the furthest cell of the range
/// whose own position and target both survive.
fn relative(
    value: u32,
    (old, new, last): (u32, u32, u32),
    own: Option<&Axis>,
    target: Option<&Axis>,
    max: u32,
) -> Option<u32> {
    let at = |axis: Option<&Axis>, i: u32| axis.map_or(Some(i), |a| a.point(i, max));
    (old..=last.max(old)).rev().take(2_000_000).find_map(|k| {
        let seen = wrap(i64::from(value) + i64::from(k - old), max);
        let (k, seen) = (at(own, k)?, at(target, seen)?);
        Some(wrap(i64::from(new) + i64::from(seen) - i64::from(k), max))
    })
}

pub(super) struct Adjusted {
    pub(super) text: String,
    /// The result may differ, so it has to be calculated again.
    pub(super) affected: bool,
}

impl Ctx<'_> {
    fn rule_reference(&self, r: &Reference, home: usize, rule: Rebase, source: &str) -> String {
        let target = match &r.sheet {
            Some(name) => self.book.sheet_index(name),
            None => Some(home),
        };
        let own = self.plan.get(&home);
        let other = target.and_then(|t| self.plan.get(&t));
        if own.is_none() && other.is_none() {
            return source.to_owned();
        }
        let corner = |c: formula::Corner, high: bool| {
            let axis = |part: Option<(u32, bool)>,
                        anchors: (u32, u32, u32),
                        own: Option<&Axis>,
                        other: Option<&Axis>,
                        max: u32| {
                let Some((value, absolute)) = part else {
                    return Some(None);
                };
                let moved = if !absolute {
                    relative(value, anchors, own, other, max)?
                } else if let Some(axis) = other {
                    match axis.point(value, max) {
                        Some(moved) => moved,
                        // An end of a range closes up over what was deleted.
                        None if r.b.is_some() => axis
                            .point(axis.survivor(value), max)?
                            .saturating_sub(u32::from(high))
                            .max(1),
                        None => return None,
                    }
                } else {
                    value
                };
                Some(Some((moved, absolute)))
            };
            Some(formula::Corner {
                row: axis(
                    c.row,
                    (rule.old.0, rule.new.0, rule.last.0),
                    own.map(|m| &m.rows),
                    other.map(|m| &m.rows),
                    ROWS,
                )?,
                col: axis(
                    c.col,
                    (rule.old.1, rule.new.1, rule.last.1),
                    own.map(|m| &m.cols),
                    other.map(|m| &m.cols),
                    COLS,
                )?,
            })
        };
        let prefix = source.rfind('!').map_or("", |i| &source[..=i]);
        // Both ends of a fixed range can be deleted with nothing left between.
        let gone = |a: Option<(u32, bool)>, b: Option<(u32, bool)>, by: Option<&Axis>, max| {
            let (Some((a, true)), Some((b, true)), Some(by)) = (a, b, by) else {
                return false;
            };
            by.span(a.min(b), a.max(b), max).is_none()
        };
        if let Some(b) = r.b
            && (gone(r.a.row, b.row, other.map(|m| &m.rows), ROWS)
                || gone(r.a.col, b.col, other.map(|m| &m.cols), COLS))
        {
            return format!("{prefix}#REF!");
        }
        let first = corner(r.a, false);
        let second = r.b.map(|b| corner(b, true));
        match (first, second) {
            (Some(a), None) => format!("{prefix}{}", formula::render(a)),
            (Some(a), Some(Some(b))) => {
                format!("{prefix}{}:{}", formula::render(a), formula::render(b))
            }
            _ => format!("{prefix}#REF!"),
        }
    }

    fn reference(&self, r: &Reference, home: Option<usize>, source: &str) -> (String, bool) {
        let target = match &r.sheet {
            Some(name) => self.book.sheet_index(name),
            None => home,
        };
        let Some(moves) = target.and_then(|t| self.plan.get(&t)) else {
            return (source.to_owned(), false);
        };
        let b = r.b.unwrap_or(r.a);
        let mut affected = false;
        let mut axis = |one: Option<(u32, bool)>, two: Option<(u32, bool)>, by: &Axis, max: u32| {
            let (Some(one), Some(two)) = (one, two) else {
                // Every row or column: only what it holds can change.
                affected |= by.touches(1, max);
                return Some((one, two));
            };
            let (low, high) = (one.0.min(two.0), one.0.max(two.0));
            affected |= by.touches(low, high);
            let (a, z) = if r.b.is_some() {
                by.span(low, high, max)?
            } else {
                let i = by.point(low, max)?;
                (i, i)
            };
            let (a, z) = if one.0 <= two.0 { (a, z) } else { (z, a) };
            Some((Some((a, one.1)), Some((z, two.1))))
        };
        let rows = axis(r.a.row, b.row, &moves.rows, ROWS);
        let cols = axis(r.a.col, b.col, &moves.cols, COLS);
        let prefix = source.rfind('!').map_or("", |i| &source[..=i]);
        let (Some(rows), Some(cols)) = (rows, cols) else {
            return (format!("{prefix}#REF!"), true);
        };
        let first = formula::Corner {
            col: cols.0,
            row: rows.0,
        };
        let mut out = format!("{prefix}{}", formula::render(first));
        if r.b.is_some() {
            let second = formula::Corner {
                col: cols.1,
                row: rows.1,
            };
            out.push(':');
            out.push_str(&formula::render(second));
        }
        (out, affected)
    }

    fn table(&self, r: &TableRef, at: Option<Key>, source: &str) -> (String, bool) {
        let table = match &r.table {
            Some(name) => self.book.table(name),
            None => at.and_then(|k| self.book.table_at(k.0, k.1, k.2)),
        };
        let Some(table) = table else {
            return (source.to_owned(), false);
        };
        let Some(moved) = self.tables.get(&table.name.to_lowercase()) else {
            return (source.to_owned(), false);
        };
        let Some((first, last)) = &r.columns else {
            return (source.to_owned(), true);
        };
        let find = |name: &str| {
            let name = name.to_lowercase();
            table.columns.iter().position(|c| c.to_lowercase() == name)
        };
        let (Some(a), Some(b)) = (find(first), find(last)) else {
            return (source.to_owned(), true);
        };
        let kept: Vec<usize> = moved
            .columns
            .iter()
            .filter_map(|c| c.1)
            .filter(|i| (a.min(b)..=a.max(b)).contains(i))
            .collect();
        match (kept.first(), kept.last()) {
            (Some(_), Some(_)) if kept.contains(&a) && kept.contains(&b) => {
                (source.to_owned(), true)
            }
            // An end of the run is gone, so it closes up.
            (Some(&low), Some(&high)) => {
                let mut r = r.clone();
                r.columns = Some((table.columns[low].clone(), table.columns[high].clone()));
                let name = r.table.clone().unwrap_or_else(|| table.name.clone());
                (r.render(&name), true)
            }
            _ => ("#REF!".into(), true),
        }
    }

    /// Moves every reference in a formula written on sheet `home`.
    pub(super) fn formula(
        &self,
        text: &str,
        home: Option<usize>,
        at: Option<Key>,
    ) -> Result<Adjusted> {
        self.rewritten(text, home, at, None)
    }

    pub(super) fn rewritten(
        &self,
        text: &str,
        home: Option<usize>,
        at: Option<Key>,
        rule: Option<Rebase>,
    ) -> Result<Adjusted> {
        let tokens = formula::tokens(text)
            .ok()
            .with_context(|| format!("The formula ={text} can't be read, so it can't be moved."))?;
        let mut out = Adjusted {
            text: String::with_capacity(text.len()),
            affected: false,
        };
        for (token, span) in tokens {
            let source = &text[span];
            let (new, affected) = match &token {
                Token::Ref(r) => match (rule, home) {
                    (Some(rule), Some(home)) => (self.rule_reference(r, home, rule, source), false),
                    _ => self.reference(r, home, source),
                },
                Token::Table(r) => self.table(r, at, source),
                Token::Name(_, name) => {
                    let name = name.to_lowercase();
                    let hit = self.names.contains(&name) || self.tables.contains_key(&name);
                    (source.to_owned(), hit)
                }
                // These depend on where things are, not only on what they hold.
                Token::Func(name) => (
                    source.to_owned(),
                    matches!(
                        formula::function_name(name).as_str(),
                        "ROW" | "COLUMN" | "INDIRECT" | "OFFSET" | "CELL"
                    ),
                ),
                Token::Foreign => {
                    let sheets = source.split_once('!').map_or("", |s| s.0);
                    ensure!(
                        !sheets.contains(':') || sheets.contains('['),
                        "The formula ={text} spans several sheets, which Helix can't move."
                    );
                    (source.to_owned(), false)
                }
                _ => (source.to_owned(), false),
            };
            out.text.push_str(&new);
            out.affected |= affected;
        }
        Ok(out)
    }
}
