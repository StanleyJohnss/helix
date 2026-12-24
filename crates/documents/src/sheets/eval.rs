//! Formula evaluation. A formula that needs anything not implemented here has
//! no value; its cell is then reported as stale instead of showing an old one.
use super::{
    book::{Book, COLS, Formula, ROWS, Rect, Val},
    format,
    formula::{self, Node, Reference, TableRef},
    funcs,
};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

/// (sheet index, row, column)
pub type Key = (usize, u32, u32);

/// Cell visits allowed for one recalculation.
const WORK: u64 = 60_000_000;
const ARRAY: usize = 1_000_000;
pub const TEXT: usize = 32_767;
/// Bytes of text one recalculation may produce.
const TEXTS: usize = 128 * 1024 * 1024;
const NAME_DEPTH: usize = 8;

#[derive(Debug, PartialEq)]
pub enum Stop {
    Unsupported,
    /// Other formulas have to be calculated first.
    Need,
}

pub type Eval<T> = Result<T, Stop>;

#[derive(Clone, Debug)]
pub struct Array {
    pub rows: usize,
    pub cols: usize,
    /// The shape it stands for. Where that is longer than what `data` holds,
    /// the last row or column repeats to the end.
    pub full: (usize, usize),
    pub data: Vec<Val>,
}

impl Array {
    pub fn new(rows: usize, cols: usize, data: Vec<Val>) -> Self {
        let full = (rows, cols);
        Array {
            rows,
            cols,
            full,
            data,
        }
    }

    /// The value at a place inside `full`.
    pub fn at(&self, row: usize, col: usize) -> &Val {
        &self.data[row.min(self.rows - 1) * self.cols + col.min(self.cols - 1)]
    }
}

#[derive(Clone, Debug)]
pub enum V {
    Val(Val),
    Area(usize, Rect),
    Array(Rc<Array>),
    Missing,
}

impl V {
    pub fn num(n: f64) -> V {
        V::Val(number(n))
    }
    pub fn str(s: impl AsRef<str>) -> V {
        V::Val(Val::Str(s.as_ref().into()))
    }
    pub fn err(e: &str) -> V {
        V::Val(Val::Err(e.into()))
    }
}

pub fn number(n: f64) -> Val {
    if n.is_finite() {
        Val::Num(n)
    } else {
        Val::Err("#NUM!".into())
    }
}

#[derive(Clone, Copy)]
pub struct Context {
    pub sheet: usize,
    pub row: u32,
    pub col: u32,
    /// How far a shared formula has moved from its master.
    pub offset: (i64, i64),
    /// Ranges combine element by element, as inside SUMPRODUCT.
    pub array: bool,
    /// Relative references leaving the sheet come back on the other side, as
    /// they do in conditional formats.
    pub wrap: bool,
    pub depth: usize,
}

/// What a formula reads. `all` means it cannot be told.
#[derive(Default)]
pub struct Reads {
    pub areas: Vec<(usize, Rect)>,
    pub all: bool,
    /// Also reads cells that are only known while calculating.
    pub dynamic: bool,
}

pub struct Engine<'a> {
    pub book: &'a Book,
    /// Formulas whose cached value may no longer be used.
    pub dirty: HashSet<Key>,
    pub results: HashMap<Key, Option<Val>>,
    active: HashSet<Key>,
    needed: Vec<Key>,
    parsed: HashMap<(usize, u32), Option<Rc<Node>>>,
    own: HashMap<Rc<str>, Option<Rc<Node>>>,
    work: u64,
    text: usize,
    pub now: chrono::NaiveDateTime,
}

impl<'a> Engine<'a> {
    pub fn new(book: &'a Book, dirty: HashSet<Key>) -> Self {
        Self {
            book,
            dirty,
            results: HashMap::new(),
            active: HashSet::new(),
            needed: Vec::new(),
            parsed: HashMap::new(),
            own: HashMap::new(),
            work: WORK,
            text: TEXTS,
            now: chrono::Local::now().naive_local(),
        }
    }

