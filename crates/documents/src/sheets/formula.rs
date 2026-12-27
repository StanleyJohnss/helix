//! Formula tokens and syntax tree. Text is only ever rewritten token by token,
//! so anything this module does not understand survives a shift unchanged.
use super::book::{COLS, ROWS};
use std::{collections::HashSet, ops::Range, rc::Rc};

pub const LENGTH: usize = 8192;
const NESTING: usize = 64;
/// Functions that files spell with an `_xlfn.` prefix.
const NEWER: &[&str] = &[
    "MAP",
    "REDUCE",
    "SCAN",
    "MAKEARRAY",
    "ISOMITTED",
    "ACOT",
    "ACOTH",
    "AGGREGATE",
    "ARABIC",
    "ARRAYTOTEXT",
    "BASE",
    "BETA.DIST",
    "BETA.INV",
    "BINOM.DIST",
    "BINOM.DIST.RANGE",
    "BINOM.INV",
    "BITAND",
    "BITLSHIFT",
    "BITOR",
    "BITRSHIFT",
    "BITXOR",
    "BYCOL",
    "BYROW",
    "CEILING.MATH",
    "CEILING.PRECISE",
    "CHISQ.DIST",
    "CHISQ.DIST.RT",
    "CHISQ.INV",
    "CHISQ.INV.RT",
    "CHISQ.TEST",
    "CHOOSECOLS",
    "CHOOSEROWS",
    "COMBINA",
    "CONCAT",
    "CONFIDENCE.NORM",
    "CONFIDENCE.T",
    "COT",
    "COTH",
    "COVARIANCE.P",
    "COVARIANCE.S",
    "CSC",
    "CSCH",
    "DAYS",
    "DECIMAL",
    "DROP",
    "ENCODEURL",
    "ERF.PRECISE",
    "ERFC.PRECISE",
    "EXPAND",
    "EXPON.DIST",
    "F.DIST",
    "F.DIST.RT",
    "F.INV",
    "F.INV.RT",
    "F.TEST",
    "FILTER",
    "FILTERXML",
    "FLOOR.MATH",
    "FLOOR.PRECISE",
    "FORECAST.ETS",
    "FORECAST.ETS.CONFINT",
    "FORECAST.ETS.SEASONALITY",
    "FORECAST.ETS.STAT",
    "FORECAST.LINEAR",
    "FORMULATEXT",
    "GAMMA",
    "GAMMA.DIST",
    "GAMMA.INV",
    "GAMMALN.PRECISE",
    "GAUSS",
    "HSTACK",
    "HYPGEOM.DIST",
    "IFNA",
    "IFS",
    "IMCOSH",
    "IMCOT",
    "IMCSC",
    "IMCSCH",
    "IMSEC",
    "IMSECH",
    "IMSINH",
    "IMTAN",
    "ISFORMULA",
    "ISOWEEKNUM",
    "LAMBDA",
    "LET",
    "LOGNORM.DIST",
    "LOGNORM.INV",
    "MAXIFS",
    "MINIFS",
    "MODE.MULT",
    "MODE.SNGL",
    "MUNIT",
    "NEGBINOM.DIST",
    "NORM.DIST",
    "NORM.INV",
    "NORM.S.DIST",
    "NORM.S.INV",
    "NUMBERVALUE",
    "PDURATION",
    "PERCENTILE.EXC",
    "PERCENTILE.INC",
    "PERCENTRANK.EXC",
    "PERCENTRANK.INC",
    "PERMUTATIONA",
    "PHI",
    "POISSON.DIST",
    "QUARTILE.EXC",
    "QUARTILE.INC",
    "RANDARRAY",
    "RANK.AVG",
    "RANK.EQ",
    "RRI",
    "SEC",
    "SECH",
    "SEQUENCE",
    "SHEET",
    "SHEETS",
    "SKEW.P",
    "SORT",
    "SORTBY",
    "STDEV.P",
    "STDEV.S",
    "SWITCH",
    "T.DIST",
    "T.DIST.2T",
    "T.DIST.RT",
    "T.INV",
    "T.INV.2T",
    "T.TEST",
    "TAKE",
    "TEXTAFTER",
    "TEXTBEFORE",
    "TEXTJOIN",
    "TEXTSPLIT",
    "TOCOL",
    "TOROW",
    "UNICHAR",
    "UNICODE",
    "UNIQUE",
    "VAR.P",
    "VAR.S",
    "VSTACK",
    "WEBSERVICE",
    "WEIBULL.DIST",
    "WRAPCOLS",
    "WRAPROWS",
    "XLOOKUP",
    "XMATCH",
    "XOR",
    "Z.TEST",
];

