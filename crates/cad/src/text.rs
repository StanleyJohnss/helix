//! Lettering from the fonts that come with macOS. Its size is the height of
//! a capital letter, which is what a drawing gives.
use crate::sketch::{Curve, Loop, P, Sketch};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};
use ttf_parser::{Face, OutlineBuilder, name_id};

const LETTERS: usize = 500;

type Font = Arc<(Vec<u8>, u32)>;

fn plain(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn folders() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = [
        "/System/Library/Fonts",
        "/System/Library/Fonts/Supplemental",
        "/Library/Fonts",
    ]
    .map(Into::into)
    .into();
    if let Some(home) = std::env::var_os("HOME") {
        out.push(PathBuf::from(home).join("Library/Fonts"));
    }
    out
}

/// By full name ("Helvetica Bold") or by family, then its regular face.
fn font(name: &str) -> Result<Font> {
    static KNOWN: OnceLock<Mutex<HashMap<String, Font>>> = OnceLock::new();
    let wanted = plain(name);
    ensure!(!wanted.is_empty(), "Name a font.");
    let known = KNOWN.get_or_init(Mutex::default);
    if let Some(font) = crate::lock_cache(known).get(&wanted) {
        return Ok(font.clone());
    }
    let mut family = None;
    let mut files = vec![];
    for folder in folders() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            let stem = path.file_stem().map(|s| plain(&s.to_string_lossy()));
            let kind = path.extension().map(|e| e.to_ascii_lowercase());
            let font = kind.is_some_and(|e| e == "ttf" || e == "ttc" || e == "otf");
            // A file is named after its family or its full name.
            if let Some(stem) = stem.filter(|s| font && !s.is_empty() && wanted.starts_with(s)) {
                files.push((std::cmp::Reverse(stem.len()), path));
            }
        }
    }
    files.sort();
    for (_, path) in files {
        let Ok(data) = std::fs::read(&path) else {
            continue;
        };
        for i in 0..ttf_parser::fonts_in_collection(&data).unwrap_or(1) {
            let Ok(face) = Face::parse(&data, i) else {
                continue;
            };
            let is = |id| {
                face.names()
                    .into_iter()
                    .filter(|n| n.name_id == id)
                    .map(|n| {
                        // Old Mac fonts keep their names in Mac Roman.
                        n.to_string()
                            .unwrap_or_else(|| String::from_utf8_lossy(n.name).into_owned())
                    })
                    .any(|n| plain(&n) == wanted)
            };
            let full = is(name_id::FULL_NAME);
            if full || (family.is_none() && face.is_regular() && is(name_id::FAMILY)) {
                let found: Font = Arc::new((data.clone(), i));
                if full {
                    crate::lock_cache(known).insert(wanted, found.clone());
                    return Ok(found);
                }
                family = Some(found);
            }
        }
    }
    let found = family.with_context(|| {
        format!(
            "The font \"{name}\" is not on this Mac. Helvetica, Helvetica Bold, Avenir Next, \
             Menlo and Arial usually are."
        )
    })?;
    crate::lock_cache(known).insert(wanted, found.clone());
    Ok(found)
}

struct Pen {
    loops: Vec<Loop>,
    at: P,
    scale: f64,
    shift: P,
    tolerance: f64,
}

impl Pen {
    fn place(&self, x: f32, y: f32) -> P {
        [
            f64::from(x) * self.scale + self.shift[0],
            f64::from(y) * self.scale + self.shift[1],
        ]
    }

    /// `way` gives the curve's points for 0 to 1; `bend` is how far its
    /// control points stand from a straight line.
    fn curve(&mut self, end: P, bend: f64, way: impl Fn(f64) -> P) {
        let n = ((bend / self.tolerance).sqrt().ceil() as usize).clamp(2, 24);
        let Some(l) = self.loops.last_mut() else {
            return;
        };
        for k in 0..n {
            l.push(way(k as f64 / n as f64), Curve::Free);
        }
        self.at = end;
    }
}