    /// Calculates every dirty formula. Iterative, so long chains are fine.
    pub fn run(&mut self) {
        let mut keys: Vec<Key> = self.dirty.iter().copied().collect();
        keys.sort_unstable();
        for key in keys {
            let mut stack = vec![key];
            while let Some(&top) = stack.last() {
                if self.results.contains_key(&top) {
                    stack.pop();
                    continue;
                }
                self.active.insert(top);
                self.needed.clear();
                match self.cell(top) {
                    Err(Stop::Need) if self.work > 0 && !self.needed.is_empty() => {
                        stack.append(&mut self.needed);
                    }
                    outcome => {
                        self.results.insert(top, outcome.ok());
                        self.active.remove(&top);
                        stack.pop();
                    }
                }
            }
        }
    }

    /// The syntax tree of a cell and how far it is from where it was written.
    pub fn node(&mut self, key: Key) -> Option<(Rc<Node>, (i64, i64))> {
        let book = self.book;
        let sheet = &book.sheets[key.0];
        let cell = sheet.cells.get(&(key.1, key.2))?;
        let parse = |text: &str| formula::parse(text).ok().map(Rc::new);
        match cell.formula.as_ref()? {
            Formula::Own(text) => {
                let node = self.own.entry(text.clone()).or_insert_with(|| parse(text));
                Some((node.clone()?, (0, 0)))
            }
            Formula::Shared(si) => {
                let master = sheet.shared.get(si)?;
                let node = self
                    .parsed
                    .entry((key.0, *si))
                    .or_insert_with(|| parse(&master.text));
                let offset = (
                    i64::from(key.1) - i64::from(master.row),
                    i64::from(key.2) - i64::from(master.col),
                );
                Some((node.clone()?, offset))
            }
            Formula::Array(..) | Formula::Table(_) => None,
        }
    }

    pub fn context(&self, key: Key, offset: (i64, i64)) -> Context {
        Context {
            sheet: key.0,
            row: key.1,
            col: key.2,
            offset,
            array: false,
            wrap: false,
            depth: 0,
        }
    }

    fn cell(&mut self, key: Key) -> Eval<Val> {
        self.spend(1)?;
        let (node, offset) = self.node(key).ok_or(Stop::Unsupported)?;
        let cx = self.context(key, offset);
        let value = self.eval(&node, cx)?;
        match self.scalar(&value, cx)? {
            // A formula never shows nothing.
            Val::Empty => Ok(Val::Num(0.0)),
            value => self.keep(value),
        }
    }

    pub fn spend(&mut self, amount: u64) -> Eval<()> {
        if self.work < amount {
            self.work = 0;
            return Err(Stop::Unsupported);
        }
        self.work -= amount;
        Ok(())
    }

    /// Counts a produced value against the text budget.
    fn keep(&mut self, value: Val) -> Eval<Val> {
        if let Val::Str(s) = &value {
            self.text = self.text.checked_sub(s.len()).ok_or(Stop::Unsupported)?;
        }
        Ok(value)
    }

    /// The current value of one cell.
    pub fn value(&mut self, sheet: usize, row: u32, col: u32) -> Eval<Val> {
        self.spend(1)?;
        let key = (sheet, row, col);
        if self.dirty.contains(&key) {
            return match self.results.get(&key) {
                Some(value) => value.clone().ok_or(Stop::Unsupported),
                // A cycle has no value.
                None if self.active.contains(&key) => Err(Stop::Unsupported),
                None => {
                    self.needed.push(key);
                    Err(Stop::Need)
                }
            };
        }
        let cells = &self.book.sheets[sheet].cells;
        match cells.get(&(row, col)) {
            Some(cell) if cell.stale => Err(Stop::Unsupported),
            Some(cell) => Ok(cell.val.clone()),
            None => Ok(Val::Empty),
        }
    }