/// One corner: (index, is absolute). A missing axis means a whole row or column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corner {
    pub col: Option<(u32, bool)>,
    pub row: Option<(u32, bool)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reference {
    pub sheet: Option<String>,
    pub a: Corner,
    pub b: Option<Corner>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Num(f64),
    Str(String),
    Bool(bool),
    Err(String),
    Ref(Reference),
    Name(Option<String>, String),
    /// A name right before `(`.
    Func(String),
    /// A structured reference to part of a table.
    Table(TableRef),
    Op(&'static str),
    Open,
    Close,
    Comma,
    Semi,
    OpenBrace,
    CloseBrace,
    Space,
    /// Valid in Excel but not handled here, such as external references.
    Foreign,
}

/// `Table1[[#This Row],[Price]]` and its shorter spellings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableRef {
    /// Left out inside the table itself.
    pub table: Option<String>,
    pub headers: bool,
    pub data: bool,
    pub totals: bool,
    pub this_row: bool,
    /// One column, or the ends of a run of them.
    pub columns: Option<(String, String)>,
}

impl TableRef {
    fn item(&mut self, item: &str) -> Option<()> {
        match item.to_ascii_lowercase().as_str() {
            "#headers" => self.headers = true,
            "#data" => self.data = true,
            "#totals" => self.totals = true,
            "#this row" => self.this_row = true,
            "#all" => (self.headers, self.data, self.totals) = (true, true, true),
            _ => return None,
        }
        Some(())
    }

    /// Reads what is between the outer brackets.
    fn parse(table: Option<&str>, inner: &str) -> Option<Self> {
        let mut out = TableRef {
            table: table.map(str::to_owned),
            ..TableRef::default()
        };
        let mut rest = inner.trim();
        if let Some(tail) = rest.strip_prefix('@') {
            out.this_row = true;
            rest = tail.trim_start();
        }
        if !rest.starts_with('[') {
            if rest.starts_with('#') {
                out.item(rest)?;
            } else if !rest.is_empty() {
                let name = unescape_column(rest)?;
                out.columns = Some((name.clone(), name));
            }
            return Some(out);
        }
        let mut range = false;
        while !rest.is_empty() {
            let body = rest.strip_prefix('[')?;
            let mut chars = body.char_indices();
            let end = loop {
                match chars.next()? {
                    (_, '\'') => {
                        chars.next()?;
                    }
                    (i, ']') => break i,
                    (_, '[') => return None,
                    _ => {}
                }
            };
            let part = &body[..end];
            if part.starts_with('#') && !range {
                out.item(part)?;
            } else {
                let name = unescape_column(part)?;
                match &mut out.columns {
                    None if !range => out.columns = Some((name.clone(), name)),
                    Some((_, last)) if range => *last = name,
                    _ => return None,
                }
            }
            rest = body[end + 1..].trim_start();
            range = false;
            if let Some(tail) = rest.strip_prefix(':') {
                out.columns.as_ref()?;
                (range, rest) = (true, tail.trim_start());
            } else if let Some(tail) = rest.strip_prefix(',') {
                rest = tail.trim_start();
            } else if !rest.is_empty() {
                return None;
            }
            if range && rest.is_empty() {
                return None;
            }
        }
        Some(out)
    }

    /// The way a file holds it, with the table named and no `@`.
    pub fn render(&self, table: &str) -> String {
        let mut items = Vec::new();
        if self.headers && self.data && self.totals {
            items.push("[#All]".to_owned());
        } else {
            for (on, item) in [
                (self.this_row, "[#This Row]"),
                (self.headers, "[#Headers]"),
                (self.data, "[#Data]"),
                (self.totals, "[#Totals]"),
            ] {
                if on {
                    items.push(item.to_owned());
                }
            }
        }
        if let Some((first, last)) = &self.columns {
            items.push(if first == last {
                format!("[{}]", escape_column(first))
            } else {
                format!("[{}]:[{}]", escape_column(first), escape_column(last))
            });
        }
        match items.as_slice() {
            [] => format!("{table}[]"),
            [one] if !one.contains("]:[") => format!("{table}{one}"),
            _ => format!("{table}[{}]", items.join(",")),
        }
    }
}

