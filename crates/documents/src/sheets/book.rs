//! The workbook as read from an xlsx package. CSV files load into the same type.
use super::{format, styles, styles::Styles, xml, zip::Package};
use anyhow::{Context, Result, bail, ensure};
use quick_xml::{Reader, events::Event};
use std::{
    collections::{BTreeMap, HashMap},
    io::BufRead,
    rc::Rc,
};

pub const ROWS: u32 = 1_048_576;
pub const COLS: u32 = 16_384;
/// Cells kept in memory for one workbook.
const CELLS: usize = 6_000_000;
const STRINGS: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rect {
    pub r1: u32,
    pub c1: u32,
    pub r2: u32,
    pub c2: u32,
}

impl Rect {
    pub fn one(r: u32, c: u32) -> Self {
        Self::new((r, c), (r, c))
    }

    pub fn new(a: (u32, u32), b: (u32, u32)) -> Self {
        Self {
            r1: a.0.min(b.0),
            c1: a.1.min(b.1),
            r2: a.0.max(b.0),
            c2: a.1.max(b.1),
        }
    }

    pub fn contains(&self, r: u32, c: u32) -> bool {
        (self.r1..=self.r2).contains(&r) && (self.c1..=self.c2).contains(&c)
    }

    pub fn size(&self) -> u64 {
        u64::from(self.r2 - self.r1 + 1) * u64::from(self.c2 - self.c1 + 1)
    }

    /// `A1:B2`, or `A1` for one cell.
    pub fn name(&self) -> String {
        let mut out = cell_name(self.r1, self.c1);
        if (self.r1, self.c1) != (self.r2, self.c2) {
            out.push(':');
            out.push_str(&cell_name(self.r2, self.c2));
        }
        out
    }

    pub fn parse(value: &str) -> Option<Self> {
        let (a, b) = value.split_once(':').unwrap_or((value, value));
        Some(Self::new(parse_cell(a)?, parse_cell(b)?))
    }
}

pub fn cell_name(r: u32, c: u32) -> String {
    crate::address::name((r as usize, c as usize))
}

