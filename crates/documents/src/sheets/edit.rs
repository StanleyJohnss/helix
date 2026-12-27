//! Writes cells into an xlsx package, changing only the parts that must change.
use super::{
    book::{self, Book, Cell, Formula, Keep, Rect, Source, Val, cell_name, parse_cell},
    changes::{self, Input},
    eval::Key,
    formula, recalc, splice, xml,
};
use crate::Change;
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::Range,
};

/// What happens to one `<c>`.
enum Write {
    /// Replace the cell with what the book now holds.
    Cell,
    /// Keep `<f>` and store the new result.
    Result,
}

const MARK: &str = "\u{feff}";

pub fn utf8(bytes: Vec<u8>) -> Result<(String, bool)> {
    let text = String::from_utf8(bytes).context("Helix can only edit UTF-8 workbooks.")?;
    Ok(match text.strip_prefix(MARK) {
        Some(rest) => (rest.to_owned(), true),
        None => (text, false),
    })
}

pub fn done(text: String, mark: bool) -> Vec<u8> {
    if mark {
        format!("{MARK}{text}").into_bytes()
    } else {
        text.into_bytes()
    }
}

fn check(book: &Book, targets: &BTreeMap<Key, Input>) -> Result<()> {
    for (&(s, r, c), value) in targets {
        let sheet = &book.sheets[s];
        let place = || super::model::place(&sheet.name, Rect::one(r, c));
        ensure!(
            !sheet.part.contains("chartsheets/"),
            "{} is a chart sheet and has no cells.",
            sheet.name
        );
        if *value == Input::Clear {
            continue;
        }
        if let Some(merge) = sheet.merges.iter().find(|m| m.contains(r, c)) {
            ensure!(
                (merge.r1, merge.c1) == (r, c),
                "{} is part of the merged area {}. Write to {} instead.",
                place(),
                merge.name(),
                cell_name(merge.r1, merge.c1)
            );
        }
    }
    for (s, sheet) in book.sheets.iter().enumerate() {
        for area in sheet.arrays.iter().filter(|a| a.size() > 1) {
            let touched = targets
                .range((s, area.r1, area.c1)..=(s, area.r2, area.c2))
                .filter(|(k, _)| area.contains(k.1, k.2))
                .count() as u64;
            ensure!(
                touched == 0 || touched == area.size(),
                "{} is one array formula. Change all of it at once.",
                super::model::place(&sheet.name, *area)
            );
        }
    }
    Ok(())
}

fn contents(book: &Book, key: Key, value: &Input, style: u32) -> Result<Cell> {
    let xf = book.styles.xf(style);
    let mut cell = Cell {
        style,
        ..Cell::default()
    };
    cell.val = match value {
        Input::Clear => Val::Empty,
        Input::Literal(s) => Val::Str(s.as_str().into()),
        Input::Typed(s) => changes::coerce(s, xf.date, xf.percent, book.date1904),
        Input::Number(n) => Val::Num(*n),
        Input::Whole(s) => Val::Num(s.parse().context("That number is too large.")?),
        Input::Bool(b) => Val::Bool(*b),
        Input::Formula(f) => {
            let name = &book.sheets[key.0].name;
            let place = super::model::place(name, Rect::one(key.1, key.2));
            let table = book.table_at(key.0, key.1, key.2).map(|t| t.name.as_str());
            let formula = changes::stored_formula(f, table);
            cell.formula = Some(formula.with_context(|| format!("In {place}"))?);
            cell.stale = true;
            Val::Empty
        }
    };
    Ok(cell)
}