fn unescape_column(value: &str) -> Option<String> {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => out.push(chars.next()?),
            '[' | ']' => return None,
            c => out.push(c),
        }
    }
    (!out.is_empty()).then_some(out)
}

pub fn escape_column(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(c, '[' | ']' | '#' | '\'') {
            out.push('\'');
        }
        out.push(c);
    }
    out
}

#[derive(Debug, PartialEq)]
pub struct Syntax;

fn word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '\\' | '?')
}

fn corner(value: &str) -> Option<Corner> {
    let (absolute, rest) = match value.strip_prefix('$') {
        Some(rest) => (true, rest),
        None => (false, value),
    };
    let letters = rest.len()
        - rest
            .trim_start_matches(|c: char| c.is_ascii_alphabetic())
            .len();
    let (letters, tail) = rest.split_at(letters);
    let col = if letters.is_empty() {
        None
    } else {
        if letters.len() > 3 {
            return None;
        }
        let n = letters.bytes().fold(0u32, |n, b| {
            n * 26 + u32::from(b.to_ascii_uppercase() - b'A') + 1
        });
        (n <= COLS).then_some(())?;
        Some((n, absolute))
    };
    let (row_absolute, digits) = match tail.strip_prefix('$') {
        Some(rest) if col.is_some() => (true, rest),
        _ => (col.is_none() && absolute, tail),
    };
    let row = if digits.is_empty() {
        (!tail.starts_with('$')).then_some(())?;
        None
    } else {
        digits.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
        let n: u32 = digits.parse().ok()?;
        (1..=ROWS).contains(&n).then_some(())?;
        Some((n, row_absolute))
    };
    (col.is_some() || row.is_some()).then_some(Corner { col, row })
}