/// As `address::cell`, without allocating. Called for every cell of a sheet.
pub fn parse_cell(name: &str) -> Option<(u32, u32)> {
    let (mut row, mut col) = (0u32, 0u32);
    for b in name.trim().bytes() {
        match b {
            b'$' => {}
            b'A'..=b'Z' | b'a'..=b'z' if row == 0 => {
                col = col * 26 + u32::from(b.to_ascii_uppercase() - b'A') + 1;
                (col <= COLS).then_some(())?;
            }
            b'0'..=b'9' if col > 0 => {
                row = row * 10 + u32::from(b - b'0');
                (row <= ROWS).then_some(())?;
            }
            _ => return None,
        }
    }
    (row > 0).then_some((row, col))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Val {
    #[default]
    Empty,
    Num(f64),
    Str(Rc<str>),
    Bool(bool),
    Err(Rc<str>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Formula {
    /// Text without the leading `=`.
    Own(Rc<str>),
    /// A follower of the shared group with this index.
    Shared(u32),
    Array(Rc<str>, Rect),
    Table(Rect),
}

#[derive(Clone, Debug, Default)]
pub struct Cell {
    pub val: Val,
    pub formula: Option<Formula>,
    pub style: u32,
    /// A formula with no value that is known to be current.
    pub stale: bool,
    /// Exactly what a text file holds.
    pub raw: Option<Rc<str>>,
}

#[derive(Debug)]
pub struct Master {
    pub text: Rc<str>,
    pub row: u32,
    pub col: u32,
}

#[derive(Debug, Default)]
pub struct Sheet {
    pub name: String,
    /// `sheetId`, which calcChain refers to.
    pub id: u32,
    pub part: String,
    pub hidden: bool,
    pub cells: BTreeMap<(u32, u32), Cell>,
    /// Used range, also counting cells that were not kept.
    pub rows: u32,
    pub cols: u32,
    /// Points. Zero means hidden.
    pub widths: BTreeMap<u32, f64>,
    pub heights: BTreeMap<u32, f64>,
    pub merges: Vec<Rect>,
    pub arrays: Vec<Rect>,
    pub freeze: (u32, u32),
    pub shared: HashMap<u32, Master>,
    /// (first, last, style) of styled columns.
    pub col_styles: Vec<(u32, u32, u32)>,
    pub row_styles: BTreeMap<u32, u32>,
    pub drawing: Option<String>,
    pub tables: Vec<String>,
    pub default_width: Option<f64>,
    pub default_height: Option<f64>,
    /// Some formula has to be calculated before the sheet is current.
    pub unsettled: bool,
}

impl Sheet {
    pub fn text_formula(&self, row: u32, col: u32, cell: &Cell) -> Option<String> {
        match cell.formula.as_ref()? {
            Formula::Own(f) | Formula::Array(f, _) => Some(f.to_string()),
            Formula::Shared(si) => {
                let m = self.shared.get(si)?;
                Some(super::formula::shift(
                    &m.text,
                    i64::from(row) - i64::from(m.row),
                    i64::from(col) - i64::from(m.col),
                ))
            }
            Formula::Table(_) => Some("TABLE()".into()),
        }
    }

    /// The style a cell that does not exist yet would take.
    pub fn inherited_style(&self, row: u32, col: u32) -> u32 {
        self.row_styles.get(&row).copied().unwrap_or_else(|| {
            self.col_styles
                .iter()
                .find(|(a, b, _)| (*a..=*b).contains(&col))
                .map_or(0, |s| s.2)
        })
    }
}

#[derive(Debug)]
pub struct Name {
    pub name: String,
    pub sheet: Option<usize>,
    pub formula: String,
}

pub struct Table {
    /// The name formulas use.
    pub name: String,
    pub sheet: usize,
    pub area: Rect,
    pub header: u32,
    pub totals: u32,
    pub columns: Vec<String>,
}

#[derive(Default)]
pub struct Book {
    pub sheets: Vec<Sheet>,
    pub styles: Styles,
    pub date1904: bool,
    pub tables: Vec<Table>,
    pub names: Vec<Name>,
    pub csv: bool,
}

impl Book {
    pub fn table(&self, name: &str) -> Option<&Table> {
        let name = name.to_lowercase();
        self.tables.iter().find(|t| t.name.to_lowercase() == name)
    }

    pub fn table_at(&self, sheet: usize, row: u32, col: u32) -> Option<&Table> {
        self.tables
            .iter()
            .find(|t| t.sheet == sheet && t.area.contains(row, col))
    }

    pub fn sheet_index(&self, name: &str) -> Option<usize> {
        let lower = name.to_lowercase();
        self.sheets
            .iter()
            .position(|s| s.name.to_lowercase() == lower)
    }

    /// The sheet a location names. An empty name is the first visible sheet.
    pub fn sheet_named(&self, name: &str) -> Result<usize> {
        if name.is_empty() {
            let visible = self.sheets.iter().position(|s| !s.hidden);
            return visible
                .or((!self.sheets.is_empty()).then_some(0))
                .context("The workbook has no sheets.");
        }
        self.sheet_index(name).with_context(|| {
            let names: Vec<&str> = self.sheets.iter().map(|s| s.name.as_str()).collect();
            format!("There is no sheet {name:?}. Sheets: {}.", names.join(", "))
        })
    }

    /// The text a cell shows.
    pub fn display(&self, cell: &Cell) -> String {
        if cell.stale {
            return String::new();
        }
        if let Some(raw) = &cell.raw {
            return raw.to_string();
        }
        let code = &self.styles.xf(cell.style).code;
        match &cell.val {
            Val::Empty => String::new(),
            Val::Num(n) => format::number(*n, code, self.date1904),
            Val::Str(s) => format::text(s, code),
            Val::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
            Val::Err(e) => e.to_string(),
        }
    }
}

/// Which cells of a sheet to hold on to.
#[derive(Clone)]
pub enum Keep {
    All,
    /// These rows. Reading stops after the last one.
    Rows(u32, u32),
    /// Rows up to this one, while still reading the whole sheet for its shape.
    Head(u32),
    Rects(Vec<Rect>),
    /// Both of these.
    With(Box<Keep>, Vec<Rect>),
}

impl Keep {
    fn wants(&self, r: u32, c: u32) -> bool {
        match self {
            Keep::All => true,
            Keep::Rows(a, b) => (*a..=*b).contains(&r),
            Keep::Head(n) => r <= *n,
            Keep::Rects(rects) => rects.iter().any(|x| x.contains(r, c)),
            Keep::With(keep, rects) => keep.wants(r, c) || rects.iter().any(|x| x.contains(r, c)),
        }
    }
}

pub struct Source<'a> {
    pub package: Package<'a>,
    pub workbook: String,
    pub strings: Vec<Rc<str>>,
    pub calc_chain: Option<String>,
}

pub fn rels(package: &mut Package, part: &str) -> Result<Vec<(String, String, String)>> {
    let name = xml::rels_of(part);
    if !package.has(&name) {
        return Ok(Vec::new());
    }
    Ok(xml::parse(&package.read(&name)?)?
        .all("Relationship")
        .filter(|r| r.attr("TargetMode") != Some("External"))
        .filter_map(|r| {
            Some((
                r.attr("Id")?.to_owned(),
                r.attr("Type")?.rsplit('/').next()?.to_owned(),
                xml::resolve(part, r.attr("Target")?),
            ))
        })
        .collect())
}

/// Workbook structure with empty sheets.
pub fn open(bytes: &[u8]) -> Result<(Book, Source<'_>)> {
    let mut package = Package::open(bytes)?;
    let workbook = rels(&mut package, "")?
        .into_iter()
        .find(|r| r.1 == "officeDocument")
        .map_or_else(|| "xl/workbook.xml".into(), |r| r.2);
    ensure!(
        package.has(&workbook) && !workbook.ends_with(".bin"),
        "This is not an xlsx workbook."
    );
    let root = xml::parse(&package.read(&workbook)?)?;
    let links = rels(&mut package, &workbook)?;
    let linked = |kind: &str| links.iter().find(|r| r.1 == kind).map(|r| r.2.clone());
    let part = |package: &mut Package, kind: &str| -> Result<Option<xml::Node>> {
        match linked(kind).filter(|p| package.has(p)) {
            Some(path) => Ok(Some(xml::parse(&package.read(&path)?)?)),
            None => Ok(None),
        }
    };
    let theme = part(&mut package, "theme")?;
    let styles = part(&mut package, "styles")?
        .map(|s| styles::parse(&s, theme.as_ref()))
        .unwrap_or_default();
    let mut book = Book {
        styles,
        date1904: root
            .child("workbookPr")
            .and_then(|p| p.attr("date1904"))
            .is_some_and(|v| matches!(v, "1" | "true" | "on")),
        ..Book::default()
    };
    for sheet in root
        .child("sheets")
        .into_iter()
        .flat_map(|s| s.all("sheet"))
    {
        let rel = sheet.rel().context("A sheet has no relationship.")?;
        let target = links.iter().find(|r| r.0 == rel);
        let target = target.context("A sheet is missing from the workbook.")?;
        book.sheets.push(Sheet {
            name: sheet.attr("name").unwrap_or_default().to_owned(),
            id: sheet
                .attr("sheetId")
                .and_then(|v| v.parse().ok())
                .unwrap_or_default(),
            part: target.2.clone(),
            hidden: matches!(sheet.attr("state"), Some("hidden" | "veryHidden")),
            ..Sheet::default()
        });
    }
    ensure!(
        !book.sheets.is_empty() && book.sheets.len() <= 1024,
        "The workbook has no readable sheets."
    );
    if let Some(names) = root.child("definedNames") {
        book.names = names
            .all("definedName")
            .take(20_000)
            .filter_map(|n| {
                Some(Name {
                    name: n.attr("name")?.to_owned(),
                    sheet: n.attr("localSheetId").and_then(|v| v.parse().ok()),
                    formula: n.text.clone(),
                })
            })
            .collect();
    }
    for index in 0..book.sheets.len() {
        let links = rels(&mut package, &book.sheets[index].part)?;
        for link in links.iter().filter(|r| r.1 == "table") {
            if book.tables.len() < 10_000 && package.has(&link.2) {
                let root = xml::parse(&package.read(&link.2)?)?;
                book.tables.extend(table(&root, index));
            }
        }
    }
    let strings = match linked("sharedStrings").filter(|p| package.has(p)) {
        Some(path) => shared_strings(package.stream(&path)?)?,
        None => Vec::new(),
    };
    let calc_chain = linked("calcChain").filter(|p| package.has(p));
    Ok((
        book,
        Source {
            package,
            workbook,
            strings,
            calc_chain,
        },
    ))
}

fn table(root: &xml::Node, sheet: usize) -> Option<Table> {
    let rows = |name: &str, or: u32| root.attr(name).map_or(Some(or), |v| v.parse().ok());
    let area = Rect::parse(root.attr("ref")?)?;
    let (header, totals) = (rows("headerRowCount", 1)?, rows("totalsRowCount", 0)?);
    let columns: Vec<String> = root
        .child("tableColumns")?
        .all("tableColumn")
        .map(|c| unescape_office(c.attr("name").unwrap_or_default().to_owned()))
        .collect();
    let fits = header.saturating_add(totals) <= area.r2 - area.r1 + 1
        && columns.len() as u64 == u64::from(area.c2 - area.c1 + 1);
    fits.then_some(Table {
        name: root
            .attr("displayName")
            .or_else(|| root.attr("name"))?
            .to_owned(),
        sheet,
        area,
        header,
        totals,
        columns,
    })
}

/// Undoes the `_xHHHH_` escapes Office uses for control characters.
pub fn unescape_office(value: String) -> String {
    if !value.contains("_x") {
        return value;
    }
    let mut out = String::with_capacity(value.len());
    let mut rest = value.as_str();
    while let Some(at) = rest.find("_x") {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let code = rest
            .get(2..6)
            .filter(|_| rest.as_bytes().get(6) == Some(&b'_'))
            .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|h| u32::from_str_radix(h, 16).ok())
            .and_then(char::from_u32);
        match code {
            Some(c) => {
                out.push(c);
                rest = &rest[7..];
            }
            None => {
                out.push('_');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

fn shared_strings(source: impl BufRead) -> Result<Vec<Rc<str>>> {
    let mut reader = Reader::from_reader(source);
    let (mut out, mut buffer, mut total) = (Vec::new(), Vec::new(), 0);
    let mut item = String::new();
    // `t` holds text, `rPh` holds reading aids that are not part of it.
    let (mut in_text, mut phonetic) = (false, false);
    loop {
        let event = reader.read_event_into(&mut buffer)?;
        match &event {
            Event::Start(e) => match xml::local(e.name().as_ref()) {
                b"t" => in_text = !phonetic,
                b"rPh" => phonetic = true,
                b"si" => item.clear(),
                _ => {}
            },
            Event::Empty(e) if xml::local(e.name().as_ref()) == b"si" => out.push("".into()),
            Event::End(e) => match xml::local(e.name().as_ref()) {
                b"t" => in_text = false,
                b"rPh" => phonetic = false,
                b"si" => {
                    total += item.len();
                    ensure!(
                        total <= STRINGS && out.len() < CELLS,
                        "The workbook has too much text."
                    );
                    out.push(unescape_office(std::mem::take(&mut item)).into());
                }
                _ => {}
            },
            Event::Eof => return Ok(out),
            other if in_text => xml::text(other, &mut item),
            _ => {}
        }
        buffer.clear();
    }
}

/// Column width in characters to points, through pixels as Excel does.
pub fn width_points(chars: f64) -> f64 {
    ((chars.clamp(0.0, 255.0) * 256.0 + 18.0) / 256.0 * 7.0).floor() * 0.75
}

/// The parts of one `<c>`. Reused from cell to cell to avoid allocating.
#[derive(Default)]
struct Raw {
    kind: String,
    value: String,
    inline: String,
    formula: String,
    has_value: bool,
    has_inline: bool,
    has_formula: bool,
    f_type: String,
    f_ref: Option<String>,
    si: Option<u32>,
}

impl Raw {
    fn clear(&mut self) {
        for text in [
            &mut self.kind,
            &mut self.value,
            &mut self.inline,
            &mut self.formula,
            &mut self.f_type,
        ] {
            text.clear();
        }
        (self.has_value, self.has_inline, self.has_formula) = (false, false, false);
        (self.f_ref, self.si) = (None, None);
    }
}

fn read_cell(reader: &mut Reader<impl BufRead>, buffer: &mut Vec<u8>, raw: &mut Raw) -> Result<()> {
    // 1 value, 2 formula, 3 inline string text.
    let (mut target, mut inline, mut phonetic) = (0, false, false);
    loop {
        buffer.clear();
        let event = reader.read_event_into(buffer)?;
        match &event {
            Event::Start(e) | Event::Empty(e) => {
                let start = matches!(event, Event::Start(_));
                match xml::local(e.name().as_ref()) {
                    b"v" => {
                        raw.has_value = true;
                        target = u8::from(start);
                    }
                    b"f" => {
                        raw.has_formula = true;
                        for (key, value) in xml::attrs(e) {
                            match key.as_str() {
                                "t" => raw.f_type = value,
                                "ref" => raw.f_ref = Some(value),
                                "si" => raw.si = value.parse().ok(),
                                _ => {}
                            }
                        }
                        target = if start { 2 } else { 0 };
                    }
                    b"is" => {
                        inline = start;
                        raw.has_inline = true;
                    }
                    b"rPh" => phonetic = start,
                    b"t" if inline && !phonetic && start => target = 3,
                    _ => {}
                }
            }
            Event::End(e) => match xml::local(e.name().as_ref()) {
                b"c" => return Ok(()),
                b"v" | b"f" | b"t" => target = 0,
                b"rPh" => phonetic = false,
                b"is" => inline = false,
                _ => {}
            },
            Event::Eof => bail!("A sheet is cut off."),
            other => {
                let out = match target {
                    1 => Some(&mut raw.value),
                    2 => Some(&mut raw.formula),
                    3 => Some(&mut raw.inline),
                    _ => None,
                };
                if let Some(out) = out {
                    xml::text(other, out);
                    ensure!(out.len() <= 1 << 20, "A cell is too long.");
                }
            }
        }
    }
}

fn iso_serial(value: &str, date1904: bool) -> Option<f64> {
    use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
    let value = value.trim_end_matches('Z');
    let of_day = |t: NaiveTime| f64::from(t.num_seconds_from_midnight()) / 86_400.0;
    let of_date =
        |d: NaiveDate| format::serial(d.year().into(), d.month().into(), d.day().into(), date1904);
    if let Ok(moment) = NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f"))
        .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M"))
        .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M"))
    {
        return Some(of_date(moment.date())? + of_day(moment.time()));
    }
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .ok()
        .and_then(of_date)
}

/// A date, date and time, or time written the ISO way.
pub fn parse_date(value: &str, date1904: bool) -> Option<f64> {
    use chrono::{NaiveTime, Timelike};
    iso_serial(value, date1904).or_else(|| {
        let time = NaiveTime::parse_from_str(value, "%H:%M:%S")
            .or_else(|_| NaiveTime::parse_from_str(value, "%H:%M"))
            .ok()?;
        Some(f64::from(time.num_seconds_from_midnight()) / 86_400.0)
    })
}

pub const ERRORS: [&str; 10] = [
    "#NULL!",
    "#DIV/0!",
    "#VALUE!",
    "#REF!",
    "#NAME?",
    "#NUM!",
    "#N/A",
    "#GETTING_DATA",
    "#SPILL!",
    "#CALC!",
];

fn number(value: Option<&str>) -> Option<f64> {
    value?.trim().parse().ok().filter(|n: &f64| n.is_finite())
}

/// A row a later reading of the same sheet can start from.
pub struct Anchor {
    /// Where its tag starts in the unpacked part.
    pub at: u64,
    /// The row before it.
    row: u32,
    /// The highest row seen before it.
    highest: u32,
}

/// Unpacked bytes between two anchors.
const STRIDE: u64 = 64 * 1024;

/// What earlier readings of a sheet found, so that the next one can skip ahead.
#[derive(Default)]
pub struct Trail {
    anchors: Vec<Anchor>,
    /// How far any reading got. The sheet's shape is known up to here.
    reach: u64,
    /// A shared formula was defined a second time. Which definition counts
    /// depends on the rows before, so every reading starts at the top.
    reused: bool,
}

impl Trail {
    /// The last place with only earlier rows than `row` before it.
    pub fn before(&self, row: u32) -> Option<&Anchor> {
        if self.reused {
            return None;
        }
        let next = self.anchors.partition_point(|a| a.highest < row);
        next.checked_sub(1).map(|i| &self.anchors[i])
    }
}

/// Reads one sheet part into `book.sheets[index]`.
pub fn scan(book: &mut Book, source: &mut Source, index: usize, keep: &Keep) -> Result<()> {
    let part = book.sheets[index].part.clone();
    let links = rels(&mut source.package, &part)?;
    let sheet = &mut book.sheets[index];
    sheet.cells.clear();
    // A sheet can be scanned twice, once for its window and once in full.
    sheet.merges.clear();
    sheet.arrays.clear();
    sheet.col_styles.clear();
    sheet.tables.clear();
    let reader = Reader::from_reader(source.package.stream(&part)?);
    read_rows(book, index, &source.strings, &links, reader, keep, None)
}

/// Reads the rows `from..=to`, starting at `start` or else at the top, and
/// leaves notes in `trail` for the next time. `text` begins at `start`.
pub fn scan_rows(
    book: &mut Book,
    index: usize,
    strings: &[Rc<str>],
    text: impl BufRead,
    (from, to): (u32, u32),
    trail: &mut Trail,
) -> Result<()> {
    let start = trail
        .before(from)
        .map_or((0, 0, 0), |a| (a.at, a.row, a.highest));
    book.sheets[index].cells.clear();
    if trail.reused {
        trail.reach = 0;
        let sheet = &mut book.sheets[index];
        sheet.shared.clear();
        sheet.arrays.clear();
        sheet.merges.clear();
        sheet.col_styles.clear();
    }
    let mut reader = Reader::from_reader(text);
    if start.0 > 0 {
        // Tags opened before the start get closed.
        reader.config_mut().check_end_names = false;
        reader.config_mut().allow_unmatched_ends = true;
    }
    let keep = Keep::Rows(from, to);
    read_rows(
        book,
        index,
        strings,
        &[],
        reader,
        &keep,
        Some((start, trail)),
    )
}

fn read_rows(
    book: &mut Book,
    index: usize,
    strings: &[Rc<str>],
    links: &[(String, String, String)],
    mut reader: Reader<impl BufRead>,
    keep: &Keep,
    trail: Option<((u64, u32, u32), &mut Trail)>,
) -> Result<()> {
    let styles = &book.styles;
    let date1904 = book.date1904;
    let sheet = &mut book.sheets[index];
    let (start, mut trail) = trail.unzip();
    let (base, mut row, mut highest) = start.unwrap_or_default();
    let (mut buffer, mut col, mut kept_bytes) = (Vec::new(), 0u32, 0usize);
    let mut raw = Raw::default();
    let mut cells: Vec<((u32, u32), Cell)> = Vec::new();
    loop {
        buffer.clear();
        let at = base + reader.buffer_position();
        // Shape that an earlier reading already recorded is not added twice.
        let fresh = match &mut trail {
            Some(trail) => {
                let fresh = at >= trail.reach;
                trail.reach = trail.reach.max(at);
                fresh
            }
            None => true,
        };
        let event = reader.read_event_into(&mut buffer)?;
        let (e, empty) = match &event {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::Eof => break,
            _ => continue,
        };
        let name = if xml::local(e.name().as_ref()) == b"c" {
            std::borrow::Cow::Borrowed(&b"c"[..])
        } else {
            std::borrow::Cow::Owned(xml::local(e.name().as_ref()).to_vec())
        };
        match &*name {
            b"c" => {
                let (mut at, mut style) = (None, 0u32);
                raw.clear();
                for a in e.attributes().with_checks(false).map_while(|a| a.ok()) {
                    let value = String::from_utf8_lossy(&a.value);
                    match a.key.as_ref() {
                        b"r" => at = parse_cell(&value),
                        b"s" => style = value.parse().unwrap_or(0),
                        b"t" => raw.kind.push_str(&value),
                        _ => {}
                    }
                }
                let (r, c) = at.unwrap_or((row, col.saturating_add(1)));
                col = c;
                if !empty {
                    read_cell(&mut reader, &mut buffer, &mut raw)?;
                }
                if r == 0 || r > ROWS || c > COLS {
                    continue;
                }
                highest = highest.max(r);
                let content = raw.has_value || raw.has_formula || raw.has_inline;
                if content || styles.xf(style).painted {
                    sheet.rows = sheet.rows.max(r);
                    sheet.cols = sheet.cols.max(c);
                }
                let wanted = keep.wants(r, c);
                let rect = raw.f_ref.as_deref().and_then(Rect::parse);
                let kind = match raw.f_type.as_str() {
                    _ if !raw.has_formula => "",
                    "shared" if raw.si.is_some() => "shared",
                    "array" => "array",
                    "dataTable" => "table",
                    _ if raw.formula.is_empty() => "",
                    _ => "own",
                };
                // Some writers leave an empty `<v>` where they computed nothing.
                let value = Some(raw.value.as_str()).filter(|v| {
                    raw.has_value && (!v.is_empty() || kind.is_empty() || raw.kind == "str")
                });
                let stale = !kind.is_empty() && value.is_none() && !raw.has_inline;
                sheet.unsettled |= stale
                    || (matches!(kind, "own" | "array") && super::recalc::volatile(&raw.formula));
                // Group masters and arrays matter even outside the kept cells.
                let formula = match kind {
                    "shared" => {
                        let si = raw.si.unwrap_or_default();
                        if fresh && !raw.formula.is_empty() {
                            let master = Master {
                                text: raw.formula.as_str().into(),
                                row: r,
                                col: c,
                            };
                            let earlier = sheet.shared.insert(si, master);
                            if let Some(trail) = &mut trail {
                                trail.reused |= earlier.is_some();
                            }
                        }
                        Some(Formula::Shared(si))
                    }
                    "array" | "table" => {
                        let rect = rect.unwrap_or(Rect::one(r, c));
                        if fresh {
                            sheet.arrays.push(rect);
                        }
                        Some(if kind == "array" {
                            Formula::Array(raw.formula.as_str().into(), rect)
                        } else {
                            Formula::Table(rect)
                        })
                    }
                    "own" if wanted => Some(Formula::Own(raw.formula.as_str().into())),
                    _ => None,
                };
                if !wanted {
                    continue;
                }
                let val = match raw.kind.as_str() {
                    "s" => value
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .and_then(|i| strings.get(i))
                        .map_or(Val::Empty, |s| Val::Str(s.clone())),
                    "str" => value.map_or(Val::Empty, |v| {
                        Val::Str(unescape_office(v.to_owned()).into())
                    }),
                    "inlineStr" if raw.has_inline => {
                        Val::Str(unescape_office(raw.inline.clone()).into())
                    }
                    "b" => {
                        value.map_or(Val::Empty, |v| Val::Bool(matches!(v.trim(), "1" | "true")))
                    }
                    "e" => value.map_or(Val::Empty, |v| Val::Err(v.into())),
                    "d" => value
                        .and_then(|v| iso_serial(v.trim(), date1904))
                        .map_or(Val::Empty, Val::Num),
                    _ => number(value).map_or(Val::Empty, Val::Num),
                };
                // A blank with a style, or without the one of its row or column, is
                // still remembered, so that a write keeps it that way.
                if val == Val::Empty
                    && formula.is_none()
                    && style == 0
                    && sheet.inherited_style(r, c) == 0
                {
                    continue;
                }
                if let Val::Str(s) = &val
                    && raw.kind != "s"
                {
                    kept_bytes += s.len();
                }
                cells.push((
                    (r, c),
                    Cell {
                        val,
                        formula,
                        style,
                        stale,
                        raw: None,
                    },
                ));
                ensure!(
                    cells.len() <= CELLS && kept_bytes <= STRINGS,
                    "The sheet has too many cells to load."
                );
            }
            b"row" => {
                if let Some(trail) = &mut trail
                    && fresh
                    && at >= trail.anchors.last().map_or(0, |a| a.at) + STRIDE
                {
                    trail.anchors.push(Anchor { at, row, highest });
                }
                let (mut height, mut hidden, mut style, mut custom) = (None, false, None, false);
                let mut number = row.saturating_add(1);
                for (key, value) in xml::attrs(e) {
                    match key.as_str() {
                        "r" => number = value.parse().unwrap_or(number),
                        "ht" => height = value.parse::<f64>().ok(),
                        "hidden" => hidden = matches!(value.as_str(), "1" | "true"),
                        "s" => style = value.parse::<u32>().ok(),
                        "customFormat" => custom = matches!(value.as_str(), "1" | "true"),
                        _ => {}
                    }
                }
                (row, col) = (number.min(ROWS + 1), 0);
                highest = highest.max(row);
                if matches!(keep, Keep::Rows(_, last) if row > *last) {
                    break;
                }
                let height = if hidden { Some(0.0) } else { height };
                if let Some(height) = height.filter(|h| h.is_finite())
                    && (height == 0.0 || sheet.heights.len() < 20_000)
                {
                    sheet.heights.insert(row, height);
                }
                if let Some(style) = style.filter(|_| custom) {
                    sheet.row_styles.insert(row, style);
                }
            }
            b"col" => {
                let (mut min, mut max, mut width, mut hidden, mut style) =
                    (0u32, 0u32, None, false, 0u32);
                for (key, value) in xml::attrs(e) {
                    match key.as_str() {
                        "min" => min = value.parse().unwrap_or(0),
                        "max" => max = value.parse().unwrap_or(0),
                        "width" => width = value.parse::<f64>().ok(),
                        "hidden" => hidden = matches!(value.as_str(), "1" | "true"),
                        "style" => style = value.parse().unwrap_or(0),
                        _ => {}
                    }
                }
                let max = max.min(COLS);
                if min == 0 || min > max {
                    continue;
                }
                if fresh && style != 0 && sheet.col_styles.len() < 2048 {
                    sheet.col_styles.push((min, max, style));
                }
                let points = if hidden {
                    Some(0.0)
                } else {
                    width.map(width_points)
                };
                if let Some(points) = points {
                    // A range up to the last column describes the whole sheet.
                    for c in min..=max.min(min + 511) {
                        if sheet.widths.len() < 2048 {
                            sheet.widths.insert(c, points);
                        }
                    }
                }
            }
            b"sheetFormatPr" => {
                sheet.default_width = xml::attr(e, "defaultColWidth")
                    .and_then(|v| v.parse().ok())
                    .map(width_points);
                sheet.default_height =
                    xml::attr(e, "defaultRowHeight").and_then(|v| v.parse().ok());
            }
            b"pane" => {
                if xml::attr(e, "state").is_some_and(|s| s.starts_with("frozen")) {
                    let split = |name: &str| {
                        xml::attr(e, name)
                            .and_then(|v| v.parse::<f64>().ok())
                            .map_or(0, |v| v.clamp(0.0, 1000.0) as u32)
                    };
                    sheet.freeze = (split("ySplit"), split("xSplit"));
                }
            }
            b"mergeCell" => {
                if let Some(rect) = xml::attr(e, "ref").as_deref().and_then(Rect::parse)
                    && fresh
                    && sheet.merges.len() < 100_000
                {
                    sheet.merges.push(rect);
                }
            }
            b"drawing" | b"tablePart" => {
                let id = xml::attrs(e).into_iter().find(|a| a.0.ends_with(":id"));
                let target = id.and_then(|id| links.iter().find(|r| r.0 == id.1));
                if let Some(target) = target {
                    if *name == b"drawing"[..] {
                        sheet.drawing = Some(target.2.clone());
                    } else {
                        sheet.tables.push(target.2.clone());
                    }
                }
            }
            _ => {}
        }
    }
    // Built at once: cells arrive in order, and later duplicates win.
    sheet.cells = cells.into_iter().collect();
    Ok(())
}
