//! Conditional formats, resolved into the fill and font of the cells they
//! reach. A rule that can't be worked out leaves its cells as they are.
use super::{
    book::{Book, COLS, ROWS, Rect, Val},
    eval::{Context, Engine, V},
    formula::{self, Node},
    funcs, styles,
    zip::Package,
};
use anyhow::{Result, ensure};
use quick_xml::{Reader, events::Event};
use serde_json::{Map, Value, json};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap, HashSet},
    rc::Rc,
};

const RULES: usize = 1_000;
/// Cells looked at across all rules.
const CELLS: u64 = 2_000_000;
/// Looks added to those of styles.xml.
const LOOKS: usize = 4_096;
/// Shades between two stops of a color scale.
const SHADES: f64 = 32.0;

/// A threshold of a color scale.
struct Stop {
    kind: String,
    value: Option<Node>,
    color: u32,
}

enum Test {
    /// `cellIs`: the operator and its one or two operands.
    Value(String, Vec<Node>),
    Formula(Node),
    Scale(Vec<Stop>),
    Top {
        rank: f64,
        percent: bool,
        bottom: bool,
    },
    Average {
        above: bool,
        equal: bool,
        deviations: f64,
    },
    Repeat(bool),
}

pub struct Rule {
    ranges: Rc<[Rect]>,
    /// The cell relative references in the rule are written for.
    anchor: (u32, u32),
    priority: i64,
    stop: bool,
    look: Option<usize>,
    test: Test,
}

fn tree(e: &xml_lite::Element, theme: &[u32], ranges: &Rc<[Rect]>) -> Option<Rule> {
    let anchor = ranges
        .iter()
        .fold((ROWS, COLS), |a, r| (a.0.min(r.r1), a.1.min(r.c1)));
    let flag = |name: &str| matches!(e.attr(name), Some("1" | "true"));
    let parse = |text: &str| formula::parse(text).ok();
    let formulas = || -> Option<Vec<Node>> { e.all("formula").map(|f| parse(&f.text)).collect() };
    let test = match e.attr("type")? {
        "cellIs" => Test::Value(e.attr("operator")?.to_owned(), formulas()?),
        "colorScale" => {
            let scale = e.all("colorScale").next()?;
            let colors = scale.all("color").map(|c| {
                let color = styles::color_of(|name| c.attr(name), theme)?;
                u32::from_str_radix(color.trim_start_matches('#'), 16).ok()
            });
            let stops: Option<Vec<Stop>> = scale
                .all("cfvo")
                .zip(colors)
                .map(|(v, color)| {
                    Some(Stop {
                        kind: v.attr("type")?.to_owned(),
                        value: v.attr("val").and_then(parse),
                        color: color?,
                    })
                })
                .collect();
            Test::Scale(stops.filter(|s| (2..=3).contains(&s.len()))?)
        }
        "top10" => Test::Top {
            rank: e.attr("rank")?.parse().ok()?,
            percent: flag("percent"),
            bottom: flag("bottom"),
        },
        "aboveAverage" => Test::Average {
            above: !matches!(e.attr("aboveAverage"), Some("0" | "false")),
            equal: flag("equalAverage"),
            deviations: e.attr("stdDev").and_then(|v| v.parse().ok()).unwrap_or(0.0),
        },
        "duplicateValues" => Test::Repeat(true),
        "uniqueValues" => Test::Repeat(false),
        // Text, blank, error and date rules carry their condition as a formula.
        "expression" | "containsText" | "notContainsText" | "beginsWith" | "endsWith"
        | "containsBlanks" | "notContainsBlanks" | "containsErrors" | "notContainsErrors"
        | "timePeriod" => Test::Formula(formulas()?.into_iter().next()?),
        _ => return None,
    };
    let look = e.attr("dxfId").and_then(|v| v.parse().ok());
    if look.is_none() && !matches!(test, Test::Scale(_)) {
        return None;
    }
    Some(Rule {
        ranges: ranges.clone(),
        anchor,
        priority: e.attr("priority").and_then(|v| v.parse().ok()).unwrap_or(0),
        stop: flag("stopIfTrue"),
        look,
        test,
    })
}