    /// The part of an area that can hold anything, as (rows, columns).
    pub fn extent(&self, sheet: usize, area: Rect) -> (usize, usize) {
        let used = &self.book.sheets[sheet];
        let rows = (area.r2.min(used.rows) + 1).saturating_sub(area.r1);
        let cols = (area.c2.min(used.cols) + 1).saturating_sub(area.c1);
        (rows as usize, cols as usize)
    }

    /// Non-empty cells of an area in row order. Every cell that still has to be
    /// calculated is collected before asking for them.
    pub fn filled(&mut self, sheet: usize, area: Rect) -> Eval<Vec<(u32, u32, Val)>> {
        let book = self.book;
        let mut out = Vec::new();
        let mut missing = false;
        let mut visited = 0;
        for (&(r, c), _) in book.sheets[sheet]
            .cells
            .range((area.r1, area.c1)..=(area.r2, area.c2))
        {
            visited += 1;
            if visited > self.work {
                break;
            }
            if !area.contains(r, c) {
                continue;
            }
            match self.value(sheet, r, c) {
                Ok(Val::Empty) => {}
                Ok(value) => out.push((r, c, value)),
                Err(Stop::Need) => missing = true,
                Err(stop) => return Err(stop),
            }
        }
        self.spend(visited)?;
        if missing { Err(Stop::Need) } else { Ok(out) }
    }

    /// Grids of values used element by element. A long range holds only the
    /// cells up to its first row and column past everything used, which are
    /// empty and so stand for all that follow.
    pub fn aligned(&mut self, values: &[V]) -> Eval<Vec<Rc<Array>>> {
        const SHORT: usize = 64;
        values
            .iter()
            .map(|value| match value {
                V::Array(a) => Ok(a.clone()),
                V::Area(sheet, area) => {
                    let full = (
                        (area.r2 - area.r1 + 1) as usize,
                        (area.c2 - area.c1 + 1) as usize,
                    );
                    let (rows, cols) = self.extent(*sheet, *area);
                    let keep = |used: usize, all: usize| (used + 1).max(SHORT).min(all);
                    let grid =
                        self.spread(*sheet, *area, keep(rows, full.0), keep(cols, full.1))?;
                    let mut grid = Rc::unwrap_or_clone(grid);
                    grid.full = full;
                    Ok(Rc::new(grid))
                }
                other => self.grid(other),
            })
            .collect()
    }

    /// An array with every value of its shape written out.
    pub fn unroll(&mut self, array: &Rc<Array>) -> Eval<Rc<Array>> {
        let (rows, cols) = array.full;
        if (rows, cols) == (array.rows, array.cols) {
            return Ok(array.clone());
        }
        let size = rows.saturating_mul(cols);
        if size > ARRAY {
            return Err(Stop::Unsupported);
        }
        self.spend(size as u64)?;
        let data = (0..size).map(|i| array.at(i / cols, i % cols).clone());
        Ok(Rc::new(Array::new(rows, cols, data.collect())))
    }

    /// An area or array as a grid, clipped to the used range.
    pub fn grid(&mut self, value: &V) -> Eval<Rc<Array>> {
        Ok(match value {
            V::Array(a) => self.unroll(a)?,
            V::Area(sheet, area) => {
                let (rows, cols) = self.extent(*sheet, *area);
                self.spread(*sheet, *area, rows, cols)?
            }
            V::Val(v) => Rc::new(Array::new(1, 1, vec![v.clone()])),
            V::Missing => Rc::new(Array::new(1, 1, vec![Val::Empty])),
        })
    }

    pub fn spread(
        &mut self,
        sheet: usize,
        area: Rect,
        rows: usize,
        cols: usize,
    ) -> Eval<Rc<Array>> {
        let size = rows.saturating_mul(cols);
        if size > ARRAY {
            return Err(Stop::Unsupported);
        }
        self.spend(size as u64)?;
        let mut data = vec![Val::Empty; size];
        if size > 0 {
            let used = Rect {
                r2: (area.r1 + rows as u32 - 1).min(ROWS),
                c2: (area.c1 + cols as u32 - 1).min(COLS),
                ..area
            };
            for (r, c, value) in self.filled(sheet, used)? {
                data[(r - area.r1) as usize * cols + (c - area.c1) as usize] = value;
            }
        }
        Ok(Rc::new(Array::new(rows, cols, data)))
    }

