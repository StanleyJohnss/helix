//! Arithmetic in parameters and dimensions: `"width - 2 * wall"`.
//! Angles are in degrees.
use anyhow::{Context, Result, bail, ensure};

const DEPTH: usize = 64;
const LENGTH: usize = 2000;

/// Evaluates `source`; `lookup` resolves names. The result is always finite.
pub fn eval(source: &str, lookup: &mut dyn FnMut(&str) -> Result<f64>) -> Result<f64> {
    ensure!(source.len() <= LENGTH, "The expression is too long.");
    let mut parser = Parser {
        source,
        at: 0,
        depth: 0,
        lookup,
    };
    let value = parser
        .compare()
        .with_context(|| format!("In the expression \"{source}\""))?;
    parser.space();
    ensure!(
        parser.at == source.len(),
        "In the expression \"{source}\": unexpected \"{}\".",
        &source[parser.at..]
    );
    ensure!(
        value.is_finite(),
        "The expression \"{source}\" has no finite result."
    );
    Ok(value)
}

/// Every name the expression could read, functions included.
pub fn names(source: &str) -> impl Iterator<Item = &str> {
    source
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| w.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_'))
}

/// A name usable in expressions.
pub fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !matches!(name, "pi" | "if")
        && name.len() <= 64
}

struct Parser<'a, 'b> {
    source: &'a str,
    at: usize,
    depth: usize,
    lookup: &'b mut dyn FnMut(&str) -> Result<f64>,
}