pub fn tokens(source: &str) -> Result<Vec<(Token, Range<usize>)>, Syntax> {
    if source.len() > LENGTH {
        return Err(Syntax);
    }
    let mut out = Vec::new();
    let mut at = 0;
    let char_at = |i: usize| source[i..].chars().next();
    let run = |mut i: usize| {
        while let Some(c) = char_at(i).filter(|c| word(*c)) {
            i += c.len_utf8();
        }
        i
    };
    // The end of a quoted run starting at `i`, where the quote is doubled to escape.
    let quoted = |i: usize, quote: char| -> Result<(String, usize), Syntax> {
        let mut text = String::new();
        let mut i = i + 1;
        loop {
            let c = char_at(i).ok_or(Syntax)?;
            i += c.len_utf8();
            if c == quote {
                if char_at(i) != Some(quote) {
                    return Ok((text, i));
                }
                i += 1;
            }
            text.push(c);
        }
    };
    let brackets = |mut i: usize| -> Result<usize, Syntax> {
        let mut depth = 0;
        loop {
            let c = char_at(i).ok_or(Syntax)?;
            i += c.len_utf8();
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                '\'' => i += char_at(i).map_or(0, char::len_utf8),
                _ => {}
            }
            if depth == 0 {
                return Ok(i);
            }
        }
    };
    // A reference or name starting at `i`, after any sheet prefix.
    let operand = |i: usize, sheet: Option<String>| -> Result<(Token, usize), Syntax> {
        if source[i..].starts_with("#REF!") {
            return Ok((Token::Err("#REF!".into()), i + 5));
        }
        let end = run(i);
        let text = &source[i..end];
        if text.is_empty() {
            return Err(Syntax);
        }
        if char_at(end) == Some('[') {
            let close = brackets(end)?;
            let token = TableRef::parse(Some(text), &source[end + 1..close - 1])
                .map_or(Token::Foreign, Token::Table);
            return Ok((token, close));
        }
        if char_at(end) == Some('(') && sheet.is_none() {
            return Ok((Token::Func(text.to_owned()), end));
        }
        let first = corner(text);
        if let Some(a) = first
            && char_at(end) == Some(':')
        {
            let next = run(end + 1);
            let same = |b: &Corner| {
                a.col.is_some() == b.col.is_some() && a.row.is_some() == b.row.is_some()
            };
            if let Some(b) = corner(&source[end + 1..next]).filter(same)
                && !matches!(char_at(next), Some('(' | '!'))
            {
                let reference = Reference {
                    sheet,
                    a,
                    b: Some(b),
                };
                return Ok((Token::Ref(reference), next));
            }
        }
        match first {
            Some(a) if a.col.is_some() && a.row.is_some() => {
                Ok((Token::Ref(Reference { sheet, a, b: None }), end))
            }
            _ => {
                let token = if let Ok(n) = text.parse::<f64>() {
                    Token::Num(n)
                } else if sheet.is_none() && text.eq_ignore_ascii_case("true") {
                    Token::Bool(true)
                } else if sheet.is_none() && text.eq_ignore_ascii_case("false") {
                    Token::Bool(false)
                } else {
                    Token::Name(sheet, text.to_owned())
                };
                Ok((token, end))
            }
        }
    };
    while let Some(c) = char_at(at) {
        let start = at;
        let rest = &source[at..];
        let token;
        (token, at) = match c {
            ' ' | '\n' | '\r' | '\t' => {
                let end = source.len() - rest.trim_start().len();
                (Token::Space, end.max(at + 1))
            }
            '"' => {
                let (text, end) = quoted(at, '"')?;
                (Token::Str(text), end)
            }
            '\'' => {
                let (name, end) = quoted(at, '\'')?;
                if char_at(end) != Some('!') {
                    return Err(Syntax);
                }
                let (token, end) = operand(end + 1, Some(name.clone()))?;
                // External and 3D references cannot be resolved here.
                if name.contains(['[', ':']) {
                    (Token::Foreign, end)
                } else {
                    (token, end)
                }
            }
            '[' => {
                let close = brackets(at)?;
                let end = run(close);
                // `[1]Sheet!A1` is another workbook, `[Price]` a table column.
                if char_at(end) == Some('!') {
                    (Token::Foreign, operand(end + 1, None)?.1)
                } else {
                    let token = TableRef::parse(None, &source[at + 1..close - 1])
                        .map_or(Token::Foreign, Token::Table);
                    (token, close)
                }
            }
            '#' => {
                let known = super::book::ERRORS
                    .iter()
                    .find(|e| rest.to_ascii_uppercase().starts_with(*e));
                match known {
                    Some(e) => (Token::Err((*e).to_owned()), at + e.len()),
                    None => (Token::Foreign, at + 1),
                }
            }
            '(' => (Token::Open, at + 1),
            ')' => (Token::Close, at + 1),
            ',' => (Token::Comma, at + 1),
            ';' => (Token::Semi, at + 1),
            '{' => (Token::OpenBrace, at + 1),
            '}' => (Token::CloseBrace, at + 1),
            '<' | '>' => {
                let two = rest.get(..2);
                match ["<=", ">=", "<>"].iter().find(|o| Some(**o) == two) {
                    Some(op) => (Token::Op(op), at + 2),
                    None => (Token::Op(if c == '<' { "<" } else { ">" }), at + 1),
                }
            }
            '+' => (Token::Op("+"), at + 1),
            '-' => (Token::Op("-"), at + 1),
            '*' => (Token::Op("*"), at + 1),
            '/' => (Token::Op("/"), at + 1),
            '^' => (Token::Op("^"), at + 1),
            '&' => (Token::Op("&"), at + 1),
            '=' => (Token::Op("="), at + 1),
            '%' => (Token::Op("%"), at + 1),
            ':' | '@' | '!' => (Token::Foreign, at + 1),
            c if c.is_ascii_digit() || c == '.' => {
                let mut end = at;
                while char_at(end).is_some_and(|c| c.is_ascii_digit() || c == '.') {
                    end += 1;
                }
                if char_at(end) == Some(':') {
                    operand(at, None)?
                } else {
                    let bytes = source.as_bytes();
                    if matches!(bytes.get(end), Some(b'e' | b'E')) {
                        let mut i = end + 1;
                        i += usize::from(matches!(bytes.get(i), Some(b'+' | b'-')));
                        if bytes.get(i).is_some_and(u8::is_ascii_digit) {
                            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                                i += 1;
                            }
                            end = i;
                        }
                    }
                    let n = source[at..end].parse().map_err(|_| Syntax)?;
                    (Token::Num(n), end)
                }
            }
            c if word(c) => {
                let end = run(at);
                if char_at(end) == Some('!') {
                    operand(end + 1, Some(source[at..end].to_owned()))?
                } else if char_at(end) == Some(':') && char_at(run(end + 1)) == Some('!') {
                    (Token::Foreign, operand(run(end + 1) + 1, None)?.1)
                } else {
                    operand(at, None)?
                }
            }
            _ => return Err(Syntax),
        };
        out.push((token, start..at));
    }
    Ok(out)
}