    /// One value out of anything, with implicit intersection for ranges.
    pub fn scalar(&mut self, value: &V, cx: Context) -> Eval<Val> {
        match value {
            V::Val(v) => Ok(v.clone()),
            V::Missing => Ok(Val::Empty),
            V::Array(a) => Ok(a.data.first().cloned().unwrap_or_default()),
            V::Area(sheet, area) => {
                let (r, c) = if area.size() == 1 {
                    (area.r1, area.c1)
                } else if area.c1 == area.c2 && (area.r1..=area.r2).contains(&cx.row) {
                    (cx.row, area.c1)
                } else if area.r1 == area.r2 && (area.c1..=area.c2).contains(&cx.col) {
                    (area.r1, cx.col)
                } else {
                    return Ok(Val::Err("#VALUE!".into()));
                };
                self.value(*sheet, r, c)
            }
        }
    }

    pub fn area(&self, reference: &Reference, cx: Context) -> Option<(usize, Rect)> {
        let sheet = match &reference.sheet {
            Some(name) => self.book.sheet_index(name)?,
            None => cx.sheet,
        };
        let place = |corner: formula::Corner, last: bool| {
            let axis = |value: Option<(u32, bool)>, by: i64, max: u32| match value {
                None => Some(if last { max } else { 1 }),
                Some((i, true)) => Some(i),
                Some((i, false)) if cx.wrap => {
                    Some((i64::from(i) + by - 1).rem_euclid(i64::from(max)) as u32 + 1)
                }
                Some((i, false)) => u32::try_from(i64::from(i) + by)
                    .ok()
                    .filter(|i| (1..=max).contains(i)),
            };
            Some((
                axis(corner.row, cx.offset.0, ROWS)?,
                axis(corner.col, cx.offset.1, COLS)?,
            ))
        };
        let a = place(reference.a, false)?;
        let b = place(reference.b.unwrap_or(reference.a), true)?;
        Some((sheet, Rect::new(a, b)))
    }

    fn name(&self, sheet: Option<&str>, name: &str, cx: Context) -> Option<Node> {
        let scope = match sheet {
            Some(sheet) => self.book.sheet_index(sheet)?,
            None => cx.sheet,
        };
        let lower = name.to_lowercase();
        let matching = || {
            self.book
                .names
                .iter()
                .filter(|n| n.name.to_lowercase() == lower)
        };
        let found = matching()
            .find(|n| n.sheet == Some(scope))
            .or_else(|| matching().find(|n| n.sheet.is_none()))?;
        formula::parse(&found.formula).ok()
    }

    /// The cells a structured reference stands for at this place.
    fn table(&self, reference: &TableRef, cx: Context) -> Option<V> {
        let table = match &reference.table {
            Some(name) => self.book.table(name)?,
            None => self.book.table_at(cx.sheet, cx.row, cx.col)?,
        };
        let area = table.area;
        let (first, last) = match &reference.columns {
            Some((a, b)) => {
                let column = |name: &str| {
                    let name = name.to_lowercase();
                    let found = table.columns.iter().position(|c| c.to_lowercase() == name);
                    found.map(|i| area.c1 + i as u32)
                };
                let (a, b) = (column(a)?, column(b)?);
                (a.min(b), a.max(b))
            }
            None => (area.c1, area.c2),
        };
        let data = (
            area.r1 + table.header,
            (area.r2 + 1).saturating_sub(table.totals + 1),
        );
        let rows = if reference.this_row {
            if cx.sheet != table.sheet || !(data.0..=data.1).contains(&cx.row) {
                return Some(V::err("#VALUE!"));
            }
            (cx.row, cx.row)
        } else {
            let (headers, totals) = (reference.headers, reference.totals);
            let body = reference.data || !(headers || totals);
            // Headers together with totals but not the data is not one block.
            if headers && totals && !body {
                return None;
            }
            if (headers && !body && table.header == 0) || (totals && !body && table.totals == 0) {
                return Some(V::err("#REF!"));
            }
            let from = match (headers, body) {
                (true, _) => area.r1,
                (_, true) => data.0,
                _ => data.1 + 1,
            };
            let to = match (totals, body) {
                (true, _) => area.r2,
                (_, true) => data.1,
                _ => data.0 - 1,
            };
            (from, to)
        };
        if rows.1 < rows.0 {
            return Some(V::err("#REF!"));
        }
        Some(V::Area(
            table.sheet,
            Rect::new((rows.0, first), (rows.1, last)),
        ))
    }

