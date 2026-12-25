//! Rows of one sheet at a time, from a workbook that stays at hand. A sheet is
//! read as far as it was scrolled, and what that found lets the next reading
//! start near its rows instead of at the top.
use super::{book, book::Book, conditional::Overlay, model, zip};
use crate::*;
use anyhow::{Context, ensure};
use miniz_oxide::inflate::{TINFLStatus, core};
use serde_json::json;
use std::collections::{HashMap, hash_map::Entry};
use std::io::{self, BufReader, Read};
use std::{ops::Range, rc::Rc};

pub struct Windows {
    bytes: Vec<u8>,
    /// With every cell, or with only the shape of its sheets.
    book: Book,
    whole: bool,
    strings: Vec<Rc<str>>,
    formats: Overlay,
    /// Bytes that whole cells take. Other cells don't stay.
    cells: usize,
    sheets: HashMap<usize, Track>,
}

/// What is known about one sheet part.
struct Track {
    part: Range<usize>,
    packed: bool,
    trail: book::Trail,
    points: Vec<Point>,
}

impl Windows {
    pub fn open(path: &Path, bytes: Vec<u8>) -> Result<Self> {
        let (mut book, strings, whole, formats) = if super::delimited(path, &bytes) {
            let book = super::csv::load(path, &bytes)?;
            (book, Vec::new(), true, Overlay::default())
        } else {
            let (book, source, whole, formats) = super::formatted(&bytes, |_| None)?;
            (book, source.strings, whole, formats)
        };
        if !whole {
            book.sheets.iter_mut().for_each(forget);
        }
        Ok(Self {
            cells: if whole { size(&book) } else { 0 },
            bytes: if whole { Vec::new() } else { bytes },
            book,
            whole,
            strings,
            formats,
            sheets: HashMap::new(),
        })
    }

    /// Both ends are included and counted from 1.
    pub fn rows(&mut self, sheet: &str, from: usize, to: usize) -> Result<Value> {
        let row = |n: usize| n.min(book::ROWS as usize) as u32;
        let index = self.book.sheet_named(sheet)?;
        let from = row(from).max(1);
        let to = row(to).min(from.saturating_add(model::WINDOW - 1));
        if !self.whole && from <= to {
            self.load(index, from, to)?;
        }
        let (cells, window) = model::window(&self.book, &self.formats, index, from, to);
        if !self.whole {
            self.book.sheets[index].cells.clear();
        }
        Ok(json!({"cells": cells, "window": window}))
    }

    fn load(&mut self, index: usize, from: u32, to: u32) -> Result<()> {
        let track = match self.sheets.entry(index) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let part = &self.book.sheets[index].part;
                let (part, packed) = zip::Package::open(&self.bytes)?.locate(part)?;
                entry.insert(Track {
                    part,
                    packed,
                    trail: Default::default(),
                    points: Vec::new(),
                })
            }
        };
        let data = self.bytes.get(track.part.clone());
        let data = data.context("A sheet is cut off.")?;
        let start = track.trail.before(from).map_or(0, |a| a.at);
        let text: Box<dyn Read> = if track.packed {
            Box::new(Flow::at(data, &mut track.points, start)?)
        } else {
            let data = data.get(start as usize..);
            Box::new(data.context("A sheet is cut off.")?.take(zip::PART))
        };
        let text = BufReader::with_capacity(64 * 1024, text);
        book::scan_rows(
            &mut self.book,
            index,
            &self.strings,
            text,
            (from, to),
            &mut track.trail,
        )?;
        if self.book.sheets[index].unsettled {
            // Something has to be calculated, which takes every cell.
            let (book, _, _, formats) = super::formatted(&self.bytes, |_| Some(book::Keep::All))?;
            self.cells = size(&book);
            (self.book, self.formats, self.whole) = (book, formats, true);
            (self.bytes, self.strings, self.sheets) = Default::default();
        }
        Ok(())
    }

    /// About how much memory this takes.
    pub fn weight(&self) -> usize {
        let points: usize = self.sheets.values().map(|t| t.points.len()).sum();
        self.bytes.len()
            + self.strings.iter().map(|s| s.len() + 32).sum::<usize>()
            + self.cells
            + self.formats.cells.len() * 48
            + points * (RING + size_of::<core::DecompressorOxide>())
    }
}