pub fn render(corner: Corner) -> String {
    let mut out = String::new();
    if let Some((col, absolute)) = corner.col {
        if absolute {
            out.push('$');
        }
        out.push_str(&crate::address::letters(col as usize));
    }
    if let Some((row, absolute)) = corner.row {
        if absolute {
            out.push('$');
        }
        out.push_str(&row.to_string());
    }
    out
}

fn moved(corner: Corner, rows: i64, cols: i64) -> Option<Corner> {
    let shift = |axis: Option<(u32, bool)>, by: i64, max: u32| match axis {
        None => Some(None),
        Some((i, true)) => Some(Some((i, true))),
        Some((i, false)) => u32::try_from(i64::from(i) + by)
            .ok()
            .filter(|i| (1..=max).contains(i))
            .map(|i| Some((i, false))),
    };
    Some(Corner {
        col: shift(corner.col, cols, COLS)?,
        row: shift(corner.row, rows, ROWS)?,
    })
}

/// The same formula as copied `rows` down and `cols` right.
pub fn shift(source: &str, rows: i64, cols: i64) -> String {
    let Ok(all) = tokens(source) else {
        return source.to_owned();
    };
    let mut out = String::with_capacity(source.len());
    for (token, span) in all {
        let text = &source[span];
        let r = match token {
            Token::Ref(r) => r,
            // Another book or several sheets: the cells still move.
            Token::Foreign if text.len() > 1 && text.contains('!') => {
                let at = text.rfind('!').map_or(0, |i| i + 1);
                out.push_str(&text[..at]);
                out.push_str(&shift(&text[at..], rows, cols));
                continue;
            }
            _ => {
                out.push_str(text);
                continue;
            }
        };
        let prefix = text.rfind('!').map_or("", |i| &text[..=i]);
        let a = moved(r.a, rows, cols);
        let b = r.b.map(|b| moved(b, rows, cols));
        match (a, b) {
            (Some(a), None) => {
                out.push_str(prefix);
                out.push_str(&render(a));
            }
            (Some(a), Some(Some(b))) => {
                out.push_str(prefix);
                out.push_str(&render(a));
                out.push(':');
                out.push_str(&render(b));
            }
            _ => out.push_str("#REF!"),
        }
    }
    out
}

/// Whether a reference leaves out its table, which only works inside one.
pub fn unqualified(source: &str) -> bool {
    tokens(source).is_ok_and(|all| {
        all.iter()
            .any(|t| matches!(&t.0, Token::Table(r) if r.table.is_none()))
    })
}

/// Spells a formula the way a file has to hold it. `table` is the one around
/// the cell, which `[@Price]` refers to.
pub fn for_file(source: &str, table: Option<&str>) -> String {
    let Ok(all) = tokens(source) else {
        return source.to_owned();
    };
    let parameters = parameters(&all);
    let mut out = String::with_capacity(source.len());
    for (i, (token, span)) in all.into_iter().enumerate() {
        if parameters.contains(&i) {
            out.push_str("_xlpm.");
        }
        if let Token::Func(name) = &token
            && NEWER.contains(&name.to_ascii_uppercase().as_str())
        {
            out.push_str("_xlfn.");
            // These two have a second prefix.
            if ["FILTER", "SORT"].contains(&name.to_ascii_uppercase().as_str()) {
                out.push_str("_xlws.");
            }
        }
        if let Token::Table(r) = &token
            && let Some(name) = r.table.as_deref().or(table)
            && (r.table.is_none() || source[span.clone()].contains('@'))
        {
            out.push_str(&r.render(name));
            continue;
        }
        out.push_str(&source[span]);
    }
    out
}

