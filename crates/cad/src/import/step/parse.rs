//! ISO 10303-21 text into numbered entities.
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashMap;

#[derive(Debug)]
pub(super) enum Value {
    Ref(u32),
    Number(f64),
    Text(String),
    Name(String),
    List(Vec<Value>),
    /// `$`, `*` or a binary value.
    Other,
}

impl Value {
    pub fn id(&self) -> Option<u32> {
        match self {
            Value::Ref(id) => Some(*id),
            _ => None,
        }
    }
    pub fn number(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            // A typed value such as LENGTH_MEASURE(1.0).
            Value::List(l) => l.first()?.number(),
            _ => None,
        }
    }
    pub fn text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }
    pub fn list(&self) -> &[Value] {
        match self {
            Value::List(l) => l,
            _ => &[],
        }
    }
}

/// One record, or the several of a complex instance.
pub(super) type Entity = Vec<(String, Vec<Value>)>;

const NESTING: usize = 32;
/// Values in one file: each costs far more than the byte or two it takes.
const VALUES: usize = 10_000_000;
/// Records of one complex instance, and bytes of a string worth decoding.
const RECORDS: usize = 32;
const STRING: usize = 4096;

struct Text<'a> {
    bytes: &'a [u8],
    at: usize,
    values: usize,
}

impl Text<'_> {
    fn skip(&mut self) {
        loop {
            while self.bytes.get(self.at).is_some_and(u8::is_ascii_whitespace) {
                self.at += 1;
            }
            if !self.bytes[self.at..].starts_with(b"/*") {
                return;
            }
            let end = self.bytes[self.at + 2..]
                .windows(2)
                .position(|w| w == b"*/");
            self.at = end.map_or(self.bytes.len(), |e| self.at + 4 + e);
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip();
        self.bytes.get(self.at).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        let found = self.peek() == Some(c);
        self.at += usize::from(found);
        found
    }

    fn expect(&mut self, c: u8) -> Result<()> {
        ensure!(
            self.eat(c),
            "The STEP file is broken at byte {}: expected \"{}\".",
            self.at,
            c as char
        );
        Ok(())
    }

    fn while_(&mut self, keep: impl Fn(u8) -> bool) -> &str {
        let start = self.at;
        while self.bytes.get(self.at).is_some_and(|&c| keep(c)) {
            self.at += 1;
        }
        std::str::from_utf8(&self.bytes[start..self.at]).unwrap_or_default()
    }

    fn word(&mut self) -> String {
        self.skip();
        self.while_(|c| c.is_ascii_alphanumeric() || c == b'_')
            .to_ascii_uppercase()
    }

    fn id(&mut self) -> Result<u32> {
        self.expect(b'#')?;
        self.while_(|c| c.is_ascii_digit())
            .parse()
            .context("The STEP file has a broken entity number.")
    }

    fn list(&mut self, depth: usize) -> Result<Vec<Value>> {
        ensure!(depth < NESTING, "The STEP file nests too deeply.");
        self.expect(b'(')?;
        let mut items = vec![];
        if self.eat(b')') {
            return Ok(items);
        }
        loop {
            items.push(self.value(depth)?);
            if !self.eat(b',') {
                self.expect(b')')?;
                return Ok(items);
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value> {
        self.values += 1;
        ensure!(self.values <= VALUES, "The STEP file has too many values.");
        let c = self.peek().context("The STEP file is cut short.")?;
        Ok(match c {
            b'#' => Value::Ref(self.id()?),
            b'(' => Value::List(self.list(depth + 1)?),
            b'\'' => Value::Text(self.string()?),
            b'"' => {
                self.at += 1;
                self.while_(|c| c != b'"');
                self.expect(b'"')?;
                Value::Other
            }
            b'$' | b'*' => {
                self.at += 1;
                Value::Other
            }
            b'.' => {
                self.at += 1;
                let name = self.word();
                self.expect(b'.')?;
                Value::Name(name)
            }
            c if c.is_ascii_alphabetic() => {
                self.word();
                Value::List(self.list(depth + 1)?)
            }
            _ => {
                let text = self.while_(|c| c.is_ascii_digit() || b"+-.eE".contains(&c));
                match text.parse::<f64>() {
                    Ok(n) if n.is_finite() => Value::Number(n),
                    _ => bail!("The STEP file has a broken number."),
                }
            }
        })
    }

    /// Quotes are doubled; `\X2\…\X0\` holds UTF-16 in hex.
    fn string(&mut self) -> Result<String> {
        self.at += 1;
        let mut raw = vec![];
        loop {
            let c = *self
                .bytes
                .get(self.at)
                .context("The STEP file has an unclosed string.")?;
            self.at += 1;
            if c == b'\'' {
                if self.bytes.get(self.at) != Some(&b'\'') {
                    break;
                }
                self.at += 1;
            }
            raw.push(c);
        }
        Ok(decode(&String::from_utf8_lossy(&raw)))
    }
}

fn decode(raw: &str) -> String {
    // Each escape looks ahead for its end.
    if raw.len() > STRING {
        return raw.to_owned();
    }
    let mut out = String::new();
    let mut rest = raw;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if let Some(tail) = rest.strip_prefix("\\\\") {
            out.push('\\');
            rest = tail;
        } else if let Some((hex, tail)) = rest
            .strip_prefix("\\X2\\")
            .and_then(|t| t.split_once("\\X0\\"))
        {
            let units = hex
                .as_bytes()
                .chunks(4)
                .filter_map(|c| u16::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok());
            out.extend(char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')));
            rest = tail;
        } else {
            out.push('\\');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

pub(super) fn parse(bytes: &[u8]) -> Result<HashMap<u32, Entity>> {
    ensure!(
        bytes.trim_ascii_start().starts_with(b"ISO-10303-21"),
        "This is not a STEP file."
    );
    let start = bytes
        .windows(5)
        .position(|w| w == b"DATA;")
        .context("The STEP file has no data section.")?;
    let mut text = Text {
        bytes,
        at: start + 5,
        values: 0,
    };
    let mut entities = HashMap::new();
    while text.peek() == Some(b'#') {
        let id = text.id()?;
        text.expect(b'=')?;
        let complex = text.eat(b'(');
        // Simple instances have exactly one record. Avoid the spare slots
        // from growing an empty vector for every entity in a large file.
        let mut entity = Entity::with_capacity(1);
        loop {
            let name = text.word();
            ensure!(
                !name.is_empty(),
                "The STEP file has an entity without a type."
            );
            ensure!(entity.len() < RECORDS, "A STEP entity has too many types.");
            entity.push((name, text.list(0)?));
            if !complex || text.eat(b')') {
                break;
            }
        }
        text.expect(b';')?;
        entities.insert(id, entity);
    }
    ensure!(text.word() == "ENDSEC", "The STEP file is cut short.");
    Ok(entities)
}