    /// What `INDIRECT` finds in a piece of text.
    pub fn indirect(&mut self, text: &str, cx: Context) -> Eval<V> {
        let cx = Context {
            offset: (0, 0),
            depth: cx.depth + 1,
            ..cx
        };
        if cx.depth > NAME_DEPTH {
            return Err(Stop::Unsupported);
        }
        match formula::parse(text) {
            Ok(node @ (Node::Ref(_) | Node::Name(..) | Node::Table(_))) => {
                let known = match &node {
                    Node::Name(sheet, name) => {
                        self.name(sheet.as_deref(), name, cx).is_some()
                            || self.book.table(name).is_some()
                    }
                    _ => true,
                };
                match known.then(|| self.eval(&node, cx)).transpose()? {
                    Some(area @ V::Area(..)) => Ok(area),
                    _ => Ok(V::err("#REF!")),
                }
            }
            Ok(Node::Unsupported) => Err(Stop::Unsupported),
            _ => Ok(V::err("#REF!")),
        }
    }

    pub fn reads(&self, node: &Node, cx: Context, out: &mut Reads) {
        match node {
            Node::Ref(r) => out.areas.extend(self.area(r, cx)),
            Node::Name(sheet, name) => match self.name(sheet.as_deref(), name, cx) {
                Some(found) if cx.depth < NAME_DEPTH => {
                    let cx = Context {
                        offset: (0, 0),
                        depth: cx.depth + 1,
                        ..cx
                    };
                    self.reads(&found, cx, out);
                }
                _ => match self.book.table(name) {
                    Some(_) => self.reads(&whole_table(name), cx, out),
                    None => out.all = true,
                },
            },
            Node::Table(r) => match self.table(r, cx) {
                Some(V::Area(sheet, area)) => out.areas.push((sheet, area)),
                Some(_) => {}
                None => out.all = true,
            },
            Node::Call(name, args) => {
                out.dynamic |= matches!(name.as_str(), "INDIRECT" | "OFFSET");
                // These can reach past the ranges written in them.
                if matches!(name.as_str(), "SUMIF" | "AVERAGEIF")
                    && let [Node::Ref(range), _, Node::Ref(sum)] = args.as_slice()
                    && let (Some((_, a)), Some((s, b))) = (self.area(range, cx), self.area(sum, cx))
                {
                    let end = |from: u32, a: u32, b: u32, max: u32| (from + (b - a)).min(max);
                    let corner = (end(b.r1, a.r1, a.r2, ROWS), end(b.c1, a.c1, a.c2, COLS));
                    out.areas.push((s, Rect::new((b.r1, b.c1), corner)));
                }
                args.iter().for_each(|a| self.reads(a, cx, out));
            }
            Node::Neg(a) | Node::Plus(a) | Node::Percent(a, _) => self.reads(a, cx, out),
            Node::Chain(first, rest) => {
                self.reads(first, cx, out);
                rest.iter().for_each(|(_, n)| self.reads(n, cx, out));
            }
            Node::Unsupported => out.all = true,
            _ => {}
        }
    }

