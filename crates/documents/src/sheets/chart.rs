//! Charts anchored on a sheet. Values come from the cells a series names, so
//! they are never older than the sheet. The cache is used when that fails.
use super::{
    book::{self, Book, Keep, Rect, Sheet, Source, Val},
    format,
    formula::{self, Node},
    xml,
};
use anyhow::Result;
use serde_json::{Map, Value, json};

const POINTS: usize = 10_000;
const CHARTS: usize = 64;
const EMU: f64 = 12_700.0;

struct Data {
    reference: Option<(usize, Rect)>,
    cache: Vec<Option<String>>,
    code: String,
}

struct Chart {
    kind: &'static str,
    title: Option<Data>,
    anchor: Anchor,
    labels: Option<Data>,
    series: Vec<(Option<Data>, Option<Data>)>,
}

fn data(book: &Book, node: Option<&xml::Node>) -> Option<Data> {
    let node = node?;
    let source = node.children.iter().find(|c| {
        matches!(
            c.name.as_str(),
            "strRef" | "numRef" | "strLit" | "numLit" | "multiLvlStrRef"
        )
    });
    let Some(source) = source else {
        let literal = node.child("v")?.text.clone();
        return Some(Data {
            reference: None,
            cache: vec![Some(literal)],
            code: String::new(),
        });
    };
    let reference = source
        .child("f")
        .and_then(|f| match formula::parse(&f.text) {
            Ok(Node::Ref(r)) => {
                let sheet = book.sheet_index(r.sheet.as_deref()?)?;
                let a = (r.a.row?.0, r.a.col?.0);
                let b = r.b.unwrap_or(r.a);
                let rect = Rect::new(a, (b.row?.0, b.col?.0));
                (rect.size() <= POINTS as u64).then_some((sheet, rect))
            }
            _ => None,
        });
    let cache = source
        .children
        .iter()
        .find(|c| matches!(c.name.as_str(), "strCache" | "numCache"))
        .unwrap_or(source);
    let mut points: Vec<Option<String>> = Vec::new();
    let mut found = Vec::new();
    cache.find("pt", &mut found);
    for (n, pt) in found.into_iter().take(POINTS).enumerate() {
        let at = pt
            .attr("idx")
            .and_then(|v| v.parse().ok())
            .unwrap_or(n)
            .min(POINTS - 1);
        if points.len() <= at {
            points.resize(at + 1, None);
        }
        points[at] = pt.child("v").map(|v| v.text.clone());
    }
    Some(Data {
        reference,
        cache: points,
        code: cache
            .child("formatCode")
            .map_or_else(String::new, |f| f.text.clone()),
    })
}

fn title(book: &Book, chart: &xml::Node) -> Option<Data> {
    let tx = chart.path(&["title", "tx"])?;
    if let Some(rich) = tx.child("rich") {
        let text: Vec<String> = rich
            .all("p")
            .map(|p| {
                let mut runs = Vec::new();
                p.find("t", &mut runs);
                runs.iter().map(|t| t.text.as_str()).collect()
            })
            .collect();
        return Some(Data {
            reference: None,
            cache: vec![Some(text.join(" "))],
            code: String::new(),
        });
    }
    data(book, Some(tx))
}

fn parse(book: &Book, root: &xml::Node, anchor: Anchor) -> Option<Chart> {
    let chart = root.child("chart")?;
    let plot = chart.child("plotArea")?;
    let mut out = Chart {
        kind: "",
        title: title(book, chart),
        anchor,
        labels: None,
        series: Vec::new(),
    };
    for group in &plot.children {
        let kind = match group.name.as_str() {
            "barChart" | "bar3DChart" => match group.child("barDir").and_then(|d| d.attr("val")) {
                Some("bar") => "bar",
                _ => "column",
            },
            "lineChart" | "line3DChart" | "radarChart" | "stockChart" => "line",
            "areaChart" | "area3DChart" => "area",
            "pieChart" | "pie3DChart" | "doughnutChart" | "ofPieChart" => "pie",
            "scatterChart" | "bubbleChart" => "scatter",
            _ => continue,
        };
        if out.kind.is_empty() {
            out.kind = kind;
        }
        for series in group.all("ser").take(64) {
            let values = series.child("val").or_else(|| series.child("yVal"));
            let labels = series.child("cat").or_else(|| series.child("xVal"));
            if out.labels.is_none() {
                out.labels = data(book, labels);
            }
            out.series
                .push((data(book, series.child("tx")), data(book, values)));
        }
    }
    (!out.kind.is_empty()).then_some(out)
}

