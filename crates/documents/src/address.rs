//! `helix-doc:///path#location`. A location is the part Astra writes by hand,
//! so parsing accepts plain or percent-encoded text.
use anyhow::{Context, Result, ensure};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use std::{
    fmt,
    path::{Path, PathBuf},
};

const PATH: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'(')
    .add(b')')
    .add(b'[')
    .add(b']')
    .add(b'\\')
    .add(b'^')
    .add(b'|');
const PART: &AsciiSet = &PATH.add(b'&').add(b'=').add(b'+');

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Word text outside the body. See `word::side` for how each is numbered.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Header,
    Footer,
    Note,
}

impl Part {
    pub fn name(self) -> &'static str {
        match self {
            Part::Header => "header",
            Part::Footer => "footer",
            Part::Note => "note",
        }
    }
}

/// Every index counts from 1. Ranges include both ends.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Page(usize, Option<Rect>),
    Block(usize, usize, Option<(usize, usize)>),
    /// Which part, its number, a block in it (0 is all of it) and a cell.
    Part(Part, usize, usize, Option<(usize, usize)>),
    /// Sheet name and first and last corner as (row, column).
    Cells(String, (usize, usize), (usize, usize)),
    Slide(usize, Option<u32>),
    Line(usize, usize),
    Area(Rect),
    Solid(Solid),
    Whole,
}

/// A place in a 3D model. At least one field is set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Solid {
    pub part: Option<String>,
    /// A face of `part`, such as `lid.top`.
    pub face: Option<String>,
    pub param: Option<String>,
    /// A named view, or `az,el` in degrees, for looking at it.
    pub view: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    pub place: Place,
    pub text: Option<String>,
}

pub struct Link {
    pub path: PathBuf,
    pub at: Option<Location>,
}

impl Location {
    pub fn parse(source: &str) -> Result<Self> {
        let mut place = None;
        let (mut rect, mut cell, mut shape, mut text) = (None, None, None, None);
        let mut side = None;
        let mut solid = Solid::default();
        for part in source
            .trim()
            .trim_start_matches('#')
            .split('&')
            .filter(|p| !p.is_empty())
        {
            let (key, value) = part.split_once('=').context(EXPECTED)?;
            let value = percent_decode_str(value).decode_utf8()?.into_owned();
            match key.trim() {
                "page" => place = Some(Place::Page(range(&value)?.0, None)),
                "p" => {
                    let (a, b) = range(&value)?;
                    place = Some(Place::Block(a, b, None));
                }
                "header" => side = Some((Part::Header, index(&value)?)),
                "footer" => side = Some((Part::Footer, index(&value)?)),
                "note" => side = Some((Part::Note, index(&value)?)),
                "slide" => place = Some(Place::Slide(range(&value)?.0, None)),
                "line" => {
                    let (a, b) = range(&value)?;
                    place = Some(Place::Line(a, b));
                }
                "cells" => place = Some(cells(&value)?),
                "rect" => rect = Some(rectangle(&value)?),
                "cell" => {
                    let (r, c) = value.split_once(',').context("Use cell=row,column.")?;
                    cell = Some((index(r)?, index(c)?));
                }
                "shape" => shape = Some(value.trim().parse().context("Use shape=ID.")?),
                "part" => solid.part = Some(named(value)?),
                "face" => solid.face = Some(named(value)?),
                "param" => solid.param = Some(named(value)?),
                "view" => {
                    let value = value.trim().to_ascii_lowercase();
                    helix_cad_schema::Camera::parse(&value).context(
                        "Use view=iso, front, right, back, left, top, bottom or az,el in degrees.",
                    )?;
                    solid.view = Some(value);
                }
                "text" => text = Some(value),
                _ => anyhow::bail!(EXPECTED),
            }
        }
        let place = match place {
            Some(Place::Page(page, _)) => Place::Page(page, rect),
            Some(Place::Block(a, b, _)) => Place::Block(a, b, cell),
            Some(Place::Slide(slide, _)) => Place::Slide(slide, shape),
            Some(other) => other,
            None if solid != Solid::default() => {
                ensure!(
                    solid.face.is_none() || solid.part.is_some(),
                    "Name the part of this face: part=lid&face=lid.top."
                );
                Place::Solid(solid)
            }
            None => rect.map_or(Place::Whole, Place::Area),
        };
        let place = match (side, place) {
            (None, place) => place,
            (Some((part, n)), Place::Whole) if cell.is_none() => Place::Part(part, n, 0, None),
            (Some((part, n)), Place::Block(a, b, cell)) if a == b => Place::Part(part, n, a, cell),
            _ => anyhow::bail!("Use a place such as header=1&p=2 or note=3."),
        };
        ensure!(place != Place::Whole || text.is_some(), EXPECTED);
        Ok(Self { place, text })
    }
}