/// A small tree of the elements inside `conditionalFormatting`.
mod xml_lite {
    use super::super::xml;

    #[derive(Default)]
    pub struct Element {
        pub name: String,
        pub attrs: Vec<(String, String)>,
        pub children: Vec<Element>,
        pub text: String,
    }

    impl Element {
        pub fn attr(&self, name: &str) -> Option<&str> {
            let found = self.attrs.iter().find(|a| a.0 == name);
            found.map(|a| a.1.as_str())
        }

        pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
            self.children.iter().filter(move |c| c.name == name)
        }

        pub fn start(e: &quick_xml::events::BytesStart) -> Self {
            Element {
                name: e.local_name().as_ref().to_owned(),
                attrs: xml::attrs(e),
                ..Element::default()
            }
        }
    }
}

/// The rules of one worksheet, strongest first. They follow the cell data, so
/// only that tail is parsed.
pub fn read(package: &mut Package, part: &str, theme: &[u32]) -> Result<Vec<Rule>> {
    let bytes = package.read(part)?;
    let needle = b"conditionalFormatting";
    let Some(found) = bytes.windows(needle.len()).position(|w| w == needle) else {
        return Ok(Vec::new());
    };
    // Back to the `<` of that tag, past any prefix.
    let start = bytes[..found].iter().rposition(|b| *b == b'<').unwrap_or(0);
    let mut reader = Reader::from_reader(&bytes[start..]);
    reader.config_mut().check_end_names = false;
    reader.config_mut().allow_unmatched_ends = true;
    let mut rules = Vec::new();
    let mut stack: Vec<xml_lite::Element> = Vec::new();
    let mut buffer = Vec::new();
    let mut elements = 0;
    loop {
        buffer.clear();
        let done = match reader.read_event_into(&mut buffer)? {
            Event::Start(e) => {
                let element = xml_lite::Element::start(&e);
                if element.name == "extLst" && stack.is_empty() {
                    break;
                }
                if !stack.is_empty() || element.name == "conditionalFormatting" {
                    ensure!(
                        stack.len() < 8,
                        "A conditional format is nested too deeply."
                    );
                    stack.push(element);
                }
                None
            }
            Event::Empty(e) => {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(xml_lite::Element::start(&e));
                }
                None
            }
            Event::Text(t) => {
                if let Some(element) = stack.last_mut() {
                    element.text.push_str(&t);
                }
                None
            }
            Event::GeneralRef(r) => {
                if let Some(element) = stack.last_mut() {
                    let name = format!("&{};", r.as_ref());
                    element.text.push_str(&quick_xml::escape::unescape(&name)?);
                }
                None
            }
            Event::End(_) => stack.pop(),
            Event::Eof => break,
            _ => None,
        };
        elements += 1;
        ensure!(
            elements < 200_000,
            "The sheet has too many conditional formats."
        );
        let Some(element) = done else { continue };
        if let Some(parent) = stack.last_mut() {
            parent.children.push(element);
            continue;
        }
        let ranges: Rc<[Rect]> = element
            .attr("sqref")
            .unwrap_or_default()
            .split_whitespace()
            .filter_map(Rect::parse)
            .take(1_000)
            .collect();
        if ranges.is_empty() {
            continue;
        }
        for rule in element.all("cfRule") {
            if rules.len() < RULES {
                rules.extend(tree(rule, theme, &ranges));
            }
        }
    }
    rules.sort_by_key(|r| r.priority);
    Ok(rules)
}