/// Position of an anchor point, in points from the top left of the sheet.
fn offset(sheet: &Sheet, node: &xml::Node) -> ((u32, u32), (f64, f64)) {
    let read = |name: &str| {
        node.child(name)
            .and_then(|n| n.text.trim().parse::<f64>().ok())
            .filter(|n| n.is_finite())
            .unwrap_or(0.0)
    };
    let (col, row) = (
        read("col").clamp(0.0, 16_383.0) as u32,
        read("row").clamp(0.0, 1_048_575.0) as u32,
    );
    // Default sizes, corrected by the columns and rows that differ.
    let width = sheet.default_width.unwrap_or(48.0);
    let height = sheet.default_height.unwrap_or(15.0);
    let x = f64::from(col) * width + sheet.widths.range(..=col).map(|w| w.1 - width).sum::<f64>();
    let y = f64::from(row) * height
        + sheet
            .heights
            .range(..=row)
            .map(|h| h.1 - height)
            .sum::<f64>();
    (
        (row + 1, col + 1),
        (x + read("colOff") / EMU, y + read("rowOff") / EMU),
    )
}

/// The cell a chart starts in, and its box in points.
type Anchor = (Option<String>, [f64; 4]);

fn anchors(sheet: &Sheet, drawing: &xml::Node) -> Vec<(String, Anchor)> {
    let emu = |node: Option<&xml::Node>, name: &str| {
        node.and_then(|n| n.attr(name))
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|n| n.is_finite())
            .unwrap_or(0.0)
            / EMU
    };
    let mut out = Vec::new();
    for anchor in &drawing.children {
        let mut charts = Vec::new();
        anchor.find("chart", &mut charts);
        let Some(rel) = charts.first().and_then(|c| c.rel()) else {
            continue;
        };
        let from = anchor.child("from").map(|f| offset(sheet, f));
        let size = anchor.child("ext");
        let (x, y) = match (from, anchor.child("pos")) {
            (Some((_, at)), _) => at,
            (None, pos) => (emu(pos, "x"), emu(pos, "y")),
        };
        let (w, h) = match anchor.child("to") {
            Some(to) => {
                let (_, end) = offset(sheet, to);
                (end.0 - x, end.1 - y)
            }
            None => (emu(size, "cx"), emu(size, "cy")),
        };
        let at = from.map(|(cell, _)| book::cell_name(cell.0, cell.1));
        let round = |v: f64| (v * 100.0).round() / 100.0;
        out.push((
            rel.to_owned(),
            (at, [x, y, w.max(0.0), h.max(0.0)].map(round)),
        ));
    }
    out
}

fn resolved(book: &Book, data: &Data) -> Vec<(Option<f64>, String)> {
    if let Some((sheet, rect)) = data.reference {
        let cells = &book.sheets[sheet].cells;
        let mut out = Vec::new();
        for r in rect.r1..=rect.r2 {
            for c in rect.c1..=rect.c2 {
                out.push(cells.get(&(r, c)).map_or((None, String::new()), |cell| {
                    let number = match cell.val {
                        Val::Num(n) if !cell.stale => Some(n),
                        _ => None,
                    };
                    (number, book.display(cell))
                }));
            }
        }
        return out;
    }
    data.cache
        .iter()
        .map(|v| {
            let text = v.clone().unwrap_or_default();
            let number = text.trim().parse::<f64>().ok().filter(|n| n.is_finite());
            let shown = match number {
                Some(n) if !data.code.is_empty() => format::number(n, &data.code, book.date1904),
                Some(n) => format::general(n),
                None => text,
            };
            (number, shown)
        })
        .collect()
}