/// Puts the targets into the book. Returns formula cells outside the targets
/// whose stored formula has to be written out.
fn apply(book: &mut Book, targets: &BTreeMap<Key, Input>) -> Result<HashSet<Key>> {
    // Followers of a shared formula need their own text once its master goes.
    let mut orphaned: Vec<HashSet<u32>> = vec![HashSet::new(); book.sheets.len()];
    for &(s, r, c) in targets.keys() {
        let sheet = &book.sheets[s];
        if let Some(Formula::Shared(si)) = sheet.cells.get(&(r, c)).and_then(|c| c.formula.as_ref())
            && sheet
                .shared
                .get(si)
                .is_some_and(|m| (m.row, m.col) == (r, c))
        {
            orphaned[s].insert(*si);
        }
    }
    let mut own = HashSet::new();
    for (s, groups) in orphaned.iter().enumerate() {
        if groups.is_empty() {
            continue;
        }
        let sheet = &mut book.sheets[s];
        let texts: Vec<((u32, u32), String)> = sheet
            .cells
            .iter()
            .filter(|&(&(r, c), cell)| {
                matches!(&cell.formula, Some(Formula::Shared(si)) if groups.contains(si))
                    && !targets.contains_key(&(s, r, c))
            })
            .filter_map(|(&at, cell)| Some((at, sheet.text_formula(at.0, at.1, cell)?)))
            .collect();
        for (at, text) in texts {
            if let Some(cell) = sheet.cells.get_mut(&at) {
                cell.formula = Some(Formula::Own(text.into()));
                own.insert((s, at.0, at.1));
            }
        }
    }
    for (&key, value) in targets {
        let (s, r, c) = key;
        let style = book.sheets[s]
            .cells
            .get(&(r, c))
            .map_or_else(|| book.sheets[s].inherited_style(r, c), |cell| cell.style);
        let cell = contents(book, key, value, style)?;
        // A new header renames the column for formulas calculated below.
        if let Val::Str(name) = &cell.val {
            for table in book
                .tables
                .iter_mut()
                .filter(|t| t.sheet == s && t.header > 0 && t.area.r1 == r && t.area.contains(r, c))
            {
                table.columns[(c - table.area.c1) as usize] = name.to_string();
            }
        }
        let sheet = &mut book.sheets[s];
        sheet.arrays.retain(|a| !(a.r1 == r && a.c1 == c));
        sheet.rows = sheet.rows.max(r);
        sheet.cols = sheet.cols.max(c);
        sheet.cells.insert((r, c), cell);
    }
    Ok(own)
}

fn value_xml(prefix: &str, val: &Val) -> (Option<&'static str>, String) {
    let v = |text: String| format!("<{prefix}v>{text}</{prefix}v>");
    match val {
        Val::Empty => (None, String::new()),
        Val::Num(n) => {
            let text = if n.abs() >= 1e21 || (*n != 0.0 && n.abs() < 1e-7) {
                format!("{n:E}")
            } else {
                n.to_string()
            };
            (None, v(text))
        }
        Val::Str(s) => (Some("str"), v(xml::escape(&escape_office(s)))),
        Val::Bool(b) => (Some("b"), v(u8::from(*b).to_string())),
        Val::Err(e) => (Some("e"), v(xml::escape(e))),
    }
}

/// Protects text that looks like one of Office's `_xHHHH_` escapes.
pub fn escape_office(value: &str) -> String {
    if !value.contains("_x") {
        return value.to_owned();
    }
    let mut out = String::with_capacity(value.len());
    for (i, c) in value.char_indices() {
        let rest = &value.as_bytes()[i..];
        let escape = c == '_'
            && rest.len() >= 7
            && rest[1] == b'x'
            && rest[6] == b'_'
            && rest[2..6].iter().all(u8::is_ascii_hexdigit);
        if escape {
            out.push_str("_x005F_");
        } else {
            out.push(c);
        }
    }
    out
}

pub fn text_cell(prefix: &str, reference: &str, style: u32, text: &str) -> String {
    let style = if style > 0 {
        format!(" s=\"{style}\"")
    } else {
        String::new()
    };
    let text = xml::escape(&escape_office(text));
    format!(
        "<{prefix}c r=\"{reference}\"{style} t=\"inlineStr\"><{prefix}is><{prefix}t xml:space=\"preserve\">{text}</{prefix}t></{prefix}is></{prefix}c>"
    )
}

/// A whole cell, or nothing when there is nothing to keep.
pub fn cell_xml(prefix: &str, reference: &str, cell: &Cell) -> String {
    if cell.formula.is_none()
        && let Val::Str(s) = &cell.val
    {
        return text_cell(prefix, reference, cell.style, s);
    }
    let style = if cell.style > 0 {
        format!(" s=\"{}\"", cell.style)
    } else {
        String::new()
    };
    let formula = match &cell.formula {
        Some(Formula::Own(f)) => format!("<{prefix}f>{}</{prefix}f>", xml::escape(f)),
        _ => String::new(),
    };
    let (kind, value) = if cell.stale {
        (None, String::new())
    } else {
        value_xml(prefix, &cell.val)
    };
    let kind = kind.map_or_else(String::new, |k| format!(" t=\"{k}\""));
    if formula.is_empty() && value.is_empty() {
        if style.is_empty() {
            return String::new();
        }
        return format!("<{prefix}c r=\"{reference}\"{style}/>");
    }
    format!("<{prefix}c r=\"{reference}\"{style}{kind}>{formula}{value}</{prefix}c>")
}