const EXPECTED: &str = "Expected a location such as page=3, p=12, cells=Sheet1!B2:D5, slide=2, line=10-20, part=lid or param=wall.";

impl From<Place> for Location {
    fn from(place: Place) -> Self {
        Self { place, text: None }
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let span = |a: &usize, b: &usize| {
            if a == b {
                a.to_string()
            } else {
                format!("{a}-{b}")
            }
        };
        let rect = |r: &Rect| {
            [r.x, r.y, r.w, r.h]
                .map(|v| {
                    format!("{:.4}", v)
                        .trim_end_matches('0')
                        .trim_end_matches('.')
                        .to_owned()
                })
                .join(",")
        };
        let mut joint = "&";
        match &self.place {
            Place::Page(page, None) => write!(f, "page={page}")?,
            Place::Page(page, Some(r)) => write!(f, "page={page}&rect={}", rect(r))?,
            Place::Block(a, b, None) => write!(f, "p={}", span(a, b))?,
            Place::Block(a, b, Some((row, column))) => {
                write!(f, "p={}&cell={row},{column}", span(a, b))?
            }
            Place::Part(part, n, block, cell) => {
                write!(f, "{}={n}", part.name())?;
                if *block > 0 {
                    write!(f, "&p={block}")?;
                }
                if let Some((row, column)) = cell {
                    write!(f, "&cell={row},{column}")?;
                }
            }
            Place::Cells(sheet, a, b) => {
                let sheet = utf8_percent_encode(sheet, PART);
                write!(f, "cells={sheet}!{}", name(*a))?;
                if a != b {
                    write!(f, ":{}", name(*b))?;
                }
            }
            Place::Slide(slide, None) => write!(f, "slide={slide}")?,
            Place::Slide(slide, Some(shape)) => write!(f, "slide={slide}&shape={shape}")?,
            Place::Line(a, b) => write!(f, "line={}", span(a, b))?,
            Place::Area(r) => write!(f, "rect={}", rect(r))?,
            Place::Solid(solid) => {
                let fields = [
                    ("part", &solid.part),
                    ("face", &solid.face),
                    ("param", &solid.param),
                    ("view", &solid.view),
                ];
                let set = fields.iter().filter_map(|(k, v)| Some((k, v.as_ref()?)));
                for (i, (key, value)) in set.enumerate() {
                    let joint = if i == 0 { "" } else { "&" };
                    write!(f, "{joint}{key}={}", utf8_percent_encode(value, PART))?;
                }
            }
            Place::Whole => joint = "",
        }
        if let Some(text) = &self.text {
            write!(f, "{joint}text={}", utf8_percent_encode(text, PART))?;
        }
        Ok(())
    }
}

impl Link {
    pub fn parse(source: &str) -> Result<Self> {
        let rest = source
            .strip_prefix("helix-doc://")
            .context("Not a document link")?;
        let (path, at) = rest
            .split_once('#')
            .map_or((rest, None), |(p, a)| (p, Some(a)));
        let path = PathBuf::from(percent_decode_str(path).decode_utf8()?.into_owned());
        ensure!(path.is_absolute(), "A document link needs an absolute path");
        let at = at
            .filter(|a| !a.is_empty())
            .map(Location::parse)
            .transpose()?;
        Ok(Self { path, at })
    }
}

pub fn link(path: &Path, at: Option<&str>) -> String {
    let path = path.to_string_lossy();
    let base = format!("helix-doc://{}", utf8_percent_encode(&path, PATH));
    match at {
        Some(at) => format!(
            "{base}#{}",
            at.replace(' ', "%20")
                .replace(')', "%29")
                .replace('(', "%28")
        ),
        None => base,
    }
}

/// `(2, 28)` is `AB2`.
pub fn name((row, column): (usize, usize)) -> String {
    format!("{}{row}", letters(column))
}

