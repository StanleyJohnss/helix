//! Recognize tool calls and embedded shell commands in Code Mode.
use super::{READ, SEGMENTS, Shapes, clipped};

/// The Helix tools a script can call by name. Any other text there is a value.
const TOOLS: &str = "help ask memory config artifact wait jobs agent workspace document research \
extensions screen gmail schedule video_read_call video_metadata_call";

/// Whether a `/` at `at` in JavaScript stands where a value does, and so opens
/// a regular expression rather than divides.
fn value_expected(chars: &[char], at: usize) -> bool {
    let end = chars[..at].iter().rposition(|c| !c.is_whitespace());
    let before = &chars[..end.map_or(0, |end| end + 1)];
    let word: String = {
        let start = before
            .iter()
            .rposition(|&c| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .map_or(0, |at| at + 1);
        before[start..].iter().collect()
    };
    if word.is_empty() {
        return !matches!(before.last(), Some(')' | ']' | '\'' | '"' | '`' | '.'));
    }
    matches!(
        word.as_str(),
        "return"
            | "typeof"
            | "case"
            | "of"
            | "in"
            | "delete"
            | "void"
            | "throw"
            | "new"
            | "instanceof"
            | "yield"
            | "await"
            | "else"
            | "do"
    )
}

/// The text of the JavaScript string that opens at `at`, and the place after it.
/// Substitutions in a template are replaced. `None` when it never closes, or
/// holds an escape that could spell a quote or a line break.
fn literal(chars: &[char], at: usize) -> (Option<String>, usize) {
    let quote = chars[at];
    let mut text = String::new();
    let mut at = at + 1;
    let mut spelt = false;
    while let Some(&c) = chars.get(at) {
        at += 1;
        if c == quote {
            return ((!spelt).then_some(text), at);
        }
        if c == '\\' {
            match chars.get(at) {
                Some('n') => text.push('\n'),
                Some('t') => text.push('\t'),
                Some('r' | '\n') => {}
                Some('x' | 'u' | '0'..='9') => spelt = true,
                Some(&other) => text.push(other),
                None => {}
            }
            at += 1;
        } else if quote == '`' && c == '$' && chars.get(at) == Some(&'{') {
            let mut depth = 0;
            while let Some(&c) = chars.get(at) {
                match c {
                    // A regular expression can hold a quote, so where the
                    // template ends is not certain.
                    '/' if value_expected(chars, at) => return (None, chars.len()),
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    '\'' | '"' | '`' => {
                        at = literal(chars, at).1;
                        continue;
                    }
                    _ => {}
                }
                at += 1;
                if depth == 0 {
                    break;
                }
            }
            text.push_str("$X");
        } else {
            text.push(c);
        }
    }
    (None, at)
}

impl Shapes {
    /// A Code Mode script by the helpers it calls and the commands it runs.
    pub fn code(&mut self, script: &str) -> String {
        let chars: Vec<char> = script.replace("\r\n", "\n").chars().take(READ).collect();
        let mut found: Vec<String> = vec![];
        let name_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.';
        let skip_space = |mut at: usize| {
            while chars.get(at).is_some_and(|c| c.is_whitespace()) {
                at += 1;
            }
            at
        };
        let mut at = 0;
        while let Some(&c) = chars.get(at) {
            match c {
                '\'' | '"' | '`' => at = literal(&chars, at).1,
                '/' if chars.get(at + 1) == Some(&'/') => {
                    while chars.get(at).is_some_and(|&c| c != '\n') {
                        at += 1;
                    }
                }
                '/' if chars.get(at + 1) == Some(&'*') => {
                    at += 2;
                    while at < chars.len() && !(chars[at] == '*' && chars.get(at + 1) == Some(&'/'))
                    {
                        at += 1;
                    }
                    at += 2;
                }
                // A quote inside a regular expression would shift where every
                // later string begins and ends.
                '/' if value_expected(&chars, at) => return "code: script".into(),
                c if name_char(c) => {
                    let start = at;
                    while chars.get(at).is_some_and(|&c| name_char(c)) {
                        at += 1;
                    }
                    let name: String = chars[start..at].iter().collect();
                    let open = skip_space(at);
                    if chars.get(open) != Some(&'(') {
                        continue;
                    }
                    let argument = skip_space(open + 1);
                    let quoted = matches!(chars.get(argument), Some('\'' | '"' | '`'));
                    let part = match name.as_str() {
                        "bash" => match quoted.then(|| literal(&chars, argument).0).flatten() {
                            Some(body) => format!("bash({})", self.bash(&body)),
                            None => "bash(…)".into(),
                        },
                        "patch" | "screen" | "fetch" | "image" => name,
                        "tool" => {
                            let inner: String = chars[argument..]
                                .iter()
                                .skip(1)
                                .take_while(|c| c.is_ascii_lowercase() || **c == '_')
                                .take(24)
                                .collect();
                            if quoted && TOOLS.split(' ').any(|tool| tool == inner) {
                                format!("tool({inner})")
                            } else {
                                "tool(…)".into()
                            }
                        }
                        _ => continue,
                    };
                    if !found.contains(&part) && found.len() < SEGMENTS {
                        found.push(part);
                    }
                }
                _ => at += 1,
            }
        }
        if found.is_empty() {
            return "code: script".into();
        }
        clipped(format!("code: {}", found.join(", ")))
    }
}