struct Row<'a> {
    element: usize,
    number: u32,
    /// (column, element index)
    cells: Vec<(u32, usize)>,
    changes: Option<&'a BTreeMap<u32, Write>>,
}

fn sheet_xml(
    text: &str,
    book: &Book,
    index: usize,
    writes: &BTreeMap<u32, BTreeMap<u32, Write>>,
) -> Result<String> {
    let elements = splice::elements(text)?;
    let data = elements
        .iter()
        .position(|e| e.depth == 1 && e.local() == "sheetData")
        .context("A sheet has no cell data.")?;
    let prefix = elements[data].prefix();
    let sheet = &book.sheets[index];
    let mut rows: Vec<Row> = Vec::new();
    let (mut number, mut column) = (0u32, 0u32);
    for (i, element) in elements.iter().enumerate().skip(data + 1) {
        match (element.depth, element.local()) {
            (0 | 1, _) => break,
            (2, "row") => {
                let next = element.attr("r").and_then(|v| v.parse().ok());
                let next = next.unwrap_or(number.saturating_add(1));
                ensure!(next > number, "The sheet's rows are out of order.");
                number = next;
                column = 0;
                rows.push(Row {
                    element: i,
                    number,
                    cells: Vec::new(),
                    changes: writes.get(&number),
                });
            }
            (3, "c") => {
                column = element
                    .attr("r")
                    .and_then(|r| parse_cell(&r))
                    .map_or(column + 1, |c| c.1);
                if let Some(row) = rows.last_mut() {
                    row.cells.push((column, i));
                }
            }
            _ => {}
        }
    }
    let cell_of = |row: u32, col: u32| sheet.cells.get(&(row, col));
    let fresh = |row: u32, col: u32| match cell_of(row, col) {
        Some(cell) => {
            let xml = cell_xml(prefix, &cell_name(row, col), cell);
            // Without the cell, its place would take the row's or column's style.
            if xml.is_empty() && sheet.inherited_style(row, col) > 0 {
                return format!("<{prefix}c r=\"{}\" s=\"0\"/>", cell_name(row, col));
            }
            xml
        }
        None => String::new(),
    };
    // The stored form of one existing cell.
    let rewrite = |row: u32, col: u32, at: usize, write: Option<&Write>| -> String {
        let element = &elements[at];
        match write {
            Some(Write::Cell) => fresh(row, col),
            Some(Write::Result) => {
                let Some(cell) = cell_of(row, col) else {
                    return text[element.span()].to_owned();
                };
                let formula = elements[at + 1..]
                    .iter()
                    .take_while(|e| e.depth > element.depth)
                    .find(|e| e.depth == element.depth + 1 && e.local() == "f")
                    .map_or("", |f| &text[f.span()]);
                let (kind, value) = if cell.stale {
                    (None, String::new())
                } else {
                    value_xml(prefix, &cell.val)
                };
                let mut tag = element.edit();
                tag.set("r", Some(cell_name(row, col)));
                tag.set("t", kind.map(str::to_owned));
                if formula.is_empty() && value.is_empty() {
                    tag.write(true)
                } else {
                    format!("{}{formula}{value}</{}>", tag.write(false), tag.name)
                }
            }
            None => {
                let whole = &text[element.span()];
                // Implied positions would move when cells are inserted.
                if element.attr("r").is_some() {
                    whole.to_owned()
                } else {
                    let name = element.name();
                    let rest = &whole[1 + name.len()..];
                    format!("<{name} r=\"{}\"{rest}", cell_name(row, col))
                }
            }
        }
    };
    let new_row = |number: u32, changes: &BTreeMap<u32, Write>| {
        let cells: String = changes.keys().map(|&c| fresh(number, c)).collect();
        if cells.is_empty() {
            cells
        } else {
            format!("<{prefix}row r=\"{number}\">{cells}</{prefix}row>")
        }
    };
    let rebuild = |row: &Row| -> String {
        let element = &elements[row.element];
        let mut tag = element.edit();
        tag.set("r", Some(row.number.to_string()));
        let empty = BTreeMap::new();
        let changes = row.changes.unwrap_or(&empty);
        if row.changes.is_some() {
            // An optional hint that would no longer be true.
            tag.set("spans", None);
        }
        let mut cells = BTreeMap::new();
        for &(col, at) in &row.cells {
            cells.insert(col, rewrite(row.number, col, at, changes.get(&col)));
        }
        for &col in changes.keys() {
            cells.entry(col).or_insert_with(|| fresh(row.number, col));
        }
        let body: String = cells.into_values().collect();
        // Anything after the last cell, such as extensions.
        let tail = match row.cells.last() {
            Some(&(_, at)) => &text[elements[at].end..element.close],
            None if element.empty() => "",
            None => &text[element.body..element.close],
        };
        if body.is_empty() && tail.is_empty() {
            tag.write(true)
        } else {
            format!("{}{body}{tail}</{}>", tag.write(false), tag.name)
        }
    };
    let container = &elements[data];
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut pending = writes.iter().peekable();
    let mut appended = String::new();
    for row in &rows {
        let element = &elements[row.element];
        let mut before = String::new();
        while let Some((&number, changes)) = pending.next_if(|(n, _)| **n <= row.number) {
            if number < row.number {
                before.push_str(&new_row(number, changes));
            }
        }
        if !before.is_empty() {
            edits.push((element.start..element.start, before));
        }
        if row.changes.is_some() || element.attr("r").is_none() {
            edits.push((element.span(), rebuild(row)));
        }
    }
    for (&number, changes) in pending {
        appended.push_str(&new_row(number, changes));
    }
    if !appended.is_empty() {
        if container.empty() {
            let mut tag = container.edit();
            tag.set("spans", None);
            let whole = format!("{}{appended}</{}>", tag.write(false), tag.name);
            edits.push((container.span(), whole));
        } else {
            edits.push((container.close..container.close, appended));
        }
    }
    if let Some(dimension) = elements
        .iter()
        .find(|e| e.depth == 1 && e.local() == "dimension")
    {
        let old = dimension.attr("ref").as_deref().and_then(Rect::parse);
        let mut new = old.unwrap_or(Rect::one(1, 1));
        for (&r, cols) in writes {
            for &c in cols.keys() {
                new.r1 = new.r1.min(r);
                new.c1 = new.c1.min(c);
                new.r2 = new.r2.max(r);
                new.c2 = new.c2.max(c);
            }
        }
        if Some(new) != old {
            let mut tag = dimension.edit();
            tag.set("ref", Some(new.name()));
            edits.push((dimension.span(), tag.write(true)));
        }
    }
    Ok(splice::apply(text, edits))
}

