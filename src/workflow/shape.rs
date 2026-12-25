//! The shape of a command: program names, subcommands and flag names. Every
//! other word, quoted text and script body is left out, so passwords, tokens
//! and file contents never reach the summary.
use std::collections::BTreeSet;

/// Programs whose next words name what they do.
const VERBS: [&str; 20] = [
    "apt",
    "brew",
    "bun",
    "cargo",
    "docker",
    "gh",
    "git",
    "go",
    "kubectl",
    "make",
    "npm",
    "npx",
    "pip",
    "pip3",
    "pnpm",
    "rustup",
    "swift",
    "systemctl",
    "uv",
    "yarn",
];
const WRAPPERS: [&str; 6] = ["command", "env", "nice", "nohup", "sudo", "time"];
/// Only this much of a command shapes its group.
const READ: usize = 4_000;
const SEGMENTS: usize = 4;

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    /// Quoted or substituted text.
    Text,
    Join(&'static str),
    Heredoc,
}

fn tokens(line: &str) -> Vec<Token> {
    let mut found = vec![];
    let mut word = String::new();
    let mut hidden = false;
    let mut chars = line.chars().peekable();
    macro_rules! end {
        () => {
            if hidden {
                found.push(Token::Text);
            } else if !word.is_empty() {
                found.push(Token::Word(std::mem::take(&mut word)));
            }
            word.clear();
            #[allow(unused_assignments)]
            {
                hidden = false;
            }
        };
    }
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' | '`' => {
                hidden = true;
                while let Some(next) = chars.next() {
                    if next == c {
                        break;
                    }
                    if next == '\\' && c != '\'' {
                        chars.next();
                    }
                }
            }
            '\\' => {
                hidden = true;
                chars.next();
            }
            '$' if chars.peek() == Some(&'(') => {
                hidden = true;
                let mut depth = 0;
                for next in chars.by_ref() {
                    match next {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    if depth == 0 {
                        break;
                    }
                }
            }
            '#' if word.is_empty() && !hidden => break,
            ' ' | '\t' => {
                end!();
            }
            ';' | '(' | ')' | '{' | '}' => {
                end!();
                found.push(Token::Join(";"));
            }
            '&' | '|' => {
                // `2>&1` and `&>` are redirections.
                if c == '&' && (word.ends_with('>') || chars.peek() == Some(&'>')) {
                    word.push(c);
                    continue;
                }
                end!();
                let double = chars.peek() == Some(&c);
                if double {
                    chars.next();
                }
                found.push(Token::Join(match (c, double) {
                    ('&', true) => "&&",
                    ('|', true) => "||",
                    ('|', false) => "|",
                    _ => ";",
                }));
            }
            '<' if chars.peek() == Some(&'<') => {
                chars.next();
                end!();
                if chars.peek() == Some(&'<') {
                    chars.next();
                } else {
                    found.push(Token::Heredoc);
                }
                break;
            }
            _ => word.push(c),
        }
    }
    end!();
    found
}

fn plain(word: &str, extra: &str, limit: usize) -> bool {
    !word.is_empty()
        && word.len() <= limit
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

/// A subcommand or a flag name: lowercase words, never a value.
fn verb(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_lowercase())
        && word.len() <= 20
        && word
            .chars()
            .all(|c| c.is_ascii_lowercase() || c == '-' || c == ':')
}

fn flag(word: &str) -> Option<String> {
    if let Some(long) = word.strip_prefix("--") {
        let name = long.split('=').next().unwrap_or_default();
        return (verb(name) && name.len() <= 24).then(|| format!("--{name}"));
    }
    let short = word.strip_prefix('-')?;
    // Longer ones can carry a value, as in `-pSECRET`. Numbers only split groups.
    (short.len() <= 2 && !short.is_empty() && short.chars().all(|c| c.is_ascii_alphabetic()))
        .then(|| word.to_owned())
}

/// The program and the parts of one simple command that describe it.
fn segment(words: &[&Token]) -> Option<String> {
    let mut rest = words.iter().peekable();
    let program = loop {
        let Token::Word(word) = rest.next()? else {
            return Some("…".into());
        };
        let assignment = word
            .split_once('=')
            .is_some_and(|(name, _)| plain(name, "_", 64));
        if assignment || WRAPPERS.contains(&word.as_str()) {
            continue;
        }
        if word == "timeout" {
            rest.next();
            continue;
        }
        break word.rsplit('/').next().unwrap_or_default();
    };
    // Changing folders and printing markers say nothing about the work.
    if matches!(
        program,
        "cd" | "export" | "set" | "echo" | "printf" | "true"
    ) {
        return None;
    }
    if matches!(program, "for" | "while" | "if" | "then" | "do" | "else") {
        return Some(format!("{program} …"));
    }
    if matches!(program, "done" | "fi") {
        return None;
    }
    if !plain(program, "._+-[", 32) {
        return Some("…".into());
    }
    let mut out = program.to_owned();
    let mut verbs = if VERBS.contains(&program) { 2 } else { 0 };
    let (mut flags, mut script, mut more) = (0, true, false);
    while let Some(token) = rest.next() {
        // Options ahead of the subcommand, as in `git -C dir log`, say nothing.
        if verbs == 2
            && let Token::Word(word) = token
            && word.starts_with('-')
        {
            if matches!(word.as_str(), "-C" | "-c" | "-n") {
                rest.next();
            }
            continue;
        }
        let Token::Word(word) = token else {
            verbs = 0;
            more = true;
            continue;
        };
        if word.contains(['>', '<']) {
            break;
        }
        if word == "--" {
            continue;
        }
        let file = word.rsplit('/').next().unwrap_or_default();
        if verbs > 0 && verb(word) {
            verbs -= 1;
            out = out + " " + word;
        } else if let Some(name) = flag(word) {
            if flags < 4 {
                flags += 1;
                out = out + " " + &name;
            }
        } else if script
            && plain(file, "._-", 48)
            && [".py", ".sh", ".js", ".mjs", ".ts", ".rb"]
                .iter()
                .any(|end| file.ends_with(end))
        {
            script = false;
            out = out + " " + file;
        } else {
            verbs = 0;
            more = true;
        }
    }
    if more {
        out.push_str(" …");
    }
    Some(out)
}

/// Module names a Python body imports, which tell one-off scripts apart.
fn imports(body: &str) -> String {
    let mut found = BTreeSet::new();
    for line in body.lines().take(60) {
        let line = line.trim_start();
        let names = match (line.strip_prefix("import "), line.strip_prefix("from ")) {
            (Some(list), _) => list.split(&[',', ';'][..]).collect(),
            (_, Some(from)) => vec![from],
            _ => continue,
        };
        for name in names {
            let name = name.split_whitespace().next().unwrap_or_default();
            if plain(name, "._", 32) && found.len() < 6 {
                found.insert(name);
            }
        }
    }
    found.into_iter().collect::<Vec<_>>().join(",")
}

fn clipped(mut text: String) -> String {
    // A backtick would end the code span around it.
    text = text.replace('`', "");
    if let Some((end, _)) = text.char_indices().nth(120) {
        text.truncate(end);
        text.push('…');
    }
    text
}