/// The cells the rules of `sheet` look at, per sheet, or `None` when that can't
/// be told and everything is needed.
pub fn reads(book: &Book, sheet: usize, rules: &[Rule]) -> Option<Vec<(usize, Rect)>> {
    let engine = Engine::new(book, HashSet::new());
    let mut out = Vec::new();
    for rule in rules {
        out.extend(rule.ranges.iter().map(|&r| (sheet, r)));
        let nodes: Vec<&Node> = match &rule.test {
            Test::Value(_, nodes) => nodes.iter().collect(),
            Test::Formula(node) => vec![node],
            Test::Scale(stops) => stops.iter().filter_map(|s| s.value.as_ref()).collect(),
            _ => Vec::new(),
        };
        let mut found = Default::default();
        for node in nodes {
            let cx = engine.context((sheet, rule.anchor.0, rule.anchor.1), (0, 0));
            engine.reads(node, cx, &mut found);
        }
        if found.all || found.dynamic {
            return None;
        }
        // References move along with the cell being tested.
        let (rows, cols) = rule.ranges.iter().fold((0, 0), |(rows, cols), r| {
            (
                rows.max(r.r2 - rule.anchor.0),
                cols.max(r.c2 - rule.anchor.1),
            )
        });
        for (s, a) in found.areas {
            let (r2, c2) = (a.r2 + rows, a.c2 + cols);
            out.push((s, Rect::new((a.r1, a.c1), (r2.min(ROWS), c2.min(COLS)))));
            // What runs off the end comes back at the start.
            if r2 > ROWS {
                let end = (r2 - ROWS, c2.min(COLS));
                out.push((s, Rect::new((1, a.c1), end)));
            }
        }
    }
    Some(out)
}

/// What conditional formats add to a book.
#[derive(Default)]
pub struct Overlay {
    /// Appended to the looks of styles.xml.
    pub looks: Vec<Value>,
    /// (sheet, row, column) to an index into all looks.
    pub cells: BTreeMap<(usize, u32, u32), usize>,
}

#[derive(Default)]
struct Painted {
    attrs: Map<String, Value>,
    stopped: bool,
}