/// Table headers must match the names of their columns.
fn rename_columns(
    book: &Book,
    source: &mut Source,
    targets: &BTreeMap<Key, Input>,
    out: &mut BTreeMap<String, Option<Vec<u8>>>,
) -> Result<()> {
    for (s, sheet) in book.sheets.iter().enumerate() {
        for path in &sheet.tables {
            if !source.package.has(path) || !targets.keys().any(|k| k.0 == s) {
                continue;
            }
            let (text, mark) = utf8(source.package.read(path)?)?;
            let elements = splice::elements(&text)?;
            let Some(table) = elements.first() else {
                continue;
            };
            let Some(area) = table.attr("ref").as_deref().and_then(Rect::parse) else {
                continue;
            };
            if table.attr("headerRowCount").as_deref() == Some("0") {
                continue;
            }
            let columns: Vec<_> = elements
                .iter()
                .filter(|e| e.local() == "tableColumn")
                .collect();
            let mut names: Vec<String> = columns
                .iter()
                .map(|e| e.attr("name").unwrap_or_default())
                .collect();
            let mut edits = Vec::new();
            for (i, column) in columns.iter().enumerate() {
                let key = (s, area.r1, area.c1 + i as u32);
                let Some(input) = targets.get(&key) else {
                    continue;
                };
                let name = match input {
                    Input::Formula(_) | Input::Clear => bail!(
                        "{} is a table header, so it needs a plain name.",
                        super::model::place(&sheet.name, Rect::one(key.1, key.2))
                    ),
                    other => changes::as_text(other),
                };
                let old = names[i].clone();
                if name == old {
                    continue;
                }
                ensure!(
                    !names
                        .iter()
                        .any(|n| n.to_lowercase() == name.to_lowercase() && *n != old),
                    "The table already has a column named {name:?}."
                );
                let used = book.sheets.iter().any(|sheet| {
                    let needle = format!("[{}]", formula::escape_column(&old)).to_lowercase();
                    let own = sheet.cells.values().filter_map(|c| match &c.formula {
                        Some(Formula::Own(f) | Formula::Array(f, _)) => Some(f),
                        _ => None,
                    });
                    own.chain(sheet.shared.values().map(|m| &m.text))
                        .any(|f| f.to_lowercase().contains(&needle))
                });
                ensure!(
                    !used,
                    "Formulas refer to the table column {old:?}, so Helix won't rename it."
                );
                ensure!(
                    matches!(
                        sheet.cells.get(&(key.1, key.2)).map(|c| &c.val),
                        Some(Val::Str(_))
                    ),
                    "A table header has to be text."
                );
                names[i] = name.clone();
                let mut tag = column.edit();
                tag.set("name", Some(escape_office(&name)));
                edits.push((column.start..column.body, tag.write(column.empty())));
            }
            if !edits.is_empty() {
                out.insert(path.clone(), Some(done(splice::apply(&text, edits), mark)));
            }
        }
    }
    Ok(())
}