pub fn bash(command: &str) -> String {
    let end = command
        .char_indices()
        .nth(READ)
        .map_or(command.len(), |(at, _)| at);
    let command = &command[..end];
    let mut parts: Vec<(&str, String)> = vec![];
    let mut lines = command.lines();
    let mut join = ";";
    let mut script = None;
    while let Some(line) = lines.next() {
        let mut line = line.to_owned();
        // A trailing backslash continues the command.
        while line.ends_with('\\') {
            line.pop();
            let Some(next) = lines.next() else { break };
            line.push(' ');
            line.push_str(next);
        }
        // Text quoted over several lines must not read as commands.
        while open_quote(&line) {
            let Some(next) = lines.next() else { break };
            line.push(' ');
            line.push_str(next);
        }
        let tokens = tokens(&line);
        let mut words = vec![];
        let mut heredoc = false;
        for token in &tokens {
            match token {
                Token::Join(next) => {
                    if let Some(part) = segment(&words) {
                        parts.push((join, part));
                    }
                    words.clear();
                    join = next;
                }
                Token::Heredoc => heredoc = true,
                other => words.push(other),
            }
            if heredoc {
                break;
            }
        }
        if let Some(part) = segment(&words) {
            parts.push((join, part));
        }
        join = ";";
        if heredoc {
            // The rest is the body and whatever follows it.
            script = Some(lines.collect::<Vec<_>>().join("\n"));
            break;
        }
        if parts.len() > SEGMENTS {
            break;
        }
    }
    let more = parts.len() > SEGMENTS;
    let mut out = String::new();
    for (join, part) in parts.into_iter().take(SEGMENTS) {
        if !out.is_empty() {
            out = out + " " + join + " ";
        }
        out.push_str(&part);
    }
    if out.is_empty() {
        out.push_str("shell");
    }
    if let Some(body) = script {
        out.push_str(" <<script");
        if out.starts_with("python") || out.contains(" python") {
            let names = imports(&body);
            if !names.is_empty() {
                out = out + " (imports " + &names + ")";
            }
        }
    } else if more {
        out.push_str(" …");
    }
    clipped(out)
}