fn blend(a: u32, b: u32, t: f64) -> u32 {
    let channel = |shift: u32| {
        let (a, b) = (((a >> shift) & 0xff) as f64, ((b >> shift) & 0xff) as f64);
        ((a + (b - a) * t).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// The value of a formula at one cell of a rule.
fn evaluate(
    engine: &mut Engine,
    node: &Node,
    sheet: usize,
    rule: &Rule,
    at: (u32, u32),
) -> Option<Val> {
    let offset = (
        i64::from(at.0) - i64::from(rule.anchor.0),
        i64::from(at.1) - i64::from(rule.anchor.1),
    );
    let cx = Context {
        row: at.0,
        col: at.1,
        wrap: true,
        ..engine.context((sheet, at.0, at.1), offset)
    };
    let value: V = engine.eval(node, cx).ok()?;
    engine.scalar(&value, cx).ok()
}

/// The fill of each number under a color scale.
fn scale(
    engine: &mut Engine,
    stops: &[Stop],
    sheet: usize,
    rule: &Rule,
    values: &[((u32, u32), Val)],
) -> Vec<((u32, u32), u32)> {
    let numbers = values.iter().filter_map(|(at, v)| match v {
        Val::Num(n) => Some((*at, *n)),
        _ => None,
    });
    let mut sorted: Vec<f64> = numbers.clone().map(|n| n.1).collect();
    sorted.sort_by(f64::total_cmp);
    let (Some(&low), Some(&high)) = (sorted.first(), sorted.last()) else {
        return Vec::new();
    };
    let mut points = Vec::new();
    for stop in stops {
        let mut given = || {
            let node = stop.value.as_ref()?;
            let value = evaluate(engine, node, sheet, rule, rule.anchor)?;
            funcs::to_number(&value, engine.book.date1904).ok()
        };
        let point = match stop.kind.as_str() {
            "min" => Some(low),
            "max" => Some(high),
            "percent" => given().map(|p| low + (high - low) * p / 100.0),
            "percentile" => given().map(|p| {
                let at = (sorted.len() - 1) as f64 * (p / 100.0).clamp(0.0, 1.0);
                let (i, rest) = (at.floor() as usize, at.fract());
                let next = sorted.get(i + 1).copied().unwrap_or(sorted[i]);
                sorted[i] + (next - sorted[i]) * rest
            }),
            _ => given(),
        };
        let Some(point) = point else {
            return Vec::new();
        };
        points.push((point, stop.color));
    }
    let fill = |n: f64| {
        let upper = points.iter().position(|p| n <= p.0);
        match upper {
            Some(0) => points[0].1,
            None => points[points.len() - 1].1,
            Some(i) => {
                let ((a, from), (b, to)) = (points[i - 1], points[i]);
                let t = if b > a { (n - a) / (b - a) } else { 1.0 };
                blend(from, to, (t * SHADES).round() / SHADES)
            }
        }
    };
    numbers.map(|(at, n)| (at, fill(n))).collect()
}

/// Which cells pass a rule that looks at its whole range at once.
fn ranked(test: &Test, values: &[((u32, u32), Val)]) -> Vec<(u32, u32)> {
    if let Test::Repeat(duplicate) = test {
        let key = |v: &Val| funcs::to_text(v).to_lowercase();
        let mut seen: HashMap<String, usize> = HashMap::new();
        for (_, v) in values.iter().filter(|v| v.1 != Val::Empty) {
            *seen.entry(key(v)).or_default() += 1;
        }
        return values
            .iter()
            .filter(|(_, v)| *v != Val::Empty && (seen[&key(v)] > 1) == *duplicate)
            .map(|v| v.0)
            .collect();
    }
    let numbers = values.iter().filter_map(|(at, v)| match v {
        Val::Num(n) => Some((*at, *n)),
        _ => None,
    });
    let mut sorted: Vec<f64> = numbers.clone().map(|n| n.1).collect();
    if sorted.is_empty() {
        return Vec::new();
    }
    sorted.sort_by(f64::total_cmp);
    let passes: Box<dyn Fn(f64) -> bool> = match *test {
        Test::Top {
            rank,
            percent,
            bottom,
        } => {
            let count = if percent {
                (sorted.len() as f64 * rank / 100.0).floor().max(1.0)
            } else {
                rank
            };
            let count = (count.max(0.0) as usize).min(sorted.len());
            if count == 0 {
                return Vec::new();
            }
            let edge = if bottom {
                sorted[count - 1]
            } else {
                sorted[sorted.len() - count]
            };
            Box::new(move |n| if bottom { n <= edge } else { n >= edge })
        }
        Test::Average {
            above,
            equal,
            deviations,
        } => {
            let count = sorted.len() as f64;
            let mean = sorted.iter().sum::<f64>() / count;
            let spread = (sorted.iter().map(|n| (n - mean).powi(2)).sum::<f64>() / count).sqrt();
            let edge = mean + spread * deviations * if above { 1.0 } else { -1.0 };
            Box::new(move |n: f64| {
                let order = n.total_cmp(&edge);
                (equal && order.is_eq())
                    || order
                        == if above {
                            Ordering::Greater
                        } else {
                            Ordering::Less
                        }
            })
        }
        _ => return Vec::new(),
    };
    numbers.filter(|n| passes(n.1)).map(|n| n.0).collect()
}

fn compared(operator: &str, value: &Val, operands: &[Val]) -> bool {
    let Some(first) = operands.first() else {
        return false;
    };
    if matches!(value, Val::Err(_)) || operands.iter().any(|o| matches!(o, Val::Err(_))) {
        return false;
    }
    let order = funcs::compare(value, first);
    match operator {
        "equal" => order.is_eq(),
        "notEqual" => order.is_ne(),
        "lessThan" => order.is_lt(),
        "lessThanOrEqual" => order.is_le(),
        "greaterThan" => order.is_gt(),
        "greaterThanOrEqual" => order.is_ge(),
        "between" | "notBetween" => {
            let Some(second) = operands.get(1) else {
                return false;
            };
            let other = funcs::compare(value, second);
            let inside = (order.is_ge() && other.is_le()) || (order.is_le() && other.is_ge());
            inside == (operator == "between")
        }
        _ => false,
    }
}

/// Works out every rule of every sheet over the used cells.
pub fn apply(book: &Book, rules: &[Vec<Rule>]) -> Overlay {
    let mut engine = Engine::new(book, HashSet::new());
    let mut painted: BTreeMap<(usize, u32, u32), Painted> = BTreeMap::new();
    let mut budget = CELLS;
    for (s, rules) in rules.iter().enumerate() {
        let sheet = &book.sheets[s];
        for rule in rules {
            let clipped = rule.ranges.iter().filter_map(|r| {
                let (r2, c2) = (r.r2.min(sheet.rows), r.c2.min(sheet.cols));
                (r.r1 <= r2 && r.c1 <= c2).then(|| Rect::new((r.r1, r.c1), (r2, c2)))
            });
            let size: u64 = clipped.clone().map(|r| r.size()).sum();
            if size > budget {
                continue;
            }
            budget -= size;
            let mut known = true;
            let values: Vec<((u32, u32), Val)> = clipped
                .flat_map(|r| {
                    (r.r1..=r.r2).flat_map(move |row| (r.c1..=r.c2).map(move |col| (row, col)))
                })
                .map(|at| match sheet.cells.get(&at) {
                    Some(cell) => {
                        known &= !cell.stale;
                        (at, cell.val.clone())
                    }
                    None => (at, Val::Empty),
                })
                .collect();
            let dxf = rule.look.and_then(|i| book.styles.dxfs.get(i));
            let mut paint = |at: (u32, u32), attrs: &Map<String, Value>| {
                let cell = painted.entry((s, at.0, at.1)).or_default();
                if !cell.stopped {
                    for (key, value) in attrs {
                        cell.attrs
                            .entry(key.clone())
                            .or_insert_with(|| value.clone());
                    }
                    cell.stopped = rule.stop;
                }
            };
            match (&rule.test, dxf) {
                // A range with an unknown value has no known extremes.
                (Test::Scale(stops), _) if known => {
                    for (at, color) in scale(&mut engine, stops, s, rule, &values) {
                        let fill = json!(format!("#{color:06x}"));
                        paint(at, &Map::from_iter([("fill".to_owned(), fill)]));
                    }
                }
                (Test::Value(operator, nodes), Some(dxf)) => {
                    for (at, value) in &values {
                        if sheet.cells.get(at).is_some_and(|c| c.stale) {
                            continue;
                        }
                        let operands: Option<Vec<Val>> = nodes
                            .iter()
                            .map(|n| evaluate(&mut engine, n, s, rule, *at))
                            .collect();
                        if operands.is_some_and(|o| compared(operator, value, &o)) {
                            paint(*at, dxf);
                        }
                    }
                }
                (Test::Formula(node), Some(dxf)) => {
                    for (at, _) in &values {
                        let pass = match evaluate(&mut engine, node, s, rule, *at) {
                            Some(Val::Bool(b)) => b,
                            Some(Val::Num(n)) => n != 0.0,
                            _ => false,
                        };
                        if pass {
                            paint(*at, dxf);
                        }
                    }
                }
                (Test::Top { .. } | Test::Average { .. } | Test::Repeat(_), Some(dxf)) if known => {
                    for at in ranked(&rule.test, &values) {
                        paint(at, dxf);
                    }
                }
                _ => {}
            }
        }
    }
    let base = book.styles.looks.len();
    let mut seen: HashMap<String, usize> = book
        .styles
        .looks
        .iter()
        .enumerate()
        .map(|(i, look)| (look.to_string(), i))
        .collect();
    let mut out = Overlay::default();
    for ((s, r, c), cell) in painted {
        if cell.attrs.is_empty() {
            continue;
        }
        let sheet = &book.sheets[s];
        let style = sheet
            .cells
            .get(&(r, c))
            .map_or_else(|| sheet.inherited_style(r, c), |cell| cell.style);
        let mut look = match book.styles.xf(style).look {
            Some(i) => book.styles.looks[i]
                .as_object()
                .cloned()
                .unwrap_or_default(),
            None => Map::new(),
        };
        look.extend(cell.attrs);
        let look = Value::Object(look);
        let key = look.to_string();
        let index = match seen.get(&key) {
            Some(&index) => index,
            None if out.looks.len() < LOOKS => {
                out.looks.push(look);
                let index = base + out.looks.len() - 1;
                seen.insert(key, index);
                index
            }
            None => continue,
        };
        out.cells.insert((s, r, c), index);
    }
    out
}