impl<'a> Parser<'a, '_> {
    fn space(&mut self) {
        let rest = &self.source[self.at..];
        self.at += rest.len() - rest.trim_start().len();
    }

    fn take(&mut self, token: &str) -> bool {
        self.space();
        let found = self.source[self.at..].starts_with(token);
        if found {
            self.at += token.len();
        }
        found
    }

    /// Comparisons give 1 or 0, for `if(a > b, x, y)`.
    fn compare(&mut self) -> Result<f64> {
        self.depth += 1;
        ensure!(self.depth <= DEPTH, "Too many nested parentheses.");
        let left = self.sum()?;
        let value = if self.take("<=") {
            f64::from(left <= self.sum()?)
        } else if self.take(">=") {
            f64::from(left >= self.sum()?)
        } else if self.take("==") {
            f64::from(left == self.sum()?)
        } else if self.take("!=") {
            f64::from(left != self.sum()?)
        } else if self.take("<") {
            f64::from(left < self.sum()?)
        } else if self.take(">") {
            f64::from(left > self.sum()?)
        } else {
            left
        };
        self.depth -= 1;
        Ok(value)
    }

    fn sum(&mut self) -> Result<f64> {
        let mut value = self.product()?;
        loop {
            if self.take("+") {
                value += self.product()?;
            } else if self.take("-") {
                value -= self.product()?;
            } else {
                return Ok(value);
            }
        }
    }

    fn product(&mut self) -> Result<f64> {
        let mut value = self.unary()?;
        loop {
            if self.take("*") {
                value *= self.unary()?;
            } else if self.take("/") {
                let by = self.unary()?;
                ensure!(by != 0.0, "Division by zero.");
                value /= by;
            } else if self.take("%") {
                let by = self.unary()?;
                ensure!(by != 0.0, "Division by zero.");
                value = value.rem_euclid(by);
            } else {
                return Ok(value);
            }
        }
    }

    /// `-2^2` is -4, as in written mathematics.
    fn unary(&mut self) -> Result<f64> {
        let mut sign = 1.0;
        loop {
            if self.take("-") {
                sign = -sign;
            } else if !self.take("+") {
                break;
            }
        }
        let base = self.atom()?;
        if self.take("^") {
            self.depth += 1;
            ensure!(self.depth <= DEPTH, "Too many nested powers.");
            let power = self.unary()?;
            self.depth -= 1;
            return Ok(sign * base.powf(power));
        }
        Ok(sign * base)
    }

    fn word(&mut self, accept: impl Fn(char) -> bool) -> &'a str {
        let rest = &self.source[self.at..];
        let end = rest.find(|c| !accept(c)).unwrap_or(rest.len());
        self.at += end;
        &rest[..end]
    }

    fn atom(&mut self) -> Result<f64> {
        if self.take("(") {
            let value = self.compare()?;
            ensure!(self.take(")"), "A closing parenthesis is missing.");
            return Ok(value);
        }
        self.space();
        let next = self.source[self.at..].chars().next();
        match next {
            Some(c) if c.is_ascii_digit() || c == '.' => self.number(),
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                let name = self.word(|c| c.is_ascii_alphanumeric() || c == '_');
                if self.take("(") {
                    self.call(name)
                } else if name == "pi" {
                    Ok(std::f64::consts::PI)
                } else {
                    (self.lookup)(name)
                }
            }
            Some(c) => bail!("Unexpected \"{c}\"."),
            None => bail!("The expression ends too early."),
        }
    }

    fn number(&mut self) -> Result<f64> {
        let start = self.at;
        self.word(|c| c.is_ascii_digit() || c == '.');
        let rest = &self.source.as_bytes()[self.at..];
        if matches!(rest.first(), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(rest.get(1), Some(b'+' | b'-')));
            if rest.get(1 + sign).is_some_and(u8::is_ascii_digit) {
                self.at += 1 + sign;
                self.word(|c| c.is_ascii_digit());
            }
        }
        let text = &self.source[start..self.at];
        text.parse()
            .ok()
            .with_context(|| format!("\"{text}\" is not a number."))
    }

    fn call(&mut self, name: &str) -> Result<f64> {
        let mut args = vec![];
        if !self.take(")") {
            loop {
                args.push(self.compare()?);
                ensure!(args.len() <= 16, "Too many arguments.");
                if self.take(")") {
                    break;
                }
                ensure!(self.take(","), "Expected a comma or a parenthesis.");
            }
        }
        Ok(match (name, args.as_slice()) {
            ("abs", [x]) => x.abs(),
            ("sqrt", [x]) => x.sqrt(),
            ("floor", [x]) => x.floor(),
            ("ceil", [x]) => x.ceil(),
            ("round", [x]) => x.round(),
            ("sin", [x]) => x.to_radians().sin(),
            ("cos", [x]) => x.to_radians().cos(),
            ("tan", [x]) => x.to_radians().tan(),
            ("asin", [x]) => x.asin().to_degrees(),
            ("acos", [x]) => x.acos().to_degrees(),
            ("atan", [x]) => x.atan().to_degrees(),
            ("atan2", [y, x]) => y.atan2(*x).to_degrees(),
            ("hypot", [x, y]) => x.hypot(*y),
            ("clamp", [x, low, high]) => {
                ensure!(low <= high, "clamp needs a minimum below its maximum.");
                x.clamp(*low, *high)
            }
            ("if", [test, yes, no]) => *if *test != 0.0 { yes } else { no },
            ("min", [first, rest @ ..]) => rest.iter().fold(*first, |a, b| a.min(*b)),
            ("max", [first, rest @ ..]) => rest.iter().fold(*first, |a, b| a.max(*b)),
            _ => bail!(
                "Unknown function {name} with {} arguments. Available: abs, sqrt, floor, ceil, \
                 round, sin, cos, tan, asin, acos, atan, atan2, hypot, min, max, clamp, if.",
                args.len()
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(source: &str) -> Result<f64> {
        eval(source, &mut |name| match name {
            "width" => Ok(80.0),
            "wall" => Ok(2.0),
            _ => bail!("Unknown parameter {name}."),
        })
    }

    #[test]
    fn follows_written_arithmetic() {
        for (source, expected) in [
            ("width - 2 * wall", 76.0),
            ("-2^2", -4.0),
            ("2^3^2", 512.0),
            ("2^-1", 0.5),
            ("(1 + 2) * 3 / 4", 2.25),
            ("1e3 + 1.5e-1", 1000.15),
            ("sin(30) + cos(60)", 1.0),
            ("min(3, width, 1) + max(1, 2)", 3.0),
            ("if(width > 50, 1, 0) + if(wall == 3, 5, 7)", 8.0),
            ("-7 % 4", 1.0),
            ("clamp(width, 0, 10)", 10.0),
            ("2 * pi", std::f64::consts::TAU),
        ] {
            assert!((run(source).unwrap() - expected).abs() < 1e-12, "{source}");
        }
    }

    #[test]
    fn refuses_what_has_no_answer() {
        let deep = "(".repeat(5000);
        let powers = "2^".repeat(900) + "2";
        for source in [
            "",
            "1 +",
            "1 / 0",
            "5 % (wall - 2)",
            "sqrt(-1)",
            "nope",
            "foo(1)",
            "1..2",
            "2 3",
            "clamp(1, 3, 2)",
            "9e999",
            "é",
            "1 + é",
            &deep,
            &powers,
        ] {
            assert!(run(source).is_err(), "{source}");
        }
        assert!(format!("{:#}", run("width + heigth").unwrap_err()).contains("heigth"));
    }

    #[test]
    fn expression_boundaries_include_nested_functions_and_unicode_space() {
        let scope = crate::fields::Scope::default();
        assert_eq!(
            scope
                .eval("if(\u{2003}hypot(3, 4) >= 5, atan2(1, 0), 0)")
                .unwrap(),
            90.0
        );
        let nested = |depth| format!("{}2{}", "abs(".repeat(depth), ")".repeat(depth));
        assert_eq!(scope.eval(&nested(63)).unwrap(), 2.0);
        let message = format!("{:#}", scope.eval(&nested(64)).unwrap_err());
        assert!(message.contains("Too many nested parentheses"), "{message}");
    }
}
