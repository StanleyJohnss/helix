//! Inserting and deleting whole rows and columns. Everything that names a cell
//! is moved along; what cannot be moved correctly is refused.
use super::{
    book::{self, Book, COLS, ROWS, Rect, Source, parse_cell},
    changes::Input,
    edit,
    eval::Key,
    formula::{self, Reference, TableRef, Token},
    splice::{self, Element},
    xml,
};
use crate::{Change, Location, address::Place};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::Range,
};

/// One insert or delete, in positions as they were before the edit.
#[derive(Clone, Copy, PartialEq)]
struct Op {
    at: u32,
    count: u32,
    delete: bool,
}

impl Op {
    fn end(&self) -> u32 {
        self.at + self.count - 1
    }
}

/// Where rows or columns go. Ops are held from the far end backwards, so each
/// one leaves the positions before the next one alone.
#[derive(Default)]
struct Axis(Vec<Op>);

impl Axis {
    fn point(&self, mut i: u32, max: u32) -> Option<u32> {
        for op in &self.0 {
            if op.delete {
                if (op.at..=op.end()).contains(&i) {
                    return None;
                }
                if i > op.end() {
                    i -= op.count;
                }
            } else if i >= op.at {
                i = i.checked_add(op.count).filter(|i| *i <= max)?;
            }
        }
        Some(i)
    }

    /// A range of positions. One that reaches the last keeps doing so.
    fn span(&self, mut a: u32, mut b: u32, max: u32) -> Option<(u32, u32)> {
        if a == 1 && b == max {
            return Some((a, b));
        }
        for op in &self.0 {
            let (open, n) = (b == max, op.count);
            if op.delete {
                if a >= op.at && b <= op.end() {
                    return None;
                }
                if a > op.end() {
                    a -= n;
                } else if a >= op.at {
                    a = op.at;
                }
                if !open && b > op.end() {
                    b -= n;
                } else if !open && b >= op.at {
                    b = op.at - 1;
                }
            } else {
                if a >= op.at {
                    a = a.checked_add(n).filter(|a| *a <= max)?;
                }
                if !open && b >= op.at {
                    b = b.saturating_add(n).min(max);
                }
            }
        }
        Some((a, b))
    }

    /// Whether a range gains or loses positions.
    fn touches(&self, a: u32, b: u32) -> bool {
        self.0.iter().any(|op| {
            if op.delete {
                op.at <= b && op.end() >= a
            } else {
                a < op.at && op.at <= b
            }
        })
    }

    /// The nearest position at or after `i` that survives.
    fn survivor(&self, mut i: u32) -> u32 {
        for op in self.0.iter().rev().filter(|op| op.delete) {
            if (op.at..=op.end()).contains(&i) {
                i = op.end() + 1;
            }
        }
        i
    }