/// The tokens naming a parameter of `LET` or `LAMBDA`, which files mark. A
/// name counts everywhere inside the call that introduces it.
fn parameters(all: &[(Token, Range<usize>)]) -> HashSet<usize> {
    let mut out = HashSet::new();
    for (at, (token, _)) in all.iter().enumerate() {
        let Token::Func(function) = token else {
            continue;
        };
        let function = function_name(function);
        if function != "LET" && function != "LAMBDA" {
            continue;
        }
        // Each argument as the tokens that are not spaces.
        let mut args: Vec<Vec<usize>> = vec![Vec::new()];
        let mut depth = 0;
        let mut end = at + 1;
        for (i, (token, _)) in all.iter().enumerate().skip(at + 1) {
            end = i;
            match token {
                Token::Open | Token::OpenBrace => depth += 1,
                Token::Close | Token::CloseBrace => depth -= 1,
                _ => {}
            }
            // The call's own parenthesis brings the depth to one.
            match token {
                Token::Comma if depth == 1 => args.push(Vec::new()),
                Token::Space => {}
                Token::Open if depth == 1 => {}
                Token::Close if depth == 0 => break,
                _ => args.last_mut().into_iter().for_each(|a| a.push(i)),
            }
        }
        args.pop();
        let step = if function == "LET" { 2 } else { 1 };
        let names: HashSet<String> = args
            .iter()
            .step_by(step)
            .filter_map(|arg| match arg.as_slice() {
                [i] => match &all[*i].0 {
                    Token::Name(None, name) => Some(name.to_lowercase()),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        for (i, (token, _)) in all.iter().enumerate().take(end).skip(at + 1) {
            if let Token::Name(None, name) | Token::Func(name) = token
                && !name.starts_with("_xlpm.")
                && names.contains(&name.to_lowercase())
            {
                out.insert(i);
            }
        }
    }
    out
}

pub fn for_people(source: &str) -> String {
    if !source.contains("_xl") {
        return source.to_owned();
    }
    let Ok(all) = tokens(source) else {
        return source.to_owned();
    };
    // The displayed formula can be typed back. Prefixes in a quoted string,
    // sheet name or table column are part of the user's data.
    let mut out = String::with_capacity(source.len());
    for (token, span) in all {
        let mut text = &source[span];
        if matches!(token, Token::Func(_)) {
            text = text.strip_prefix("_xlfn.").unwrap_or(text);
            text = text.strip_prefix("_xlws.").unwrap_or(text);
        }
        if matches!(token, Token::Func(_) | Token::Name(None, _)) {
            text = text.strip_prefix("_xlpm.").unwrap_or(text);
        }
        out.push_str(text);
    }
    out
}

pub fn function_name(name: &str) -> String {
    let upper = name.to_ascii_uppercase();
    upper.replace("_XLFN.", "").replace("_XLWS.", "")
}

#[derive(Debug)]
pub enum Node {
    Num(f64),
    Str(Rc<str>),
    Bool(bool),
    Err(Rc<str>),
    /// An argument left out, as in `IF(a,,b)`.
    Missing,
    Ref(Reference),
    Name(Option<String>, String),
    Table(Box<TableRef>),
    Call(String, Vec<Node>),
    Neg(Box<Node>),
    Plus(Box<Node>),
    Percent(Box<Node>, u32),
    /// Operators of one precedence applied left to right. Flat, so that long
    /// sums do not build deep trees.
    Chain(Box<Node>, Vec<(&'static str, Node)>),
    Array(Vec<Vec<Node>>),
    Unsupported,
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn take(&mut self, token: &Token) -> bool {
        let found = self.peek() == Some(token);
        self.at += usize::from(found);
        found
    }

    fn level(&mut self, level: usize) -> Result<Node, Syntax> {
        const LEVELS: [&[&str]; 5] = [
            &["=", "<>", "<", ">", "<=", ">="],
            &["&"],
            &["+", "-"],
            &["*", "/"],
            &["^"],
        ];
        let Some(ops) = LEVELS.get(level) else {
            return self.unary();
        };
        let first = self.level(level + 1)?;
        let mut rest = Vec::new();
        while let Some(Token::Op(op)) = self.peek() {
            let op = *op;
            if !ops.contains(&op) {
                break;
            }
            self.at += 1;
            rest.push((op, self.level(level + 1)?));
        }
        Ok(if rest.is_empty() {
            first
        } else {
            Node::Chain(Box::new(first), rest)
        })
    }

    fn unary(&mut self) -> Result<Node, Syntax> {
        let (mut minus, mut signs) = (0, 0);
        while let Some(Token::Op(op @ ("+" | "-"))) = self.peek() {
            minus += usize::from(*op == "-");
            signs += 1;
            self.at += 1;
        }
        let mut node = self.primary()?;
        let mut percent = 0;
        while self.take(&Token::Op("%")) {
            percent += 1;
        }
        if percent > 0 {
            node = Node::Percent(Box::new(node), percent);
        }
        Ok(match (signs, minus % 2) {
            (0, _) => node,
            (_, 1) => Node::Neg(Box::new(node)),
            _ if minus > 0 => Node::Neg(Box::new(Node::Neg(Box::new(node)))),
            _ => Node::Plus(Box::new(node)),
        })
    }

    fn primary(&mut self) -> Result<Node, Syntax> {
        let token = self.tokens.get(self.at).cloned().ok_or(Syntax)?;
        self.at += 1;
        Ok(match token {
            Token::Num(n) => Node::Num(n),
            Token::Str(s) => Node::Str(s.into()),
            Token::Bool(b) => Node::Bool(b),
            Token::Err(e) => Node::Err(e.into()),
            Token::Ref(r) => Node::Ref(r),
            Token::Name(sheet, name) => Node::Name(sheet, name),
            Token::Table(r) => Node::Table(Box::new(r)),
            Token::Foreign => Node::Unsupported,
            Token::Open => {
                let mut items = self.list(&Token::Close)?;
                match items.len() {
                    1 => items.pop().ok_or(Syntax)?,
                    // A union of ranges.
                    _ => Node::Unsupported,
                }
            }
            Token::Func(name) => {
                if !self.take(&Token::Open) {
                    return Err(Syntax);
                }
                let args = if self.take(&Token::Close) {
                    Vec::new()
                } else {
                    self.list(&Token::Close)?
                };
                Node::Call(function_name(&name), args)
            }
            Token::OpenBrace => {
                let mut rows = vec![Vec::new()];
                loop {
                    // Only constants are allowed, so braces cannot nest.
                    if self.peek() == Some(&Token::OpenBrace) {
                        return Err(Syntax);
                    }
                    let item = self.unary()?;
                    rows.last_mut().ok_or(Syntax)?.push(item);
                    if self.take(&Token::CloseBrace) {
                        break;
                    }
                    if self.take(&Token::Semi) {
                        rows.push(Vec::new());
                    } else if !self.take(&Token::Comma) {
                        return Err(Syntax);
                    }
                }
                Node::Array(rows)
            }
            _ => return Err(Syntax),
        })
    }

    /// Comma separated expressions up to `close`.
    fn list(&mut self, close: &Token) -> Result<Vec<Node>, Syntax> {
        self.depth += 1;
        if self.depth > NESTING {
            return Err(Syntax);
        }
        let mut out = Vec::new();
        loop {
            let empty = matches!(self.peek(), Some(t) if *t == Token::Comma || t == close);
            out.push(if empty { Node::Missing } else { self.level(0)? });
            if self.take(close) {
                break;
            }
            if !self.take(&Token::Comma) {
                return Err(Syntax);
            }
        }
        self.depth -= 1;
        Ok(out)
    }
}

/// `Unsupported` covers what Excel accepts and this evaluator does not.
/// `Syntax` is what Excel would refuse to open.
pub fn parse(source: &str) -> Result<Node, Syntax> {
    let all = tokens(source)?;
    // A space between two operands intersects them.
    let ends = |t: &Token| {
        matches!(
            t,
            Token::Ref(_) | Token::Name(..) | Token::Table(_) | Token::Close
        )
    };
    let starts = |t: &Token| {
        matches!(
            t,
            Token::Ref(_) | Token::Name(..) | Token::Table(_) | Token::Open | Token::Func(_)
        )
    };
    let intersects = all
        .windows(3)
        .any(|w| w[1].0 == Token::Space && ends(&w[0].0) && starts(&w[2].0));
    let foreign = intersects || all.iter().any(|t| t.0 == Token::Foreign);
    let tokens: Vec<Token> = all
        .into_iter()
        .map(|t| t.0)
        .filter(|t| *t != Token::Space)
        .collect();
    if foreign {
        // Only the pairing of brackets can be checked.
        let mut depth = 0i32;
        for token in &tokens {
            depth += match token {
                Token::Open => 1,
                Token::Close => -1,
                _ => 0,
            };
            if depth < 0 {
                return Err(Syntax);
            }
        }
        return if depth == 0 {
            Ok(Node::Unsupported)
        } else {
            Err(Syntax)
        };
    }
    let mut parser = Parser {
        tokens,
        at: 0,
        depth: 0,
    };
    let node = parser.level(0)?;
    if parser.at == parser.tokens.len() {
        Ok(node)
    } else {
        Err(Syntax)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shifting_respects_absolute_parts() {
        for (source, expected) in [
            ("A1+$B$2", "B3+$B$2"),
            ("SUM(A$1:$C3)", "SUM(B$1:$C5)"),
            ("'My A1'!A1&\"A1\"", "'My A1'!B3&\"A1\""),
            ("LOG10(A1)", "LOG10(B3)"),
            ("SUM(A:A)+SUM(1:1)", "SUM(B:B)+SUM(3:3)"),
            ("Table1[Col]+A1", "Table1[Col]+B3"),
        ] {
            assert_eq!(shift(source, 2, 1), expected);
        }
        assert_eq!(shift("A1", -1, 0), "#REF!");
    }

    #[test]
    fn syntax_and_support_are_told_apart() {
        for good in ["1+2*3", "IF(A1,,2)", "-(1)%", "{1,2;3,4}", "Sheet2!A1:B2"] {
            assert!(parse(good).is_ok(), "{good}");
        }
        for bad in ["", "1+", "SUM(1", "\"a", "1 2 +", ")(", "A1)"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        for foreign in [
            "T[#Nope]",
            "[1]S!A1",
            "(A1,B2)",
            "A1:C3 B2:D4",
            "S1:S3!A1",
            "A1#",
        ] {
            assert!(matches!(parse(foreign), Ok(Node::Unsupported)), "{foreign}");
        }
        assert_eq!(
            for_file("XLOOKUP(1,A:A,B:B)", None),
            "_xlfn.XLOOKUP(1,A:A,B:B)"
        );
    }

    #[test]
    fn structured_references_are_read_and_written_in_full() {
        for (typed, stored) in [
            ("[@Price]*2", "T[[#This Row],[Price]]*2"),
            ("T[@[Unit price]]", "T[[#This Row],[Unit price]]"),
            ("SUM(T[@[A]:[B]])", "SUM(T[[#This Row],[A]:[B]])"),
            ("SUM([Price])", "SUM(T[Price])"),
            ("T[#Headers]", "T[#Headers]"),
            ("T[[#Totals],[A'#]]", "T[[#Totals],[A'#]]"),
            ("T[@]", "T[#This Row]"),
        ] {
            assert_eq!(for_file(typed, Some("T")), stored);
            assert!(matches!(
                parse(stored),
                Ok(Node::Table(_) | Node::Chain(..) | Node::Call(..))
            ));
        }
        let Ok(Node::Table(r)) = parse("T[[#Headers],[#Data],[a]:[c d]]") else {
            panic!("not a table reference");
        };
        assert!(r.headers && r.data && !r.totals);
        assert_eq!(r.columns, Some(("a".into(), "c d".into())));
        assert!(unqualified("1+[@x]") && !unqualified("[1]Sheet1!A1"));
    }
}
