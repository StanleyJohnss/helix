//! Inserting and deleting whole rows and columns. Everything that names a cell
//! is moved along; what cannot be moved correctly is refused.
use super::{
    book::{self, Book, COLS, ROWS, Rect, Source},
    changes::Input,
    edit,
    splice::{self, Element},
    xml,
};
use crate::address::Place;
use crate::{Change, Location};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

mod drawing;
mod references;
mod tables;
mod worksheet;

use drawing::{chart, control, drawing, notes, vml, vml_links};
use tables::{table_moves, table_part};
use worksheet::worksheet;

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