/// About how many bytes the cells of a book take, with their text. Text that
/// cells share is split between them.
fn size(book: &Book) -> usize {
    let text = |s: &Rc<str>| (s.len() + 32) / Rc::strong_count(s);
    let cell = |c: &book::Cell| {
        let value = match &c.val {
            book::Val::Str(s) | book::Val::Err(s) => text(s),
            _ => 0,
        };
        let formula = match &c.formula {
            Some(book::Formula::Own(s) | book::Formula::Array(s, _)) => text(s),
            _ => 0,
        };
        // With its place in the tree.
        size_of::<book::Cell>() + 40 + value + formula + c.raw.as_ref().map_or(0, text)
    };
    let cells = book.sheets.iter().flat_map(|s| s.cells.values());
    cells.map(cell).sum()
}

/// Drops what a partial reading left, so that rows can be read afresh.
fn forget(sheet: &mut book::Sheet) {
    sheet.cells.clear();
    sheet.merges.clear();
    sheet.arrays.clear();
    sheet.col_styles.clear();
    sheet.row_styles.clear();
    sheet.shared.clear();
}

/// The farthest back that packed data refers to.
const RING: usize = 32 * 1024;
/// Unpacked bytes between two points.
const SPACING: u64 = 2 * 1024 * 1024;

/// The state of unpacking at one place, from which it can go on.
#[derive(Clone)]
struct Point {
    /// Bytes read and written so far.
    read: usize,
    written: u64,
    state: Box<core::DecompressorOxide>,
    ring: Box<[u8]>,
}

/// Unpacks a deflated part from the middle.
struct Flow<'a> {
    data: &'a [u8],
    points: &'a mut Vec<Point>,
    now: Point,
    /// Unpacked bytes in the ring that nobody has taken yet.
    ready: Range<usize>,
    done: bool,
}

impl<'a> Flow<'a> {
    fn at(data: &'a [u8], points: &'a mut Vec<Point>, start: u64) -> Result<Self> {
        let next = points.partition_point(|p| p.written <= start);
        let now = match next.checked_sub(1) {
            Some(i) => points[i].clone(),
            None => Point {
                read: 0,
                written: 0,
                state: Default::default(),
                ring: vec![0; RING].into(),
            },
        };
        let skip = start - now.written;
        let mut flow = Self {
            data,
            points,
            now,
            ready: 0..0,
            done: false,
        };
        let skipped = io::copy(&mut flow.by_ref().take(skip), &mut io::sink())?;
        ensure!(skipped == skip, "A sheet is cut off.");
        Ok(flow)
    }

    fn fill(&mut self) -> io::Result<()> {
        let now = &mut self.now;
        let last = self.points.last().map_or(0, |p| p.written);
        if now.written >= last + SPACING {
            self.points.push(now.clone());
        }
        let at = now.written as usize % RING;
        let (status, read, written) =
            core::decompress(&mut now.state, &self.data[now.read..], &mut now.ring, at, 0);
        now.read += read;
        now.written += written as u64;
        self.ready = at..at + written;
        self.done = status == TINFLStatus::Done;
        if now.written > zip::PART || !self.done && status != TINFLStatus::HasMoreOutput {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "A sheet is damaged.",
            ));
        }
        Ok(())
    }
}

impl Read for Flow<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.ready.is_empty() && !self.done {
            self.fill()?;
        }
        let n = out.len().min(self.ready.len());
        out[..n].copy_from_slice(&self.now.ring[self.ready.start..][..n]);
        self.ready.start += n;
        Ok(n)
    }
}