/// Charts per sheet. `full` means `book` already holds every cell.
pub fn read(bytes: &[u8], book: &Book, source: &mut Source, full: bool) -> Result<Vec<Vec<Value>>> {
    let mut found: Vec<Vec<Chart>> = Vec::new();
    let mut total = 0;
    for sheet in &book.sheets {
        let mut charts = Vec::new();
        if let Some(path) = sheet.drawing.as_ref().filter(|p| source.package.has(p)) {
            let drawing = xml::parse(&source.package.read(path)?)?;
            let links = book::rels(&mut source.package, path)?;
            for (rel, anchor) in anchors(sheet, &drawing) {
                let target = links.iter().find(|l| l.0 == rel);
                let Some(target) = target.filter(|t| source.package.has(&t.2)) else {
                    continue;
                };
                if total >= CHARTS {
                    break;
                }
                let root = xml::parse(&source.package.read(&target.2)?)?;
                if let Some(chart) = parse(book, &root, anchor) {
                    charts.push(chart);
                    total += 1;
                }
            }
        }
        found.push(charts);
    }
    // Load just the referenced cells when the book holds only the first rows.
    let other = if total > 0 && !full {
        let mut needed = vec![Vec::new(); book.sheets.len()];
        for chart in found.iter().flatten() {
            let all = chart
                .series
                .iter()
                .flat_map(|s| [&s.0, &s.1])
                .chain([&chart.title, &chart.labels]);
            for (sheet, rect) in all.flatten().filter_map(|d| d.reference) {
                needed[sheet].push(rect);
            }
        }
        let (mut other, mut from) = book::open(bytes)?;
        for (i, rects) in needed.into_iter().enumerate() {
            if !rects.is_empty() {
                book::scan(&mut other, &mut from, i, &Keep::Rects(rects))?;
            }
        }
        Some(other)
    } else {
        None
    };
    let cells = other.as_ref().unwrap_or(book);
    Ok(found
        .into_iter()
        .map(|charts| charts.into_iter().map(|c| json_of(cells, c)).collect())
        .collect())
}

fn json_of(book: &Book, chart: Chart) -> Value {
    let text = |data: &Option<Data>| -> Option<String> {
        let parts: Vec<String> = resolved(book, data.as_ref()?)
            .into_iter()
            .map(|p| p.1)
            .filter(|p| !p.is_empty())
            .collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    };
    let series: Vec<Value> = chart
        .series
        .iter()
        .enumerate()
        .map(|(i, (name, values))| {
            let values: Vec<Option<f64>> = values
                .as_ref()
                .map(|v| resolved(book, v).into_iter().map(|p| p.0).collect())
                .unwrap_or_default();
            json!({
                "name": text(name).unwrap_or_else(|| format!("Series {}", i + 1)),
                "values": values,
            })
        })
        .collect();
    let mut labels: Vec<String> = chart
        .labels
        .as_ref()
        .map(|l| resolved(book, l).into_iter().map(|p| p.1).collect())
        .unwrap_or_default();
    if labels.is_empty() {
        let longest = series
            .iter()
            .filter_map(|s| s["values"].as_array().map(Vec::len))
            .max()
            .unwrap_or(0);
        labels = (1..=longest).map(|i| i.to_string()).collect();
    }
    let mut out = Map::new();
    out.insert("type".into(), json!(chart.kind));
    if let Some(title) = text(&chart.title) {
        out.insert("title".into(), json!(title));
    }
    let (at, [x, y, w, h]) = chart.anchor;
    if let Some(at) = at {
        out.insert("at".into(), json!(at));
    }
    for (key, value) in [("x", x), ("y", y), ("w", w), ("h", h)] {
        out.insert(key.into(), json!(value));
    }
    out.insert("labels".into(), json!(labels));
    out.insert("series".into(), json!(series));
    Value::Object(out)
}