fn open_quote(line: &str) -> bool {
    let mut quote = None;
    let mut chars = line.chars();
    let mut start = true;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, '\'' | '"') => quote = Some(c),
            (None, '#') if start => return false,
            (None, '\\') | (Some('"'), '\\') => {
                chars.next();
            }
            (Some(open), c) if c == open => quote = None,
            _ => {}
        }
        start = c == ' ';
    }
    quote.is_some()
}

/// A Code Mode script by the helpers it calls and the commands it runs.
pub fn code(script: &str) -> String {
    let end = script
        .char_indices()
        .nth(READ)
        .map_or(script.len(), |(at, _)| at);
    let script = &script[..end];
    let mut found: Vec<String> = vec![];
    for (at, _) in script.match_indices('(') {
        let before = &script[..at];
        let start = before
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
            .map_or(0, |i| {
                i + before[i..].chars().next().map_or(1, char::len_utf8)
            });
        let name = &before[start..];
        let argument = script[at + 1..].trim_start();
        let part = match name {
            "bash" => match argument.chars().next() {
                Some(quote @ ('\'' | '"' | '`')) => {
                    let body = &argument[1..];
                    let body = &body[..body.find(quote).unwrap_or(body.len())];
                    format!("bash({})", bash(&body.replace("\\n", "\n")))
                }
                _ => "bash(…)".into(),
            },
            "patch" | "screen" | "fetch" | "image" => name.to_owned(),
            "tool" => {
                let inner = argument.trim_start_matches(['\'', '"', '`']);
                let inner: String = inner
                    .chars()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .collect();
                format!("tool({inner})")
            }
            _ => continue,
        };
        if !found.contains(&part) && found.len() < SEGMENTS {
            found.push(part);
        }
    }
    if found.is_empty() {
        return "code: script".into();
    }
    clipped(format!("code: {}", found.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_keep_the_work_and_drop_the_values() {
        for (command, shape) in [
            (
                "cd /Users/a/orbit && cargo test --workspace -- --nocapture 2>&1 | tail -40",
                "cargo test --workspace --nocapture | tail …",
            ),
            ("git -C ../x log --oneline -5", "git log --oneline …"),
            (
                "API_TOKEN=sk-live-abc123 curl -H 'Authorization: Bearer abc' https://x.test/v1?key=9",
                "curl -H …",
            ),
            (
                "mysql -phunter2 --password=hunter2 -u root mydb",
                "mysql --password -u …",
            ),
            (
                "echo hunter\nrg -n \"secret token\" src/ | head",
                "rg -n … | head",
            ),
            (
                "python3 - <<'EOF'\nimport json, sys\nfrom pathlib import Path\nprint('pw')\nEOF",
                "python3 … <<script (imports json,pathlib,sys)",
            ),
            (
                "python3 tools/report.py --since 2026-01-01",
                "python3 report.py --since …",
            ),
            ("printf 'a\nb hunter2\n' > f; wc -l f", "wc -l …"),
            (
                "git commit -m \"Fix login\n\nThe password was hunter2\"",
                "git commit -m …",
            ),
            (
                "sudo timeout 5 ./scripts/build.sh --release",
                "build.sh --release",
            ),
            ("grep -rn пароль /Users/кто", "grep -rn …"),
        ] {
            assert_eq!(bash(command), shape, "{command}");
        }
    }

    #[test]
    fn code_is_grouped_by_what_it_calls() {
        assert_eq!(
            code(
                "const a = bash('cargo test -q 2>&1'); patch(diff); tool(\"memory\", {op:'index'})"
            ),
            "code: bash(cargo test -q), patch, tool(memory)"
        );
        assert_eq!(code("return 1+1"), "code: script");
        assert_eq!(code("print('é'); é(1)"), "code: script");
    }
}