    /// Applies `op` to every element when either side is an array in array mode.
    pub fn lift(
        &mut self,
        args: &[V],
        cx: Context,
        op: &mut dyn FnMut(&mut Self, &[Val]) -> Eval<Val>,
    ) -> Eval<V> {
        let multi = |v: &V| match v {
            V::Array(a) => a.full != (1, 1),
            V::Area(_, area) => area.size() > 1,
            _ => false,
        };
        if !cx.array || !args.iter().any(multi) {
            let values = args
                .iter()
                .map(|a| self.scalar(a, cx))
                .collect::<Eval<Vec<_>>>()?;
            let value = op(self, &values)?;
            return self.keep(value).map(V::Val);
        }
        let grids = self.aligned(args)?;
        let (rows, high) = broadcast(grids.iter().map(|g| (g.rows, g.full.0)));
        let (cols, wide) = broadcast(grids.iter().map(|g| (g.cols, g.full.1)));
        let size = rows.saturating_mul(cols);
        if size > ARRAY {
            return Err(Stop::Unsupported);
        }
        self.spend(size as u64)?;
        let mut data = Vec::with_capacity(size);
        let mut values = vec![Val::Empty; grids.len()];
        for r in 0..rows {
            for c in 0..cols {
                for (value, g) in values.iter_mut().zip(&grids) {
                    let (i, j) = (
                        if g.full.0 == 1 { 0 } else { r },
                        if g.full.1 == 1 { 0 } else { c },
                    );
                    *value = if i < g.full.0 && j < g.full.1 {
                        g.at(i, j).clone()
                    } else {
                        Val::Err("#N/A".into())
                    };
                }
                let value = op(self, &values)?;
                data.push(self.keep(value)?);
            }
        }
        Ok(V::Array(Rc::new(Array {
            full: (high, wide),
            ..Array::new(rows, cols, data)
        })))
    }

    pub fn eval(&mut self, node: &Node, cx: Context) -> Eval<V> {
        self.spend(1)?;
        Ok(match node {
            Node::Num(n) => V::num(*n),
            Node::Str(s) => V::Val(Val::Str(s.clone())),
            Node::Bool(b) => V::Val(Val::Bool(*b)),
            Node::Err(e) => V::Val(Val::Err(e.clone())),
            Node::Missing => V::Missing,
            Node::Unsupported => return Err(Stop::Unsupported),
            Node::Ref(r) => match self.area(r, cx) {
                Some((sheet, area)) => V::Area(sheet, area),
                None => V::err("#REF!"),
            },
            Node::Name(sheet, name) => {
                let found = self.name(sheet.as_deref(), name, cx);
                match found {
                    Some(node) if cx.depth < NAME_DEPTH => self.eval(
                        &node,
                        Context {
                            offset: (0, 0),
                            depth: cx.depth + 1,
                            ..cx
                        },
                    )?,
                    None if self.book.table(name).is_some() => self.eval(&whole_table(name), cx)?,
                    _ => return Err(Stop::Unsupported),
                }
            }
            Node::Table(r) => self.table(r, cx).ok_or(Stop::Unsupported)?,
            Node::Call(name, args) => funcs::call(self, name, args, cx)?,
            Node::Plus(a) => self.eval(a, cx)?,
            Node::Neg(a) => {
                let value = self.eval(a, cx)?;
                self.lift(&[value], cx, &mut |_, v| {
                    Ok(funcs::to_number(&v[0]).map_or_else(Val::Err, |n| number(-n)))
                })?
            }
            Node::Percent(a, times) => {
                let value = self.eval(a, cx)?;
                let by = 100f64.powi((*times).min(16) as i32);
                self.lift(&[value], cx, &mut |_, v| {
                    Ok(funcs::to_number(&v[0]).map_or_else(Val::Err, |n| number(n / by)))
                })?
            }
            Node::Chain(first, rest) => {
                let mut left = self.eval(first, cx)?;
                for (op, right) in rest {
                    let right = self.eval(right, cx)?;
                    left = self.lift(&[left, right], cx, &mut |e, v| {
                        Ok(binary(op, &v[0], &v[1], e.book.date1904))
                    })?;
                }
                left
            }
            Node::Array(rows) => {
                let cols = rows.first().map_or(0, Vec::len);
                if rows.iter().any(|r| r.len() != cols) {
                    return Err(Stop::Unsupported);
                }
                let mut data = Vec::new();
                for item in rows.iter().flatten() {
                    let value = self.eval(item, cx)?;
                    data.push(self.scalar(&value, cx)?);
                }
                V::Array(Rc::new(Array::new(rows.len(), cols, data)))
            }
        })
    }
}