    fn sort(&mut self) -> Result<()> {
        self.0
            .sort_by_key(|op| (std::cmp::Reverse(op.at), !op.delete));
        for (i, a) in self.0.iter().enumerate() {
            for b in &self.0[i + 1..] {
                let overlap = if a.delete && b.delete {
                    a.at <= b.end() && b.at <= a.end()
                } else if a.delete {
                    b.at > a.at && b.at <= a.end()
                } else {
                    b.delete && a.at > b.at && a.at <= b.end()
                };
                ensure!(
                    !overlap,
                    "Two changes insert or delete the same rows or columns."
                );
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Moves {
    rows: Axis,
    cols: Axis,
}

impl Moves {
    pub fn cell(&self, row: u32, col: u32) -> Option<(u32, u32)> {
        Some((self.rows.point(row, ROWS)?, self.cols.point(col, COLS)?))
    }

    fn rect(&self, r: Rect) -> Option<Rect> {
        let rows = self.rows.span(r.r1, r.r2, ROWS)?;
        let cols = self.cols.span(r.c1, r.c2, COLS)?;
        Some(Rect::new((rows.0, cols.0), (rows.1, cols.1)))
    }

    fn touches(&self, r: Rect) -> bool {
        self.rows.touches(r.r1, r.r2) || self.cols.touches(r.c1, r.c2)
    }

    /// A space separated list of ranges, without those that are gone.
    fn list(&self, value: &str) -> Result<Vec<Rect>> {
        value
            .split_whitespace()
            .map(|one| Rect::parse(one).context("A range in the sheet can't be read."))
            .filter_map(|r| r.map(|r| self.rect(r)).transpose())
            .collect()
    }
}

/// The same moves as a delimited file sees them, record by record.
impl Moves {
    pub fn row(&self, row: u32) -> bool {
        self.rows.point(row, ROWS).is_some()
    }

    /// Empty records that go right before `row`.
    pub fn inserted_rows(&self, row: u32) -> u32 {
        let inserts = self.rows.0.iter().filter(|op| !op.delete && op.at == row);
        inserts.map(|op| op.count).sum()
    }

    pub fn width(&self, width: u32) -> u32 {
        self.cols.span(1, width, u32::MAX).map_or(0, |s| s.1)
    }

    /// Which old field each new one holds, or `None` if the record stays.
    pub fn fields(&self, count: u32) -> Option<Vec<Option<usize>>> {
        if !self.cols.0.iter().any(|op| op.at <= count) {
            return None;
        }
        let mut out: Vec<Option<usize>> = (0..count as usize).map(Some).collect();
        // Held from the far end backwards, so earlier positions still stand.
        for op in &self.cols.0 {
            let at = op.at as usize - 1;
            if at >= out.len() {
                continue;
            }
            if op.delete {
                out.drain(at..(at + op.count as usize).min(out.len()));
            } else {
                out.splice(at..at, std::iter::repeat_n(None, op.count as usize));
            }
        }
        Some(out)
    }
}

fn names(list: &[Rect]) -> String {
    list.iter().map(Rect::name).collect::<Vec<_>>().join(" ")
}

/// A change that moves cells: which sheet, the area, and what to do.
pub struct Structural {
    sheet: String,
    rows: Option<(u32, u32)>,
    cols: Option<(u32, u32)>,
    delete: bool,
    after: bool,
}

/// The change as an insert or delete of whole rows or columns, if it is one.
pub fn structural(change: &Change) -> Result<Option<Structural>> {
    if !change.delete && change.insert.is_none() {
        return Ok(None);
    }
    // Only the `5:7` and `C:D` spellings move cells; a range of cells, however
    // long, is cleared.
    let area = change.at.as_deref().and_then(|at| {
        let Place::Cells(sheet, a, b) = Location::parse(at).ok()?.place else {
            return None;
        };
        let plain = at
            .replace("%3A", ":")
            .replace("%3a", ":")
            .replace("%24", "$");
        let written = plain.split("&text=").next()?.rsplit(['!', '=']).next()?;
        let rows = !written.bytes().any(|c| c.is_ascii_alphabetic());
        let cols = !written.bytes().any(|c| c.is_ascii_digit());
        (written.contains(':') && rows != cols).then_some((sheet, rows, a, b))
    });
    let Some((sheet, by_row, a, b)) = area else {
        ensure!(
            change.insert.is_none(),
            "Insert whole rows, such as cells=Sheet1!5:5, or columns, such as cells=Sheet1!C:C."
        );
        return Ok(None);
    };
    ensure!(
        change.value.is_none()
            && change.values.is_none()
            && change.formula.is_none()
            && change.text.is_none()
            && change.find.is_none()
            && !(change.delete && change.insert.is_some()),
        "Insert or delete rows and columns on their own, then write to them in another edit."
    );
    let after = match change.insert.as_deref() {
        None | Some("before") => false,
        Some("after") => true,
        Some(_) => bail!("`insert` is \"before\" or \"after\"."),
    };
    Ok(Some(Structural {
        sheet,
        rows: by_row.then_some((a.0 as u32, b.0 as u32)),
        cols: (!by_row).then_some((a.1 as u32, b.1 as u32)),
        delete: change.delete,
        after,
    }))
}

pub fn plan(book: &Book, list: &[Structural]) -> Result<HashMap<usize, Moves>> {
    let mut plan: HashMap<usize, Moves> = HashMap::new();
    for change in list {
        let index = book.sheet_named(&change.sheet)?;
        let sheet = &book.sheets[index];
        ensure!(
            !sheet.part.contains("chartsheets/"),
            "{} is a chart sheet and has no cells.",
            sheet.name
        );
        let moves = plan.entry(index).or_default();
        for (range, axis, max) in [
            (change.rows, &mut moves.rows, ROWS),
            (change.cols, &mut moves.cols, COLS),
        ] {
            let Some((first, last)) = range else {
                continue;
            };
            let count = last - first + 1;
            let at = if change.after { last + 1 } else { first };
            ensure!(
                at <= max,
                "Nothing can be inserted past the end of the sheet."
            );
            axis.0.push(Op {
                at,
                count,
                delete: change.delete,
            });
        }
    }
    for moves in plan.values_mut() {
        moves.rows.sort()?;
        moves.cols.sort()?;
    }
    Ok(plan)
}

/// How one table changes.
struct TableMove {
    /// The columns as they will be, `None` for new ones.
    columns: Vec<(String, Option<usize>)>,
    area: Rect,
    totals: u32,
}

struct Ctx<'a> {
    book: &'a Book,
    plan: HashMap<usize, Moves>,
    /// By lower-case name, only the tables that gain or lose cells.
    tables: HashMap<String, TableMove>,
    /// Lower-case defined names whose range gains or loses cells.
    names: HashSet<String>,
}

/// Where the first cell of a rule's ranges goes. Its relative references are
/// offsets that every cell of the ranges shares.
#[derive(Clone, Copy)]
struct Rebase {
    old: (u32, u32),
    new: (u32, u32),
    /// The far corner of the ranges before the edit.
    last: (u32, u32),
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

struct Adjusted {
    text: String,
    /// The result may differ, so it has to be calculated again.
    affected: bool,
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
    fn formula(&self, text: &str, home: Option<usize>, at: Option<Key>) -> Result<Adjusted> {
        self.rewritten(text, home, at, None)
    }

    fn rewritten(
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

fn table_moves(book: &Book, plan: &HashMap<usize, Moves>) -> Result<HashMap<String, TableMove>> {
    let mut out = HashMap::new();
    for table in &book.tables {
        let Some(moves) = plan.get(&table.sheet) else {
            continue;
        };
        if !moves.touches(table.area) {
            continue;
        }
        let name = &table.name;
        let old = table.area;
        let area = moves.rect(old).with_context(|| {
            format!("That removes the whole table {name}. Delete the table in Excel first.")
        })?;
        ensure!(
            table.header == 0 || moves.rows.point(old.r1, ROWS).is_some(),
            "That removes the header row of the table {name}."
        );
        let totals = u32::from(table.totals > 0 && moves.rows.point(old.r2, ROWS).is_some());
        let totals = totals * table.totals;
        ensure!(
            area.r2 - area.r1 + 1 > table.header + totals,
            "That removes every data row of the table {name}. Keep at least one."
        );
        let mut columns: Vec<(String, Option<usize>)> = Vec::new();
        let mut kept = BTreeMap::new();
        for (i, column) in table.columns.iter().enumerate() {
            if let Some(at) = moves.cols.point(old.c1 + i as u32, COLS) {
                kept.insert(at, (column.clone(), Some(i)));
            }
        }
        let mut taken: HashSet<String> = table.columns.iter().map(|c| c.to_lowercase()).collect();
        let mut number = 1;
        for at in area.c1..=area.c2 {
            columns.push(kept.remove(&at).unwrap_or_else(|| {
                while !taken.insert(format!("column{number}")) {
                    number += 1;
                }
                (format!("Column{number}"), None)
            }));
        }
        out.insert(
            name.to_lowercase(),
            TableMove {
                columns,
                area,
                totals,
            },
        );
    }
    Ok(out)
}

/// The elements of one part and the changes to make to it.
struct Part<'t> {
    text: &'t str,
    elements: Vec<Element<'t>>,
    parents: Vec<usize>,
    edits: Vec<(Range<usize>, String)>,
    removed: Vec<bool>,
}

impl<'t> Part<'t> {
    fn new(text: &'t str) -> Result<Self> {
        let elements = splice::elements(text)?;
        let mut stack: Vec<usize> = Vec::new();
        let parents = elements
            .iter()
            .enumerate()
            .map(|(i, e)| {
                stack.truncate(e.depth);
                let parent = stack.last().copied().unwrap_or(0);
                stack.push(i);
                parent
            })
            .collect();
        Ok(Self {
            text,
            removed: vec![false; elements.len()],
            elements,
            parents,
            edits: Vec::new(),
        })
    }

    fn local(&self, i: usize) -> &'t str {
        self.elements[i].local()
    }

    fn inside(&self, i: usize) -> impl Iterator<Item = usize> + use<'_, 't> {
        let depth = self.elements[i].depth;
        (i + 1..self.elements.len()).take_while(move |&j| self.elements[j].depth > depth)
    }

    fn content(&self, i: usize) -> Result<String> {
        let e = &self.elements[i];
        let raw = &self.text[e.body..e.close.max(e.body)];
        ensure!(
            !raw.contains('<'),
            "A formula is stored in a form Helix can't rewrite."
        );
        Ok(quick_xml::escape::unescape(raw)?.into_owned())
    }

    /// Moves the references held in attributes of an element.
    fn relink(&mut self, ctx: &Ctx, i: usize, names: &[&str], home: Option<usize>) -> Result<()> {
        let mut attrs = Vec::new();
        for &name in names {
            if let Some(old) = self.elements[i].attr(name) {
                let new = ctx.formula(&old, home, None)?.text;
                attrs.push((name, Some(new)));
            }
        }
        self.set(i, &attrs);
        Ok(())
    }

    fn set_content(&mut self, i: usize, value: &str) {
        let e = self.elements[i];
        let range = e.body..e.close;
        self.edits.push((range, xml::escape(value)));
    }

    fn set(&mut self, i: usize, attrs: &[(&str, Option<String>)]) {
        let e = self.elements[i];
        if attrs.iter().all(|(k, v)| e.attr(k) == *v) {
            return;
        }
        let mut tag = e.edit();
        for (k, v) in attrs {
            tag.set(k, v.clone());
        }
        self.edits.push((e.start..e.body, tag.write(e.empty())));
    }

    /// An element with the changes already made inside it, which are taken
    /// off the list.
    fn taken(&mut self, i: usize) -> String {
        let e = self.elements[i];
        let (inside, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.edits)
            .into_iter()
            .partition(|(r, _)| r.start >= e.start && r.end <= e.end);
        self.edits = rest;
        let inside = inside
            .into_iter()
            .map(|(r, new)| (r.start - e.start..r.end - e.start, new))
            .collect();
        splice::apply(&self.text[e.span()], inside)
    }

    fn remove(&mut self, i: usize) {
        self.removed[i] = true;
    }

    /// Drops containers that lost everything, fixes counts and applies.
    fn finish(mut self) -> Option<String> {
        const CONTAINERS: [&str; 13] = [
            "mergeCells",
            "hyperlinks",
            "dataValidations",
            "cols",
            "rowBreaks",
            "colBreaks",
            "ignoredErrors",
            "protectedRanges",
            "conditionalFormattings",
            "sparklines",
            "sparklineGroup",
            "sparklineGroups",
            "ext",
        ];
        let mut children = vec![(0usize, 0usize); self.elements.len()];
        for i in (1..self.elements.len()).rev() {
            let (all, gone) = children[i];
            if all > 0 && all == gone && CONTAINERS.contains(&self.local(i)) {
                self.removed[i] = true;
            } else if gone > 0 && self.elements[i].attr("count").is_some() {
                self.set(i, &[("count", Some((all - gone).to_string()))]);
            }
            let parent = self.parents[i];
            children[parent].0 += 1;
            children[parent].1 += usize::from(self.removed[i]);
        }
        let mut spans: Vec<Range<usize>> = Vec::new();
        for (i, e) in self.elements.iter().enumerate() {
            if self.removed[i] && spans.last().is_none_or(|s| e.start >= s.end) {
                spans.push(e.span());
            }
        }
        self.edits.retain(|(range, _)| {
            let at = spans.partition_point(|s| s.end <= range.start);
            spans.get(at).is_none_or(|s| range.start < s.start)
        });
        self.edits
            .extend(spans.into_iter().map(|s| (s, String::new())));
        (!self.edits.is_empty()).then(|| splice::apply(self.text, self.edits))
    }
}

/// A shared formula group of one sheet.
struct Group {
    text: String,
    row: u32,
    col: u32,
    changed: bool,
}

/// Where a cell and its formula element are.
struct Placed {
    element: usize,
    row: u32,
    col: u32,
    formula: Option<usize>,
}

/// Formulas and positions inside `sheetData`.
fn cells(
    part: &mut Part,
    ctx: &Ctx,
    index: usize,
    data: usize,
    affected: &mut HashSet<Key>,
) -> Result<()> {
    let moves = ctx.plan.get(&index);
    let sheet = &ctx.book.sheets[index].name;
    let mut rows: Vec<(usize, u32)> = Vec::new();
    let mut cells: Vec<Placed> = Vec::new();
    let (mut number, mut column) = (0u32, 0u32);
    for i in part.inside(data).collect::<Vec<_>>() {
        let e = part.elements[i];
        match (e.depth - part.elements[data].depth, e.local()) {
            (1, "row") => {
                let next = e.attr("r").and_then(|v| v.parse().ok());
                number = next.unwrap_or(number.saturating_add(1));
                column = 0;
                rows.push((i, number));
            }
            (2, "c") => {
                column = e
                    .attr("r")
                    .and_then(|r| parse_cell(&r))
                    .map_or(column + 1, |c| c.1);
                cells.push(Placed {
                    element: i,
                    row: number,
                    col: column,
                    formula: None,
                });
            }
            (3, "f") => {
                if let Some(cell) = cells.last_mut() {
                    cell.formula = Some(i);
                }
            }
            _ => {}
        }
    }
    let mut groups: HashMap<String, Group> = HashMap::new();
    for cell in &cells {
        let Some(f) = cell.formula else { continue };
        let e = part.elements[f];
        if e.attr("t").as_deref() == Some("shared")
            && let Some(si) = e.attr("si")
            && !part.content(f)?.is_empty()
        {
            let group = Group {
                text: part.content(f)?,
                row: cell.row,
                col: cell.col,
                changed: false,
            };
            groups.insert(si, group);
        }
    }
    // A group stays shared only if no member moves or changes.
    let shared = |groups: &HashMap<String, Group>, si: &str, row: u32, col: u32| {
        groups.get(si).map(|g| {
            formula::shift(
                &g.text,
                i64::from(row) - i64::from(g.row),
                i64::from(col) - i64::from(g.col),
            )
        })
    };
    for cell in &cells {
        let Some(f) = cell.formula else { continue };
        let e = part.elements[f];
        let Some(si) = e
            .attr("si")
            .filter(|_| e.attr("t").as_deref() == Some("shared"))
        else {
            continue;
        };
        let Some(text) = shared(&groups, &si, cell.row, cell.col) else {
            continue;
        };
        let key = (index, cell.row, cell.col);
        let moved = moves.is_some_and(|m| m.cell(cell.row, cell.col) != Some((cell.row, cell.col)));
        if (moved || ctx.formula(&text, Some(index), Some(key))?.text != text)
            && let Some(group) = groups.get_mut(&si)
        {
            group.changed = true;
        }
    }
    for cell in &cells {
        let (row, col) = match moves {
            Some(m) => match m.cell(cell.row, cell.col) {
                Some(at) => at,
                None => {
                    let pushed = m.rows.point(cell.row, u32::MAX).is_some_and(|r| r > ROWS)
                        || m.cols.point(cell.col, u32::MAX).is_some_and(|c| c > COLS);
                    let holds = part
                        .inside(cell.element)
                        .any(|i| matches!(part.local(i), "v" | "f" | "is"));
                    ensure!(
                        !(pushed && holds),
                        "That would push data off the end of {sheet}."
                    );
                    part.remove(cell.element);
                    continue;
                }
            },
            None => (cell.row, cell.col),
        };
        if moves.is_some() {
            part.set(cell.element, &[("r", Some(book::cell_name(row, col)))]);
        }
        let Some(f) = cell.formula else { continue };
        let e = part.elements[f];
        let key = (index, cell.row, cell.col);
        let kind = e.attr("t").unwrap_or_default();
        match kind.as_str() {
            "dataTable" => ensure!(
                moves.is_none(),
                "{sheet} holds a data table, which Helix can't move."
            ),
            "shared" => {
                let Some(si) = e.attr("si") else { continue };
                let Some(text) = shared(&groups, &si, cell.row, cell.col) else {
                    continue;
                };
                let adjusted = ctx.formula(&text, Some(index), Some(key))?;
                if adjusted.affected {
                    affected.insert((index, row, col));
                }
                if groups.get(&si).is_some_and(|g| g.changed) {
                    let name = e.name();
                    let text = xml::escape(&adjusted.text);
                    part.edits
                        .push((e.span(), format!("<{name}>{text}</{name}>")));
                }
            }
            _ => {
                let text = part.content(f)?;
                if text.is_empty() {
                    continue;
                }
                let adjusted = ctx.formula(&text, Some(index), Some(key))?;
                let mut hit = adjusted.affected;
                if kind == "array"
                    && let Some(area) = e.attr("ref").as_deref().and_then(Rect::parse)
                    && let Some(m) = moves
                {
                    ensure!(
                        !m.touches(area) || m.rect(area).is_none(),
                        "That cuts through the array formula at {}.",
                        area.name()
                    );
                    hit |= m.touches(area);
                    if let Some(new) = m.rect(area) {
                        part.set(f, &[("ref", Some(new.name()))]);
                    }
                }
                if hit {
                    affected.insert((index, row, col));
                }
                if adjusted.text != text {
                    part.set_content(f, &adjusted.text);
                }
            }
        }
    }
    if let Some(m) = moves {
        for (i, number) in rows {
            match m.rows.point(number, ROWS) {
                Some(new) => part.set(i, &[("r", Some(new.to_string())), ("spans", None)]),
                None => part.remove(i),
            }
        }
    }
    Ok(())
}

/// Conditional formats and validations, whose formulas are written for the
/// first cell of the ranges they apply to.
fn rule(part: &mut Part, ctx: &Ctx, index: usize, block: usize, list: Option<usize>) -> Result<()> {
    let value = match list {
        Some(i) => part.content(i)?,
        None => part.elements[block].attr("sqref").unwrap_or_default(),
    };
    let moves = ctx.plan.get(&index);
    let old: Vec<Rect> = value.split_whitespace().filter_map(Rect::parse).collect();
    let anchor = old
        .iter()
        .fold((ROWS, COLS), |a, r| (a.0.min(r.r1), a.1.min(r.c1)));
    let last = old
        .iter()
        .fold((1, 1), |a, r| (a.0.max(r.r2), a.1.max(r.c2)));
    let mut top = anchor;
    if let Some(m) = moves {
        let new = m.list(&value)?;
        if new.is_empty() && !old.is_empty() {
            part.remove(block);
            return Ok(());
        }
        top = new
            .iter()
            .fold((ROWS, COLS), |a, r| (a.0.min(r.r1), a.1.min(r.c1)));
        match list {
            Some(i) if new != old => part.set_content(i, &names(&new)),
            None if new != old => part.set(block, &[("sqref", Some(names(&new)))]),
            _ => {}
        }
    }
    let rebase = Rebase {
        old: anchor,
        new: top,
        last,
    };
    let adjust = |text: &str| -> Result<String> {
        Ok(ctx.rewritten(text, Some(index), None, Some(rebase))?.text)
    };
    for i in part.inside(block).collect::<Vec<_>>() {
        match part.local(i) {
            "formula" | "formula1" | "formula2" | "f" => {
                // `x14` wraps the text in another element.
                if part.inside(i).next().is_some() {
                    continue;
                }
                let text = part.content(i)?;
                let new = adjust(&text)?;
                if new != text {
                    part.set_content(i, &new);
                }
            }
            "cfvo" => {
                if let Some(text) = part.elements[i].attr("val") {
                    part.set(i, &[("val", Some(adjust(&text)?))]);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn worksheet(
    text: &str,
    ctx: &Ctx,
    index: usize,
    affected: &mut HashSet<Key>,
) -> Result<Option<String>> {
    let mut part = Part::new(text)?;
    let moves = ctx.plan.get(&index);
    let sheet = &ctx.book.sheets[index].name;
    let mut skip = 0;
    // A view that lost a split keeps one selection, in the pane that is left.
    let mut panes: Option<(usize, usize, Option<&str>)> = None;
    for i in 1..part.elements.len() {
        let e = part.elements[i];
        if e.start < skip {
            continue;
        }
        let parent = part.local(part.parents[i]);
        match (e.local(), moves) {
            ("sheetData", _) => {
                cells(&mut part, ctx, index, i, affected)?;
                skip = e.end;
            }
            ("conditionalFormatting", _) => {
                // `x14` keeps the ranges in a child.
                let list = part.inside(i).find(|&j| part.local(j) == "sqref");
                rule(&mut part, ctx, index, i, list)?;
                skip = e.end;
            }
            ("dataValidation", _) => {
                let list = part.inside(i).find(|&j| part.local(j) == "sqref");
                rule(&mut part, ctx, index, i, list)?;
                skip = e.end;
            }
            ("sparklineGroup", _) => {
                // The date axis of the group is a plain reference.
                for j in part.inside(i).collect::<Vec<_>>() {
                    if part.local(j) == "f" {
                        let old = part.content(j)?;
                        let new = ctx.formula(&old, Some(index), None)?.text;
                        if new != old {
                            part.set_content(j, &new);
                        }
                    } else if let Some(m) = moves
                        && part.local(j) == "sqref"
                    {
                        let new = m.list(&part.content(j)?)?;
                        if new.is_empty() {
                            part.remove(part.parents[j]);
                        } else {
                            part.set_content(j, &names(&new));
                        }
                    }
                }
                skip = e.end;
            }
            ("hyperlink", _) => {
                let mut attrs = Vec::new();
                // With a relationship it is a fragment of that address.
                if e.rel().is_none()
                    && let Some(location) = e.attr("location")
                    && let Ok(new) = ctx.formula(&location, Some(index), None)
                {
                    attrs.push(("location", Some(new.text)));
                }
                if let Some(m) = moves
                    && let Some(area) = e.attr("ref").as_deref().and_then(Rect::parse)
                {
                    match m.rect(area) {
                        Some(new) => attrs.push(("ref", Some(new.name()))),
                        None => part.remove(i),
                    }
                }
                part.set(i, &attrs);
            }
            ("controlPr", _) => {
                part.relink(ctx, i, &["linkedCell", "listFillRange"], Some(index))?;
            }
            (_, None) => {}
            ("oleObjects" | "controls" | "scenarios" | "dataConsolidate", _) => {
                bail!("{sheet} holds embedded objects or scenarios, which Helix can't move.")
            }
            ("dimension" | "autoFilter" | "sortState" | "sortCondition" | "mergeCell", Some(m)) => {
                let Some(area) = e.attr("ref").as_deref().and_then(Rect::parse) else {
                    continue;
                };
                match m.rect(area) {
                    None if e.local() == "dimension" => part.set(i, &[("ref", Some("A1".into()))]),
                    None => part.remove(i),
                    // Merging one cell is not a thing.
                    Some(new) if e.local() == "mergeCell" && new.size() == 1 => part.remove(i),
                    Some(new) if new != area => part.set(i, &[("ref", Some(new.name()))]),
                    Some(_) => {}
                }
                if e.local() == "autoFilter"
                    && let Some(new) = m.rect(area)
                {
                    filter_columns(&mut part, i, m, area, new);
                }
            }
            ("col", Some(m)) => {
                let number = |name: &str| e.attr(name).and_then(|v| v.parse::<u32>().ok());
                let (Some(min), Some(max)) = (number("min"), number("max")) else {
                    continue;
                };
                match m.cols.span(min, max.min(COLS), COLS) {
                    Some((a, b)) => part.set(
                        i,
                        &[("min", Some(a.to_string())), ("max", Some(b.to_string()))],
                    ),
                    None => part.remove(i),
                }
            }
            ("brk", Some(m)) => {
                let (axis, max) = if parent == "rowBreaks" {
                    (&m.rows, ROWS)
                } else {
                    (&m.cols, COLS)
                };
                if let Some(id) = e.attr("id").and_then(|v| v.parse().ok()) {
                    match axis.point(id, max) {
                        Some(new) => part.set(i, &[("id", Some(new.to_string()))]),
                        None => part.remove(i),
                    }
                }
            }
            ("ignoredError" | "protectedRange", Some(m)) => {
                let Some(value) = e.attr("sqref") else {
                    continue;
                };
                let new = m.list(&value)?;
                if new.is_empty() {
                    part.remove(i);
                } else {
                    part.set(i, &[("sqref", Some(names(&new)))]);
                }
            }
            ("selection", Some(m)) => {
                let view = panes.filter(|p| p.0 == part.parents[i]);
                if view.is_some_and(|p| p.1 != i) {
                    part.remove(i);
                    continue;
                }
                let new = e
                    .attr("sqref")
                    .map(|v| m.list(&v))
                    .transpose()?
                    .filter(|n| !n.is_empty());
                let active = e.attr("activeCell").and_then(|v| parse_cell(&v));
                let active = active.map(|a| {
                    let (r, c) = m.cell(a.0, a.1).unwrap_or(a);
                    book::cell_name(r, c)
                });
                let sqref = match &new {
                    Some(new) => Some(names(new)),
                    None => active.clone(),
                };
                let mut attrs = vec![("sqref", sqref), ("activeCell", active)];
                if let Some((.., pane)) = view {
                    attrs.push(("pane", pane.map(str::to_owned)));
                }
                part.set(i, &attrs);
            }
            ("pane", Some(m)) => {
                if !e.attr("state").is_some_and(|s| s.starts_with("frozen")) {
                    continue;
                }
                let split = |name: &str, axis: &Axis, max: u32| {
                    let n: u32 = e.attr(name)?.parse().ok().filter(|n| *n > 0)?;
                    let kept = axis.span(1, n, max)?.1;
                    Some(kept)
                };
                let x = split("xSplit", &m.cols, COLS);
                let y = split("ySplit", &m.rows, ROWS);
                let had = |name: &str| e.attr(name).is_some_and(|v| v != "0");
                let left = match (x, y) {
                    (Some(_), None) => Some("topRight"),
                    (None, Some(_)) => Some("bottomLeft"),
                    _ => None,
                };
                let lost = (had("xSplit") && x.is_none()) || (had("ySplit") && y.is_none());
                if lost {
                    let view = part.parents[i];
                    let active = e.attr("activePane");
                    let selections = || part.inside(view).filter(|&j| part.local(j) == "selection");
                    let kept = selections()
                        .find(|&j| part.elements[j].attr("pane") == active)
                        .or_else(|| selections().last());
                    if let Some(kept) = kept {
                        panes = Some((view, kept, left));
                    }
                }
                if x.is_none() && y.is_none() {
                    part.remove(i);
                    continue;
                }
                let corner = book::cell_name(y.map_or(1, |y| y + 1), x.map_or(1, |x| x + 1));
                part.set(
                    i,
                    &[
                        ("xSplit", x.map(|x| x.to_string())),
                        ("ySplit", y.map(|y| y.to_string())),
                        ("topLeftCell", Some(corner)),
                        (
                            "activePane",
                            left.filter(|_| lost)
                                .map(str::to_owned)
                                .or_else(|| e.attr("activePane")),
                        ),
                    ],
                );
            }
            _ => {}
        }
    }
    Ok(part.finish())
}

/// `colId` counts from the first column of the filter.
fn filter_columns(part: &mut Part, filter: usize, moves: &Moves, old: Rect, new: Rect) {
    for i in part.inside(filter).collect::<Vec<_>>() {
        let e = part.elements[i];
        if e.local() != "filterColumn" {
            continue;
        }
        let Some(id) = e.attr("colId").and_then(|v| v.parse::<u32>().ok()) else {
            continue;
        };
        match moves.cols.point(old.c1.saturating_add(id), COLS) {
            Some(at) if at >= new.c1 => part.set(i, &[("colId", Some((at - new.c1).to_string()))]),
            _ => part.remove(i),
        }
    }
}

fn table_part(text: &str, ctx: &Ctx, name: &str, sheet: usize) -> Result<Option<String>> {
    let mut part = Part::new(text)?;
    let moves = &ctx.plan[&sheet];
    let Some(table) = ctx.book.table(name) else {
        return Ok(None);
    };
    let old = table.area;
    let moved = ctx.tables.get(&name.to_lowercase());
    let area = match moved {
        Some(m) => m.area,
        None => moves.rect(old).context("A table would be lost.")?,
    };
    let root = part.elements[0];
    ensure!(
        !matches!(
            root.attr("tableType").as_deref(),
            Some("queryTable" | "xml")
        ) || moved.is_none(),
        "The table {name} is filled by a data connection, so Helix can't resize it."
    );
    let mut attrs = vec![("ref", Some(area.name()))];
    if moved.is_some_and(|m| m.totals == 0) && table.totals > 0 {
        attrs.push(("totalsRowCount", None));
        attrs.push(("totalsRowShown", Some("0".into())));
    }
    part.set(0, &attrs);
    let mut columns = Vec::new();
    for i in 1..part.elements.len() {
        let e = part.elements[i];
        match e.local() {
            "autoFilter" | "sortState" | "sortCondition" => {
                let Some(range) = e.attr("ref").as_deref().and_then(Rect::parse) else {
                    continue;
                };
                match moves.rect(range) {
                    Some(new) => {
                        part.set(i, &[("ref", Some(new.name()))]);
                        if e.local() == "autoFilter" {
                            filter_columns(&mut part, i, moves, range, new);
                        }
                    }
                    None => part.remove(i),
                }
            }
            "tableColumn" => columns.push(i),
            "calculatedColumnFormula" | "totalsRowFormula" => {
                let text = part.content(i)?;
                let at = Some((sheet, old.r1 + table.header, old.c1));
                let new = ctx.formula(&text, Some(sheet), at)?.text;
                if new != text {
                    part.set_content(i, &new);
                }
            }
            _ => {}
        }
    }
    if let Some(moved) = moved
        && !columns.is_empty()
        && moved
            .columns
            .iter()
            .map(|c| c.1)
            .ne((0..columns.len()).map(Some))
    {
        let parent = part.parents[columns[0]];
        let container = part.elements[parent];
        let mut id = columns
            .iter()
            .filter_map(|&i| part.elements[i].attr("id")?.parse::<u32>().ok())
            .max()
            .unwrap_or(0);
        let prefix = container.prefix();
        let body: String = moved
            .columns
            .iter()
            .map(|(name, was)| match was.and_then(|i| columns.get(i)) {
                Some(&i) => Ok(part.taken(i)),
                None => {
                    id = id
                        .checked_add(1)
                        .context("The table has no free column IDs.")?;
                    Ok(format!(
                        "<{prefix}tableColumn id=\"{id}\" name=\"{name}\"/>"
                    ))
                }
            })
            .collect::<Result<_>>()?;
        let mut tag = container.edit();
        tag.set("count", Some(moved.columns.len().to_string()));
        part.edits
            .retain(|(r, _)| r.start < container.start || r.start >= container.end);
        part.edits.push((
            container.span(),
            format!("{}{body}</{}>", tag.write(false), tag.name),
        ));
    }
    Ok(part.finish())
}

/// Moves what floats over the sheet, if the sheet moves, and the cells its
/// shapes show. Anchors count from zero.
fn drawing(
    text: &str,
    ctx: &Ctx,
    home: Option<usize>,
    moves: Option<&Moves>,
) -> Result<Option<String>> {
    let mut part = Part::new(text)?;
    for i in 1..part.elements.len() {
        part.relink(ctx, i, &["textlink"], home)?;
        let Some(moves) = moves else { continue };
        if !matches!(part.local(i), "twoCellAnchor" | "oneCellAnchor")
            || part.elements[i].attr("editAs").as_deref() == Some("absolute")
        {
            continue;
        }
        for j in part.inside(i).collect::<Vec<_>>() {
            let parent = part.local(part.parents[j]);
            let (axis, max) = match part.local(j) {
                "row" => (&moves.rows, ROWS),
                "col" => (&moves.cols, COLS),
                _ => continue,
            };
            // An anchor inside this one, which only a damaged file has, gets
            // its own turn.
            if !matches!(parent, "from" | "to") || part.parents[part.parents[j]] != i {
                continue;
            }
            let Ok(old) = part.content(j)?.trim().parse::<u32>() else {
                continue;
            };
            let at = old.saturating_add(1).min(max);
            // A deleted anchor closes up to where the rows were.
            let new = axis
                .point(axis.survivor(at), max)
                .unwrap_or(max)
                .saturating_sub(1);
            if new != old {
                part.set_content(j, &new.to_string());
            }
        }
    }
    Ok(part.finish())
}

/// Chart series. A lost range loses its cached points too.
fn chart(text: &str, ctx: &Ctx) -> Result<Option<String>> {
    let mut part = Part::new(text)?;
    for i in 1..part.elements.len() {
        if part.local(i) != "f" || part.inside(i).next().is_some() {
            continue;
        }
        let old = part.content(i)?;
        let new = ctx.formula(&old, None, None)?.text;
        if new == old {
            continue;
        }
        part.set_content(i, &new);
        if new.contains("#REF!") {
            let parent = part.parents[i];
            for j in part.inside(parent).collect::<Vec<_>>() {
                if matches!(part.local(j), "numCache" | "strCache") {
                    part.remove(j);
                }
            }
        }
    }
    Ok(part.finish())
}

fn notes(text: &str, moves: &Moves, name: &str) -> Result<(Option<String>, bool)> {
    let mut part = Part::new(text)?;
    let (mut all, mut gone) = (0, 0);
    for i in 1..part.elements.len() {
        if part.local(i) != name {
            continue;
        }
        all += 1;
        let Some((r, c)) = part.elements[i].attr("ref").and_then(|v| parse_cell(&v)) else {
            continue;
        };
        match moves.cell(r, c) {
            Some((r, c)) => part.set(i, &[("ref", Some(book::cell_name(r, c)))]),
            None => {
                part.remove(i);
                gone += 1;
            }
        }
    }
    Ok((part.finish(), all > 0 && all == gone))
}

/// The cells a form control is tied to.
fn control(text: &str, ctx: &Ctx, home: usize) -> Result<Option<String>> {
    let mut part = Part::new(text)?;
    for i in 0..part.elements.len() {
        let names = ["fmlaLink", "fmlaRange", "fmlaTxbx", "fmlaGroup"];
        part.relink(ctx, i, &names, Some(home))?;
    }
    Ok(part.finish())
}

/// The same, as the drawn form of a control repeats them.
fn vml_links(text: &str, ctx: &Ctx, home: usize) -> Result<Option<String>> {
    let mut out = text.to_owned();
    for tag in ["FmlaLink", "FmlaRange", "FmlaTxbx", "FmlaGroup"] {
        let (open, close) = (format!("<x:{tag}>"), format!("</x:{tag}>"));
        let mut from = 0;
        while let Some(found) = out[from..].find(&open) {
            let start = from + found + open.len();
            let Some(length) = out[start..].find(&close) else {
                break;
            };
            let old = quick_xml::escape::unescape(&out[start..start + length])?;
            let new = xml::escape(&ctx.formula(&old, Some(home), None)?.text);
            out.replace_range(start..start + length, &new);
            from = start + new.len();
        }
    }
    Ok((out != text).then_some(out))
}

/// Comment boxes. VML is often not well formed, so it is read as text.
fn vml(text: &str, moves: &Moves) -> Option<String> {
    let value = |shape: &str, tag: &str| -> Option<Range<usize>> {
        let open = format!("<x:{tag}>");
        let start = shape.find(&open)? + open.len();
        Some(start..start + shape[start..].find('<')?)
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<v:shape ") {
        let Some(length) = rest[start..].find("</v:shape>") else {
            break;
        };
        let end = start + length + "</v:shape>".len();
        out.push_str(&rest[..start]);
        let mut shape = rest[start..end].to_owned();
        rest = &rest[end..];
        let number = |shape: &str, tag| shape[value(shape, tag)?].trim().parse::<u32>().ok();
        let (Some(row), Some(col)) = (number(&shape, "Row"), number(&shape, "Column")) else {
            out.push_str(&shape);
            continue;
        };
        let Some((r, c)) = moves.cell(row.saturating_add(1), col.saturating_add(1)) else {
            continue;
        };
        let by = (
            i64::from(r - 1) - i64::from(row),
            i64::from(c - 1) - i64::from(col),
        );
        for (tag, new) in [("Row", r - 1), ("Column", c - 1)] {
            if let Some(range) = value(&shape, tag) {
                shape.replace_range(range, &new.to_string());
            }
        }
        if by != (0, 0)
            && let Some(range) = value(&shape, "Anchor")
        {
            // Left column, offset, top row, offset, then the other corner.
            let anchor: Vec<String> = shape[range.clone()]
                .split(',')
                .enumerate()
                .map(|(n, v)| match (n % 4, v.trim().parse::<i64>()) {
                    (0, Ok(v)) => (v + by.1).max(0).to_string(),
                    (2, Ok(v)) => (v + by.0).max(0).to_string(),
                    _ => v.trim().to_owned(),
                })
                .collect();
            shape.replace_range(range, &anchor.join(", "));
        }
        out.push_str(&shape);
    }
    out.push_str(rest);
    (out != text).then_some(out)
}

type Out = BTreeMap<String, Option<Vec<u8>>>;

fn rewrite(
    source: &mut Source,
    out: &mut Out,
    path: &str,
    change: impl FnOnce(&str) -> Result<Option<String>>,
) -> Result<()> {
    if !source.package.has(path) {
        return Ok(());
    }
    let (text, mark) = edit::utf8(source.package.read(path)?)?;
    if let Some(new) = change(&text)? {
        out.insert(path.to_owned(), Some(edit::done(new, mark)));
    }
    Ok(())
}

/// Removes a part along with what points at it.
fn drop_part(source: &mut Source, out: &mut Out, owner: &str, path: &str) -> Result<()> {
    out.insert(path.to_owned(), None);
    let rels = xml::rels_of(owner);
    for (part, attr) in [
        (rels.as_str(), "Target"),
        ("[Content_Types].xml", "PartName"),
    ] {
        if !source.package.has(part) {
            continue;
        }
        let bytes = match out.get(part) {
            Some(Some(bytes)) => bytes.clone(),
            _ => source.package.read(part)?,
        };
        let (text, mark) = edit::utf8(bytes)?;
        let edits = splice::elements(&text)?
            .iter()
            .filter(|e| {
                e.attr(attr)
                    .is_some_and(|v| xml::resolve(owner, &v).eq_ignore_ascii_case(path))
            })
            .map(|e| (e.span(), String::new()))
            .collect();
        out.insert(
            part.to_owned(),
            Some(edit::done(splice::apply(&text, edits), mark)),
        );
    }
    Ok(())
}

fn pivots(source: &mut Source, ctx: &Ctx, out: &mut Out) -> Result<()> {
    let paths = source.package.parts("pivotcachedefinition");
    for path in paths {
        rewrite(source, out, &path, |text| {
            let mut part = Part::new(text)?;
            for i in 1..part.elements.len() {
                if part.local(i) != "worksheetSource" {
                    continue;
                }
                let e = part.elements[i];
                let refuse = "That changes the source of a pivot table, which Helix can't update.";
                let table = e.attr("name").and_then(|n| ctx.book.table(&n));
                if let Some(table) = table {
                    let columns = ctx.plan.get(&table.sheet);
                    ensure!(
                        columns.is_none_or(|m| !m.cols.touches(table.area.c1, table.area.c2)),
                        refuse
                    );
                    continue;
                }
                let sheet = e.attr("sheet").and_then(|s| ctx.book.sheet_index(&s));
                let Some(moves) = sheet.and_then(|s| ctx.plan.get(&s)) else {
                    continue;
                };
                let Some(area) = e.attr("ref").as_deref().and_then(Rect::parse) else {
                    continue;
                };
                ensure!(
                    !moves.cols.touches(area.c1, area.c2)
                        && moves.rows.point(area.r1, ROWS).is_some(),
                    refuse
                );
                let new = moves.rect(area).context(refuse)?;
                part.set(i, &[("ref", Some(new.name()))]);
            }
            Ok(part.finish())
        })?;
    }
    Ok(())
}

/// Rewrites the package, then calculates what the move may have changed.
pub fn apply(bytes: &[u8], list: &[Structural]) -> Result<Vec<u8>> {
    let (book, mut source) = book::open(bytes)?;
    let plan = plan(&book, list)?;
    let tables = table_moves(&book, &plan)?;
    let mut ctx = Ctx {
        book: &book,
        plan,
        tables,
        names: HashSet::new(),
    };
    // Names can be built from names, so look until nothing more is found.
    for _ in 0..8 {
        let before = ctx.names.len();
        for name in &book.names {
            if ctx
                .formula(&name.formula, name.sheet, None)
                .is_ok_and(|a| a.affected)
            {
                ctx.names.insert(name.name.to_lowercase());
            }
        }
        if ctx.names.len() == before {
            break;
        }
    }
    let mut out = Out::new();
    let mut affected = HashSet::new();
    let mut headers = BTreeMap::new();
    for (index, sheet) in book.sheets.iter().enumerate() {
        let path = sheet.part.clone();
        let links = book::rels(&mut source.package, &path)?;
        let linked = |kind: &'static str| links.iter().filter(move |l| l.1 == kind);
        let moves = ctx.plan.get(&index);
        for link in linked("drawing") {
            rewrite(&mut source, &mut out, &link.2, |text| {
                drawing(text, &ctx, Some(index), moves)
            })?;
        }
        if sheet.part.contains("chartsheets/") {
            continue;
        }
        rewrite(&mut source, &mut out, &path, |text| {
            worksheet(text, &ctx, index, &mut affected)
        })?;
        for link in linked("ctrlProp") {
            rewrite(&mut source, &mut out, &link.2, |text| {
                control(text, &ctx, index)
            })?;
        }
        // Comment boxes move first, then whatever controls point at.
        for link in linked("vmlDrawing") {
            rewrite(&mut source, &mut out, &link.2, |text| {
                let moved = moves.and_then(|m| vml(text, m));
                let linked = vml_links(moved.as_deref().unwrap_or(text), &ctx, index)?;
                Ok(linked.or(moved))
            })?;
        }
        let Some(moves) = moves else {
            continue;
        };
        for link in linked("table") {
            let text = source.package.read(&link.2)?;
            let root = xml::parse(&text)?;
            let Some(name) = root.attr("displayName").or_else(|| root.attr("name")) else {
                continue;
            };
            rewrite(&mut source, &mut out, &link.2, |text| {
                table_part(text, &ctx, name, index)
            })?;
        }
        for (kind, element) in [
            ("comments", "comment"),
            ("threadedComment", "threadedComment"),
        ] {
            for link in linked(kind) {
                let mut empty = false;
                rewrite(&mut source, &mut out, &link.2, |text| {
                    let (new, all) = notes(text, moves, element)?;
                    empty = all;
                    Ok(new)
                })?;
                if empty {
                    drop_part(&mut source, &mut out, &path, &link.2)?;
                }
            }
        }
        for link in linked("pivotTable") {
            rewrite(&mut source, &mut out, &link.2, |text| {
                let mut part = Part::new(text)?;
                for i in 1..part.elements.len() {
                    if part.local(i) != "location" {
                        continue;
                    }
                    let Some(area) = part.elements[i]
                        .attr("ref")
                        .as_deref()
                        .and_then(Rect::parse)
                    else {
                        continue;
                    };
                    let new = moves.rect(area).filter(|_| !moves.touches(area));
                    let new = new.context("That cuts through a pivot table.")?;
                    part.set(i, &[("ref", Some(new.name()))]);
                }
                Ok(part.finish())
            })?;
        }
        for table in book
            .tables
            .iter()
            .filter(|t| t.sheet == index && t.header > 0)
        {
            let Some(moved) = ctx.tables.get(&table.name.to_lowercase()) else {
                continue;
            };
            for (i, (name, was)) in moved.columns.iter().enumerate() {
                if was.is_none() {
                    let key = (index, moved.area.r1, moved.area.c1 + i as u32);
                    headers.insert(key, Input::Literal(name.clone()));
                }
            }
        }
    }
    for path in source.package.parts("xl/charts/chart") {
        rewrite(&mut source, &mut out, &path, |text| chart(text, &ctx))?;
    }
    pivots(&mut source, &ctx, &mut out)?;
    let workbook = source.workbook.clone();
    rewrite(&mut source, &mut out, &workbook, |text| {
        let mut part = Part::new(text)?;
        for i in 1..part.elements.len() {
            if part.local(i) != "definedName" {
                continue;
            }
            let home = part.elements[i]
                .attr("localSheetId")
                .and_then(|v| v.parse().ok());
            let old = part.content(i)?;
            let new = ctx.formula(&old, home, None)?.text;
            if new != old {
                part.set_content(i, &new);
            }
        }
        Ok(part.finish())
    })?;
    let bytes = match out.get(&workbook) {
        Some(Some(bytes)) => bytes.clone(),
        _ => source.package.read(&workbook)?,
    };
    let (text, mark) = edit::utf8(bytes)?;
    out.insert(
        workbook.clone(),
        Some(edit::done(edit::full_calc(&text)?, mark)),
    );
    // The order of calculation is Excel's to rebuild.
    if let Some(chain) = source.calc_chain.clone() {
        drop_part(&mut source, &mut out, &workbook, &chain)?;
    }
    let moved = source.package.rewrite(&out)?;
    edit::settle(&moved, headers, &affected)
}