impl OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.loops.push(Loop::default());
        self.at = self.place(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let from = self.at;
        self.at = self.place(x, y);
        if let Some(l) = self.loops.last_mut() {
            l.push(from, Curve::Line);
        }
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, b, c) = (self.at, self.place(x1, y1), self.place(x, y));
        let bend = [0, 1].map(|i| a[i] - 2.0 * b[i] + c[i]);
        self.curve(c, bend[0].hypot(bend[1]) / 4.0, |t| {
            let u = 1.0 - t;
            [0, 1].map(|i| u * u * a[i] + 2.0 * u * t * b[i] + t * t * c[i])
        });
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b) = (self.at, self.place(x1, y1));
        let (c, d) = (self.place(x2, y2), self.place(x, y));
        let bend = |p: P, q: P, r: P| (p[0] - 2.0 * q[0] + r[0]).hypot(p[1] - 2.0 * q[1] + r[1]);
        self.curve(d, bend(a, b, c).max(bend(b, c, d)) * 0.75, |t| {
            let u = 1.0 - t;
            [0, 1].map(|i| {
                u * u * u * a[i]
                    + 3.0 * u * u * t * b[i]
                    + 3.0 * u * t * t * c[i]
                    + t * t * t * d[i]
            })
        });
    }

    fn close(&mut self) {
        // A last straight edge back to the first point.
        let at = self.at;
        if let Some(l) = self.loops.last_mut() {
            l.push(at, Curve::Line);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Lines of `text`, the block centered on the origin; `align` is about the
/// lines, and for left and right the block starts or ends at x = 0.
pub fn text(text: &str, size: f64, name: &str, align: Align, tolerance: f64) -> Result<Sketch> {
    ensure!(
        text.chars().count() <= LETTERS,
        "A text can have {LETTERS} letters."
    );
    let font = font(name)?;
    let face = Face::parse(&font.0, font.1).context("The font cannot be read.")?;
    let capital = face
        .capital_height()
        .filter(|h| *h > 0)
        .map_or(f64::from(face.units_per_em()) * 0.7, f64::from);
    let scale = size / capital;
    let lines: Vec<&str> = text.split('\n').collect();
    let pitch = size * 1.6;
    let mut out = Sketch::default();
    for (row, line) in lines.iter().enumerate() {
        let mut glyphs = vec![];
        let mut width = 0.0;
        for c in line.chars() {
            let Some(id) = face.glyph_index(c) else {
                bail!("The font {name} has no letter \"{c}\".");
            };
            glyphs.push((id, width));
            width += f64::from(face.glyph_hor_advance(id).unwrap_or(0)) * scale;
        }
        let start = match align {
            Align::Left => 0.0,
            Align::Center => -width / 2.0,
            Align::Right => -width,
        };
        let y = (lines.len() - 1) as f64 * pitch / 2.0 - row as f64 * pitch - size / 2.0;
        for (id, x) in glyphs {
            let mut pen = Pen {
                loops: vec![],
                at: [0.0; 2],
                scale,
                shift: [start + x, y],
                tolerance,
            };
            if face.outline_glyph(id, &mut pen).is_none() {
                continue;
            }
            let mut glyph = Sketch { loops: pen.loops };
            // TrueType draws material clockwise.
            if glyph.area() < 0.0 {
                glyph.loops = glyph.loops.iter().map(Loop::reversed).collect();
            }
            out.loops.extend(glyph.loops);
        }
    }
    let out = out.tidy().resolved()?;
    ensure!(!out.is_empty(), "The text has no visible letters.");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_letters_at_the_height_of_a_capital() {
        let h = text("H", 10.0, "Helvetica", Align::Center, 0.02).unwrap();
        let [a, b] = h.bounds().unwrap();
        assert!((a[1] + 5.0).abs() < 0.2 && (b[1] - 5.0).abs() < 0.2);
        assert!(h.area() > 15.0 && h.area() < 45.0);
        // An O has a hole, and Cyrillic letters are there.
        let o = text("O", 10.0, "Helvetica Bold", Align::Left, 0.02).unwrap();
        assert_eq!(o.loops.len(), 2);
        assert!(text("Привет\nHelix", 5.0, "Helvetica", Align::Left, 0.02).is_ok());
        assert!(text("a", 5.0, "No Such Font", Align::Left, 0.02).is_err());
    }
}