pub fn letters(mut column: usize) -> String {
    let mut out = Vec::new();
    while column > 0 {
        out.push(b'A' + ((column - 1) % 26) as u8);
        column = (column - 1) / 26;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

pub fn cell(name: &str) -> Option<(usize, usize)> {
    let name = name.trim().replace('$', "");
    let split = name.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = name.split_at(split);
    if letters.is_empty() || letters.len() > 3 || !letters.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return None;
    }
    let column = letters.bytes().fold(0, |n, b| {
        n * 26 + (b.to_ascii_uppercase() - b'A') as usize + 1
    });
    let row: usize = digits.parse().ok()?;
    ((1..=1_048_576).contains(&row) && column <= 16_384).then_some((row, column))
}

fn index(value: &str) -> Result<usize> {
    let value: usize = value.trim().parse().context(EXPECTED)?;
    ensure!(value > 0, "Places are counted from 1.");
    Ok(value)
}

fn named(value: String) -> Result<String> {
    ensure!(!value.trim().is_empty(), EXPECTED);
    Ok(value)
}

fn range(value: &str) -> Result<(usize, usize)> {
    let (a, b) = value.split_once('-').unwrap_or((value, value));
    let (a, b) = (index(a)?, index(b)?);
    Ok((a.min(b), a.max(b)))
}

fn rectangle(value: &str) -> Result<Rect> {
    let parts = value
        .split(',')
        .map(|p| p.trim().parse::<f64>())
        .collect::<Result<Vec<_>, _>>()
        .context("Use rect=x,y,width,height as fractions of the page.")?;
    let [x, y, w, h] = parts[..] else {
        anyhow::bail!("Use rect=x,y,width,height as fractions of the page.")
    };
    ensure!(
        [x, y, w, h]
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v)),
        "A rectangle uses fractions between 0 and 1."
    );
    Ok(Rect { x, y, w, h })
}

/// One end of a run of whole rows or columns.
fn edge(value: &str, last: bool) -> Option<(usize, usize)> {
    let value = value.strip_prefix('$').unwrap_or(value);
    if value.bytes().all(|b| b.is_ascii_digit()) {
        let row = cell(&format!("A{value}"))?.0;
        Some((row, if last { 16_384 } else { 1 }))
    } else if value.bytes().all(|b| b.is_ascii_alphabetic()) {
        let col = cell(&format!("{value}1"))?.1;
        Some((if last { 1_048_576 } else { 1 }, col))
    } else {
        None
    }
}

fn cells(value: &str) -> Result<Place> {
    let (sheet, area) = value.rsplit_once('!').unwrap_or(("", value));
    // Generated locations use the literal sheet name. Only Excel's quoted
    // spelling doubles apostrophes to escape them.
    let sheet = match sheet.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        Some(quoted) => quoted.replace("''", "'"),
        None => sheet.to_owned(),
    };
    let (a, b) = area.split_once(':').unwrap_or((area, area));
    // `5:7` is whole rows and `C:D` whole columns.
    let whole = |a: &str, b: &str| {
        area.contains(':')
            .then(|| Some((edge(a, false)?, edge(b, true)?)))?
    };
    let (a, b) = match whole(a, b) {
        Some(found) => found,
        None => (cell(a).context(EXPECTED)?, cell(b).context(EXPECTED)?),
    };
    Ok(Place::Cells(
        sheet,
        (a.0.min(b.0), a.1.min(b.1)),
        (a.0.max(b.0), a.1.max(b.1)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations_survive_a_round_trip() {
        for source in [
            "page=3",
            "page=3&rect=0.1,0.2,0.5,0.1",
            "p=12-15",
            "p=12&cell=2,3",
            "cells=Q1%20plan!B2:AB5",
            "slide=3&shape=5",
            "header=1&p=2&cell=1,2",
            "note=3",
            "line=10-20",
            "rect=0,0,1,0.5",
            "part=lid&face=lid.top~2",
            "param=wall",
            "part=lid&view=30,20",
            "page=2&text=a%26b",
            "text=only%20words",
        ] {
            assert_eq!(Location::parse(source).unwrap().to_string(), source);
        }
        assert_eq!(
            Location::parse("cells='It''s'!D5:B2").unwrap().place,
            Place::Cells("It's".into(), (2, 2), (5, 4))
        );
        for bad in [
            "",
            "page=0",
            "p=x",
            "cells=Sheet1!",
            "rect=0,0,2,1",
            "foo=1",
            "face=lid.top",
            "part=",
            "view=side",
        ] {
            assert!(Location::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn links_keep_unusual_paths() {
        let path = Path::new("/tmp/Отчёт (1) #2 100%.pdf");
        let link = Link::parse(&link(path, Some("page=3"))).unwrap();
        assert_eq!(link.path, path);
        assert_eq!(link.at.unwrap().place, Place::Page(3, None));
        assert!(Link::parse("helix-doc://relative.pdf").is_err());
    }
}