/// Forgets cells that no longer hold a formula. Entries inherit the sheet of
/// the one before them, so every kept entry is checked against what is written.
fn calc_chain(
    source: &mut Source,
    removed: &HashSet<(u32, u32, u32)>,
    out: &mut BTreeMap<String, Option<Vec<u8>>>,
) -> Result<()> {
    let Some(path) = source.calc_chain.clone() else {
        return Ok(());
    };
    if removed.is_empty() {
        return Ok(());
    }
    let (text, mark) = utf8(source.package.read(&path)?)?;
    let elements = splice::elements(&text)?;
    let (mut read, mut written, mut kept) = (0u32, 0u32, 0usize);
    let mut edits = Vec::new();
    for entry in elements.iter().filter(|e| e.depth == 1 && e.local() == "c") {
        let own = entry.attr("i").and_then(|v| v.parse().ok());
        read = own.unwrap_or(read);
        let cell = entry.attr("r").and_then(|r| parse_cell(&r));
        if cell.is_some_and(|(r, c)| removed.contains(&(read, r, c))) {
            edits.push((entry.span(), String::new()));
            continue;
        }
        kept += 1;
        if read != written && own.is_none() {
            let mut tag = entry.edit();
            tag.set("i", Some(read.to_string()));
            edits.push((entry.span(), tag.write(true)));
        }
        written = read;
    }
    if edits.is_empty() {
        return Ok(());
    }
    if kept > 0 {
        out.insert(path, Some(done(splice::apply(&text, edits), mark)));
        return Ok(());
    }
    // An empty chain is not valid, so the part goes.
    out.insert(path.clone(), None);
    for (part, attr, matches) in [
        (xml::rels_of(&source.workbook), "Type", "/calcChain"),
        ("[Content_Types].xml".to_owned(), "PartName", path.as_str()),
    ] {
        if !source.package.has(&part) {
            continue;
        }
        let (text, mark) = utf8(source.package.read(&part)?)?;
        let edits = splice::elements(&text)?
            .iter()
            .filter(|e| e.attr(attr).is_some_and(|v| v.ends_with(matches)))
            .map(|e| (e.span(), String::new()))
            .collect();
        out.insert(part, Some(done(splice::apply(&text, edits), mark)));
    }
    Ok(())
}