/// One side of the result of combining grids, as (held, full) lengths.
fn broadcast(sides: impl Iterator<Item = (usize, usize)> + Clone) -> (usize, usize) {
    let full = sides.clone().map(|s| s.1).max().unwrap_or(1);
    let held = sides.map(|(held, own)| {
        // A shorter side turns into #N/A past its end, which has to be held.
        if own > 1 && own < full { own + 1 } else { held }
    });
    (held.max().unwrap_or(1).min(full), full)
}

/// A table's name on its own stands for its data.
fn whole_table(name: &str) -> Node {
    Node::Table(Box::new(TableRef {
        table: Some(name.to_owned()),
        ..TableRef::default()
    }))
}

fn binary(op: &str, a: &Val, b: &Val, date1904: bool) -> Val {
    if let Val::Err(_) = a {
        return a.clone();
    }
    if let Val::Err(_) = b {
        return b.clone();
    }
    if op == "&" {
        let out = funcs::to_text(a) + &funcs::to_text(b);
        return if out.len() > TEXT {
            Val::Err("#VALUE!".into())
        } else {
            Val::Str(out.into())
        };
    }
    if matches!(op, "=" | "<>" | "<" | ">" | "<=" | ">=") {
        let order = funcs::compare(a, b);
        return Val::Bool(match op {
            "=" => order.is_eq(),
            "<>" => order.is_ne(),
            "<" => order.is_lt(),
            ">" => order.is_gt(),
            "<=" => order.is_le(),
            _ => order.is_ge(),
        });
    }
    // A date written as text counts from the workbook's own first day.
    let operand = |v: &Val| match v {
        Val::Str(s) => funcs::parse_number(s, date1904).ok_or_else(|| "#VALUE!".into()),
        other => funcs::to_number(other),
    };
    let (a, b) = match (operand(a), operand(b)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => return Val::Err(e),
    };
    match op {
        "+" | "-" => {
            let b = if op == "-" { -b } else { b };
            let sum = a + b;
            // Excel drops the noise left after cancelling.
            let tiny = sum.abs() < a.abs().max(b.abs()) * 1e-15;
            number(if tiny { 0.0 } else { sum })
        }
        "*" => number(a * b),
        "/" if b == 0.0 => Val::Err("#DIV/0!".into()),
        "/" => number(a / b),
        "^" if a == 0.0 && b == 0.0 => Val::Err("#NUM!".into()),
        "^" => number(a.powf(b)),
        _ => Val::Err("#VALUE!".into()),
    }
}

/// Full precision text of a number, as formulas see it.
pub fn plain_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        return (n as i64).to_string();
    }
    let exponent = n.abs().log10().floor() as i32;
    if !(-10..21).contains(&exponent) {
        return format::general(n);
    }
    let (integer, fraction) = format::digits(n, (14 - exponent).max(0));
    let integer = if integer.is_empty() { "0" } else { &integer };
    let fraction = fraction.trim_end_matches('0');
    let sign = if n < 0.0 { "-" } else { "" };
    if fraction.is_empty() {
        format!("{sign}{integer}")
    } else {
        format!("{sign}{integer}.{fraction}")
    }
}
