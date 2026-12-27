//! Finds which formulas a change reaches and calculates them.
use super::{
    book::{Book, Cell, Formula, Rect},
    eval::{Engine, Key, Reads},
    formula,
};
use std::collections::{HashMap, HashSet};

/// Range checks allowed before every formula is simply recalculated.
const CHECKS: u64 = 50_000_000;
/// Ranges wider than this are indexed per sheet, not per column.
const WIDE: u32 = 32;
/// The largest array formula followed cell by cell.
const SPILL: u64 = 1_000_000;

pub fn volatile(text: &str) -> bool {
    let has = |name: &[u8]| {
        text.as_bytes()
            .windows(name.len())
            .any(|w| w.eq_ignore_ascii_case(name))
    };
    has(b"TODAY(") || has(b"NOW(")
}

fn formulas(book: &Book) -> impl Iterator<Item = (Key, &Cell)> {
    book.sheets.iter().enumerate().flat_map(|(s, sheet)| {
        sheet
            .cells
            .iter()
            .filter(|(_, c)| c.formula.is_some())
            .map(move |(&(r, c), cell)| ((s, r, c), cell))
    })
}

fn reads(engine: &mut Engine, key: Key, cell: &Cell) -> Reads {
    let mut out = Reads::default();
    match &cell.formula {
        Some(Formula::Array(text, _)) => match formula::parse(text) {
            Ok(node) => {
                let cx = engine.context(key, (0, 0));
                engine.reads(&node, cx, &mut out);
            }
            Err(_) => out.all = true,
        },
        Some(Formula::Table(_)) => out.all = true,
        _ => match engine.node(key) {
            Some((node, offset)) => {
                let cx = engine.context(key, offset);
                engine.reads(&node, cx, &mut out);
            }
            None => out.all = true,
        },
    }
    out
}

struct Index {
    cells: HashMap<Key, Vec<Key>>,
    columns: HashMap<(usize, u32), Vec<(Rect, Key)>>,
    wide: HashMap<usize, Vec<(Rect, Key)>>,
}

/// The other cells an array formula at `key` fills, whether or not they exist.
fn spill(book: &Book, key: Key) -> impl Iterator<Item = Key> {
    let rect = match book.sheets[key.0]
        .cells
        .get(&(key.1, key.2))
        .and_then(|c| c.formula.as_ref())
    {
        Some(Formula::Array(_, rect) | Formula::Table(rect)) => Some(*rect),
        _ => None,
    };
    rect.filter(|r| r.size() <= SPILL)
        .into_iter()
        .flat_map(|r| (r.r1..=r.r2).flat_map(move |row| (r.c1..=r.c2).map(move |col| (row, col))))
        .filter(move |&at| at != (key.1, key.2))
        .map(move |(row, col)| (key.0, row, col))
}

/// Formulas reached from the changed cells, plus those already without a value.
fn reached(engine: &mut Engine, changed: &HashSet<Key>) -> HashSet<Key> {
    let book = engine.book;
    let mut index = Index {
        cells: HashMap::new(),
        columns: HashMap::new(),
        wide: HashMap::new(),
    };
    let mut dirty = HashSet::new();
    let mut queue: Vec<Key> = changed.iter().copied().collect();
    for (key, cell) in formulas(book) {
        let found = reads(engine, key, cell);
        let volatile = match &cell.formula {
            Some(Formula::Own(text) | Formula::Array(text, _)) => volatile(text),
            Some(Formula::Shared(si)) => book.sheets[key.0]
                .shared
                .get(si)
                .is_some_and(|m| volatile(&m.text)),
            _ => false,
        };
        if cell.stale
            || volatile
            || changed.contains(&key)
            || ((found.all || found.dynamic) && !changed.is_empty())
        {
            dirty.insert(key);
            queue.push(key);
        }
        for (sheet, area) in found.areas {
            if area.size() == 1 {
                let of = index.cells.entry((sheet, area.r1, area.c1)).or_default();
                of.push(key);
            } else if area.c2 - area.c1 < WIDE {
                for col in area.c1..=area.c2 {
                    index
                        .columns
                        .entry((sheet, col))
                        .or_default()
                        .push((area, key));
                }
            } else {
                index.wide.entry(sheet).or_default().push((area, key));
            }
        }
    }
    let mut checks = 0u64;
    let mut at = 0;
    while at < queue.len() {
        let key = queue[at];
        at += 1;
        let mut mark = |found: Key, queue: &mut Vec<Key>| {
            if dirty.insert(found) {
                queue.push(found);
            }
        };
        for found in index.cells.remove(&key).unwrap_or_default() {
            mark(found, &mut queue);
        }
        let ranges = [
            index.columns.get_mut(&(key.0, key.2)),
            index.wide.get_mut(&key.0),
        ];
        for list in ranges.into_iter().flatten() {
            checks += list.len() as u64;
            list.retain(|(area, found)| {
                let hit = area.contains(key.1, key.2);
                if hit {
                    mark(*found, &mut queue);
                }
                !hit
            });
        }
        // The cells an array formula fills change with it.
        for filled in spill(book, key) {
            queue.push(filled);
        }
        if checks > CHECKS {
            return formulas(book).map(|f| f.0).collect();
        }
    }
    dirty
}

/// Brings the book up to date after `changed` cells. Returns the formula cells
/// that were considered, so that a writer can store what they now hold.
pub fn run(book: &mut Book, changed: &HashSet<Key>) -> Vec<Key> {
    // Dependency discovery already parses the formulas we are about to run.
    let mut engine = Engine::new(book, HashSet::new());
    let dirty = reached(&mut engine, changed);
    if dirty.is_empty() {
        return Vec::new();
    }
    // What an array formula fills has no current value once it is dirty.
    let spilled: Vec<Key> = dirty.iter().flat_map(|&key| spill(book, key)).collect();
    engine.dirty = dirty;
    // NOW and TODAY share the time at the start of evaluation.
    engine.now = chrono::Local::now().naive_local();
    for key in spilled {
        engine.dirty.insert(key);
        engine.results.insert(key, None);
    }
    engine.run();
    let results = std::mem::take(&mut engine.results);
    drop(engine);
    let mut touched = Vec::with_capacity(results.len());
    for (key, value) in results {
        let Some(cell) = book.sheets[key.0].cells.get_mut(&(key.1, key.2)) else {
            continue;
        };
        cell.stale = value.is_none();
        cell.val = value.unwrap_or_default();
        touched.push(key);
    }
    touched.sort_unstable();
    touched
}