/// Asks Excel to recalculate everything when it opens the file.
pub fn full_calc(text: &str) -> Result<String> {
    let elements = splice::elements(text)?;
    let root = elements.first().context("The workbook is empty.")?;
    let top = || elements.iter().filter(|e| e.depth == 1);
    let edit = if let Some(pr) = top().find(|e| e.local() == "calcPr") {
        let mut tag = pr.edit();
        tag.set("fullCalcOnLoad", Some("1".into()));
        (pr.start..pr.body, tag.write(pr.empty()))
    } else {
        // The schema puts calcPr right after these.
        let after = top()
            .filter(|e| {
                matches!(
                    e.local(),
                    "sheets" | "functionGroups" | "externalReferences" | "definedNames"
                )
            })
            .map(|e| e.end)
            .max()
            .context("The workbook lists no sheets.")?;
        let new = format!("<{}calcPr fullCalcOnLoad=\"1\"/>", root.prefix());
        (after..after, new)
    };
    Ok(splice::apply(text, vec![edit]))
}

fn load(bytes: &[u8]) -> Result<(Book, Source<'_>)> {
    let (mut book, mut source) = book::open(bytes)?;
    for i in 0..book.sheets.len() {
        book::scan(&mut book, &mut source, i, &Keep::All)?;
    }
    Ok((book, source))
}

pub fn edit(bytes: &[u8], list: &[Change]) -> Result<Vec<u8>> {
    let (book, source) = load(bytes)?;
    let targets = changes::targets(&book, list)?;
    write(bytes, book, source, targets, &HashSet::new())
}

/// Writes `targets` and calculates again what they and `affected` reach.
pub fn settle(
    bytes: &[u8],
    targets: BTreeMap<Key, Input>,
    affected: &HashSet<Key>,
) -> Result<Vec<u8>> {
    let (book, source) = load(bytes)?;
    write(bytes, book, source, targets, affected)
}

fn write(
    bytes: &[u8],
    mut book: Book,
    mut source: Source,
    targets: BTreeMap<Key, Input>,
    affected: &HashSet<Key>,
) -> Result<Vec<u8>> {
    if targets.is_empty() && affected.is_empty() {
        return Ok(bytes.to_vec());
    }
    check(&book, &targets)?;
    // What the file stores now, to write only results that differ.
    let stored: HashMap<Key, (Val, bool)> = book
        .sheets
        .iter()
        .enumerate()
        .flat_map(|(s, sheet)| {
            sheet
                .cells
                .iter()
                .filter(|(_, c)| c.formula.is_some())
                .map(move |(&(r, c), cell)| ((s, r, c), (cell.val.clone(), cell.stale)))
        })
        .collect();
    let own = apply(&mut book, &targets)?;
    let changed: HashSet<Key> = targets.keys().chain(affected).copied().collect();
    let touched = recalc::run(&mut book, &changed);

    let mut writes: Vec<BTreeMap<u32, BTreeMap<u32, Write>>> =
        (0..book.sheets.len()).map(|_| BTreeMap::new()).collect();
    for key in touched {
        let now = book.sheets[key.0].cells.get(&(key.1, key.2));
        let same = now.is_some_and(|cell| {
            stored
                .get(&key)
                .is_some_and(|(val, stale)| *stale == cell.stale && *val == cell.val)
        });
        if !same {
            writes[key.0]
                .entry(key.1)
                .or_default()
                .insert(key.2, Write::Result);
        }
    }
    for &(s, r, c) in targets.keys().chain(&own) {
        writes[s].entry(r).or_default().insert(c, Write::Cell);
    }
    let removed: HashSet<(u32, u32, u32)> = targets
        .keys()
        .filter(|k| stored.contains_key(k) && !matches!(targets[*k], Input::Formula(_)))
        .map(|k| (book.sheets[k.0].id, k.1, k.2))
        .collect();

    let mut out = BTreeMap::new();
    for (i, sheet_writes) in writes.iter().enumerate() {
        if sheet_writes.is_empty() {
            continue;
        }
        let part = book.sheets[i].part.clone();
        let (text, mark) = utf8(source.package.read(&part)?)?;
        let text = sheet_xml(&text, &book, i, sheet_writes)?;
        out.insert(part, Some(done(text, mark)));
    }
    rename_columns(&book, &mut source, &targets, &mut out)?;
    calc_chain(&mut source, &removed, &mut out)?;
    let workbook = source.workbook.clone();
    let (text, mark) = utf8(source.package.read(&workbook)?)?;
    let updated = full_calc(&text)?;
    if updated != text {
        out.insert(workbook, Some(done(updated, mark)));
    }
    source.package.rewrite(&out)
}
