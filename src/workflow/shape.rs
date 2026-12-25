//! The shape of a command: program names, known subcommands and flag names.
//! Everything that is not recognised becomes `…`. Quoted and substituted text,
//! groups, script bodies and whatever follows an unclosed quote or bracket are
//! left out, so passwords, tokens and file contents never reach the summary.
use std::collections::BTreeSet;

/// Programs with the subcommands that may appear: first word, then second.
const VERBS: &[(&str, &str, &str)] = &[
    (
        "apt",
        "autoremove install list remove search show update upgrade",
        "",
    ),
    (
        "brew",
        "bundle cleanup info install list outdated search services tap uninstall update upgrade",
        "list restart start stop",
    ),
    (
        "bun",
        "add build install remove run test update x",
        "build check dev format lint start test typecheck",
    ),
    (
        "cargo",
        "add bench build check clean clippy doc fetch fmt install llvm-cov metadata nextest publish remove run test tree update",
        "list run",
    ),
    (
        "docker",
        "build compose exec images inspect login logout logs network ps pull push restart rm rmi run start stop system volume",
        "build down exec inspect logs ls prune ps pull push restart run start stop up",
    ),
    (
        "gh",
        "api auth issue pr release repo run search workflow",
        "checks checkout close comment create diff download edit list login logout merge ready review run status view watch",
    ),
    (
        "git",
        "add apply bisect blame branch checkout cherry-pick clean clone commit config describe diff fetch grep init log ls-files ls-remote merge merge-base merge-tree mv pull push rebase reflog remote reset restore rev-list rev-parse revert rm show stash status submodule switch tag worktree",
        "add apply drop list pop prune push remove show status update",
    ),
    (
        "go",
        "build env fmt generate get install mod run test tool vet version",
        "download tidy vendor verify",
    ),
    (
        "kubectl",
        "apply config create delete describe diff exec explain get logs rollout scale top",
        "configmap configmaps deployment deployments events history namespace namespaces node nodes pod pods restart secret secrets service services status undo",
    ),
    (
        "make",
        "all build check clean dev docs fmt install lint release run test",
        "",
    ),
    (
        "npm",
        "add audit build ci config exec init install link list login logout outdated publish remove run start test uninstall update version view",
        "build check delete dev format get lint list set start test typecheck",
    ),
    (
        "npx",
        "eslint jest next playwright prettier tsc tsx vite vitest",
        "build check test",
    ),
    (
        "pip",
        "check download freeze install list show uninstall wheel",
        "",
    ),
    (
        "pip3",
        "check download freeze install list show uninstall wheel",
        "",
    ),
    (
        "pnpm",
        "add audit build ci dev exec install lint list outdated publish remove run start test update",
        "build check dev format lint start test typecheck",
    ),
    (
        "rustup",
        "component default show target toolchain update",
        "add install list remove uninstall",
    ),
    (
        "swift",
        "build package run test",
        "clean describe resolve update",
    ),
    (
        "systemctl",
        "daemon-reload disable enable list-units reload restart start status stop",
        "",
    ),
    (
        "uv",
        "add build lock pip publish python remove run sync tool venv",
        "compile install list pytest ruff sync uninstall",
    ),
    (
        "yarn",
        "add audit build dev install lint publish remove run start test upgrade",
        "build check dev format lint start test typecheck",
    ),
];
/// Options ahead of the subcommand that take the next word, as in `git -C dir log`.
const VALUE_FIRST: &[(&str, &[&str])] = &[
    ("git", &["-C", "-c"]),
    ("kubectl", &["-n", "--namespace", "--context"]),
    ("make", &["-C"]),
];
/// Options ahead of the subcommand that stand alone.
const QUIET: [&str; 5] = ["-q", "-v", "--locked", "--no-pager", "--offline"];
/// A wrapper, its options that take a value and those that stand alone.
const WRAPPERS: &[(&str, &[&str], &str)] = &[
    ("command", &[], "pvV"),
    ("env", &["-u", "-C", "--unset", "--chdir"], "iv0"),
    ("nice", &["-n", "--adjustment"], ""),
    ("nohup", &[], ""),
    (
        "sudo",
        &[
            "-u", "-g", "-h", "-p", "-C", "-D", "-r", "-t", "-U", "--user", "--group",
        ],
        "EHnPSikbsA",
    ),
    ("time", &["-o", "-f"], "pl"),
    ("timeout", &["-s", "-k", "--signal", "--kill-after"], "v"),
];
/// A flag with one of these in its name keeps the next word to itself.
const PRIVATE: [&str; 7] = ["auth", "cred", "key", "otp", "pass", "secret", "token"];
const INTERPRETERS: [&str; 9] = [
    "bash", "bun", "deno", "node", "python", "python3", "ruby", "sh", "zsh",
];
/// Only this much of a command shapes its group.
const READ: usize = 4_000;
const SEGMENTS: usize = 4;

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    /// Quoted, substituted or grouped text.
    Text,
    Join(&'static str),
    Heredoc,
}

/// One pass over a whole command, so quotes, brackets and script bodies that
/// span lines stay hidden.
struct Scan {
    chars: Vec<char>,
    at: usize,
    /// Script bodies that start at the next line break.
    pending: Vec<(String, bool)>,
    bodies: Vec<String>,
    tokens: Vec<Token>,
    word: String,
    hidden: bool,
    /// The next word is the target of a redirection.
    drop_next: bool,
}

impl Scan {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at + ahead).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek(0);
        self.at += 1;
        c
    }

    fn end(&mut self) {
        let word = std::mem::take(&mut self.word);
        let hidden = std::mem::take(&mut self.hidden);
        if !hidden && word.is_empty() {
            return;
        }
        if std::mem::take(&mut self.drop_next) {
            return;
        }
        // A `case` pattern can hold anything, so nothing after it is read.
        if word == "case" {
            self.at = self.chars.len();
        }
        self.tokens.push(if hidden {
            Token::Text
        } else {
            Token::Word(word)
        });
    }

    fn join(&mut self, join: &'static str) {
        self.end();
        self.drop_next = false;
        self.tokens.push(Token::Join(join));
    }

    /// Reads the delimiter after `<<`.
    fn heredoc(&mut self) {
        let strip = self.peek(0) == Some('-');
        if strip {
            self.at += 1;
        }
        while matches!(self.peek(0), Some(' ' | '\t')) {
            self.at += 1;
        }
        let mut delimiter = String::new();
        while let Some(c) = self.peek(0) {
            if c.is_whitespace() || ";|&<>()".contains(c) {
                break;
            }
            self.at += 1;
            if !matches!(c, '\'' | '"' | '\\') {
                delimiter.push(c);
            }
        }
        self.pending.push((delimiter, strip));
    }

    /// Takes the script bodies that start here.
    fn bodies(&mut self) {
        for (delimiter, strip) in std::mem::take(&mut self.pending) {
            let mut body = String::new();
            while self.at < self.chars.len() {
                let mut line = String::new();
                while let Some(c) = self.next() {
                    if c == '\n' {
                        break;
                    }
                    line.push(c);
                }
                let shown = if strip {
                    line.trim_start_matches('\t')
                } else {
                    &line
                };
                if shown == delimiter {
                    break;
                }
                body.push_str(&line);
                body.push('\n');
            }
            self.bodies.push(body);
        }
    }

    fn single(&mut self, escapes: bool) {
        while let Some(c) = self.next() {
            match c {
                '\'' => return,
                '\\' if escapes => self.at += 1,
                _ => {}
            }
        }
    }

    fn double(&mut self) {
        while let Some(c) = self.next() {
            match c {
                '"' => return,
                '\\' => self.at += 1,
                '`' => self.backtick(),
                '$' if self.peek(0) == Some('(') => {
                    self.at += 1;
                    self.group(')', 0);
                }
                '$' if self.peek(0) == Some('{') => {
                    self.at += 1;
                    self.group('}', 0);
                }
                _ => {}
            }
        }
    }

    fn backtick(&mut self) {
        while let Some(c) = self.next() {
            match c {
                '`' => return,
                '\\' => self.at += 1,
                _ => {}
            }
        }
    }

    fn comment(&mut self) {
        while self.peek(0).is_some_and(|c| c != '\n') {
            self.at += 1;
        }
    }

    /// Skips to the bracket that closes a group, or to the end of the command.
    fn group(&mut self, close: char, depth: usize) {
        if depth > 32 {
            self.at = self.chars.len();
            return;
        }
        let mut word = String::new();
        while let Some(c) = self.next() {
            if c.is_ascii_alphabetic() {
                word.push(c);
                continue;
            }
            if std::mem::take(&mut word) == "case" && close == ')' {
                self.at = self.chars.len();
                return;
            }
            match c {
                c if c == close => return,
                '(' => self.group(')', depth + 1),
                '{' => self.group('}', depth + 1),
                '\'' => self.single(false),
                '"' => self.double(),
                '`' => self.backtick(),
                '\\' => self.at += 1,
                '$' if self.peek(0) == Some('\'') => {
                    self.at += 1;
                    self.single(true);
                }
                '#' if self.at >= 2
                    && (self.chars[self.at - 2].is_whitespace()
                        || ";&|(".contains(self.chars[self.at - 2])) =>
                {
                    self.comment()
                }
                '<' if self.peek(0) == Some('<') && self.peek(1) != Some('<') => {
                    self.at += 1;
                    self.heredoc();
                }
                '<' if self.peek(0) == Some('<') => self.at += 2,
                '\n' => self.bodies(),
                _ => {}
            }
        }
    }

    fn run(&mut self) {
        while let Some(c) = self.next() {
            match c {
                '\n' => {
                    self.join(";");
                    self.bodies();
                }
                ' ' | '\t' | '\r' => self.end(),
                // A backslash before a line break continues the command.
                '\\' if self.peek(0) == Some('\n') => self.at += 1,
                '\\' => {
                    self.hidden = true;
                    self.at += 1;
                }
                '\'' => {
                    self.hidden = true;
                    self.single(false);
                }
                '"' => {
                    self.hidden = true;
                    self.double();
                }
                '`' => {
                    self.hidden = true;
                    self.backtick();
                }
                '$' if self.peek(0) == Some('\'') => {
                    self.hidden = true;
                    self.at += 1;
                    self.single(true);
                }
                '$' if matches!(self.peek(0), Some('(' | '{')) => {
                    self.hidden = true;
                    let close = if self.next() == Some('(') { ')' } else { '}' };
                    self.group(close, 0);
                }
                '(' | '{' => {
                    self.hidden = true;
                    self.group(if c == '(' { ')' } else { '}' }, 0);
                }
                // A bracket nothing opened: the rest cannot be read safely.
                ')' | '}' => {
                    self.join(";");
                    self.tokens.push(Token::Text);
                    return;
                }
                '#' if self.word.is_empty() && !self.hidden => self.comment(),
                '&' if self.peek(0) == Some('>') => self.redirect(),
                '&' if self.peek(0) == Some('&') => {
                    self.at += 1;
                    self.join("&&");
                }
                // Inside a word, as in a URL with a query, it starts no command.
                '&' if (self.at < 2 || self.chars[self.at - 2].is_whitespace())
                    || self.peek(0).is_none_or(char::is_whitespace) =>
                {
                    self.join(";");
                }
                '|' => {
                    if self.peek(0) == Some('|') {
                        self.at += 1;
                        self.join("||");
                    } else {
                        if self.peek(0) == Some('&') {
                            self.at += 1;
                        }
                        self.join("|");
                    }
                }
                ';' => self.join(";"),
                '<' if self.peek(0) == Some('<') && self.peek(1) != Some('<') => {
                    self.at += 1;
                    self.end();
                    self.heredoc();
                    self.tokens.push(Token::Heredoc);
                }
                '<' | '>' => self.redirect(),
                _ => self.word.push(c),
            }
        }
        self.end();
    }

    /// Drops a redirection with its file name.
    fn redirect(&mut self) {
        // The number in `2>` is not an argument.
        if self.word.chars().all(|c| c.is_ascii_digit()) {
            self.word.clear();
        }
        self.end();
        while matches!(self.peek(0), Some('<' | '>' | '&' | '|')) {
            self.at += 1;
        }
        self.drop_next = true;
    }
}

fn plain(word: &str, extra: &str, limit: usize) -> bool {
    !word.is_empty()
        && word.len() <= limit
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

fn flag(word: &str) -> Option<String> {
    if let Some(long) = word.strip_prefix("--") {
        let name = long.split('=').next().unwrap_or_default();
        return (name.starts_with(|c: char| c.is_ascii_lowercase())
            && name.len() <= 24
            && name.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
        .then(|| format!("--{name}"));
    }
    let short = word.strip_prefix('-')?;
    // Longer ones can carry a value, as in `-pSECRET`.
    if short.is_empty() || short.len() > 2 || !short.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let end = if short.starts_with(['p', 'u']) {
        2
    } else {
        word.len()
    };
    Some(word[..end].to_owned())
}

fn keeps_next(flag: &str) -> bool {
    !flag.contains('=')
        && (matches!(flag, "-p" | "-u" | "-w" | "-H" | "-d" | "-a")
            || PRIVATE.iter().any(|name| flag.contains(name)))
}

/// Steps over a wrapper's own options. `None` when one of them is unknown,
/// since its value could then pass for the program.
fn unwrap<'a>(
    (name, values, alone): &(&str, &[&str], &str),
    words: &mut std::iter::Peekable<impl Iterator<Item = &'a &'a Token>>,
) -> Option<()> {
    while let Some(Token::Word(word)) = words.peek().map(|t| **t) {
        let Some(short) = word.strip_prefix('-') else {
            break;
        };
        words.next();
        if word == "--" {
            break;
        }
        let boolean = |c: char| alone.contains(c) || c.is_ascii_digit();
        if values.contains(&word.as_str()) {
            words.next();
        } else if word.starts_with("--") {
            if !word.contains('=') && !matches!(word.as_str(), "--foreground" | "--preserve-status")
            {
                return None;
            }
        } else if values.iter().any(|v| v.len() == 2 && word.starts_with(v)) {
            // The value is attached, as in `-n10`.
        } else if !short.chars().all(boolean) {
            let last = short.chars().last()?;
            let bundle = short[..short.len() - last.len_utf8()].chars().all(boolean);
            if !bundle || !values.contains(&format!("-{last}").as_str()) {
                return None;
            }
            words.next();
        }
    }
    if *name == "timeout" {
        words.next();
    }
    Some(())
}

/// The program and the parts of one simple command that describe it.
fn segment(words: &[&Token]) -> Option<String> {
    let mut rest = words.iter().peekable();
    let mut wrapper = None;
    let program = loop {
        let Some(token) = rest.next() else {
            return wrapper;
        };
        let Token::Word(word) = token else {
            return Some("…".into());
        };
        let assignment = word
            .split_once('=')
            .is_some_and(|(name, _)| plain(name.trim_end_matches('+'), "_", 64));
        if assignment || word == "!" {
            continue;
        }
        if let Some(known) = WRAPPERS.iter().find(|w| w.0 == word) {
            wrapper = Some(word.clone());
            if unwrap(known, &mut rest).is_none() {
                return Some(format!("{word} …"));
            }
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
    if matches!(
        program,
        "case" | "for" | "while" | "if" | "then" | "do" | "else" | "elif"
    ) {
        return Some(format!("{program} …"));
    }
    if matches!(program, "done" | "fi" | "esac") {
        return None;
    }
    if !plain(program, "._+-[", 32) {
        return Some("…".into());
    }
    let mut out = program.to_owned();
    let verbs = VERBS.iter().find(|v| v.0 == program);
    let value_first = VALUE_FIRST
        .iter()
        .find(|v| v.0 == program)
        .map_or(&[][..], |v| v.1);
    // How many subcommands were taken, and whether another may follow.
    let (mut taken, mut open) = (0, verbs.is_some());
    let mut script = INTERPRETERS.contains(&program);
    let (mut flags, mut more) = (0, false);
    while let Some(token) = rest.next() {
        let Token::Word(word) = token else {
            (open, script, more) = (false, false, true);
            continue;
        };
        if word == "--" {
            (open, script) = (false, false);
            continue;
        }
        if word.starts_with('-') {
            if open && taken == 0 {
                if value_first.contains(&word.as_str()) {
                    rest.next();
                    continue;
                }
                if QUIET.contains(&word.as_str()) {
                    continue;
                }
            }
            // After any option a word may be its value, not a subcommand.
            (open, script) = (false, false);
            match flag(word) {
                Some(name) if flags < 4 => {
                    flags += 1;
                    out = out + " " + &name;
                }
                _ => more = true,
            }
            if keeps_next(word) && rest.next().is_some() {
                more = true;
            }
            continue;
        }
        let known = verbs.is_some_and(|(_, first, second)| {
            let list = if taken == 0 { first } else { second };
            open && taken < 2 && list.split(' ').any(|verb| verb == word)
        });
        let file = word.rsplit('/').next().unwrap_or_default();
        if known {
            taken += 1;
            out = out + " " + word;
        } else if script
            && plain(file, "._-", 48)
            && [".py", ".sh", ".js", ".mjs", ".ts", ".rb"]
                .iter()
                .any(|end| file.ends_with(end))
        {
            out = out + " " + file;
            (open, script) = (false, false);
        } else {
            (open, script, more) = (false, false, true);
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
    let mut scan = Scan {
        chars: command.chars().take(READ).collect(),
        at: 0,
        pending: vec![],
        bodies: vec![],
        tokens: vec![],
        word: String::new(),
        hidden: false,
        drop_next: false,
    };
    scan.run();
    let mut parts: Vec<(&str, String)> = vec![];
    let (mut words, mut join, mut script) = (vec![], ";", false);
    for token in scan.tokens.iter().chain([&Token::Join(";")]) {
        match token {
            Token::Join(next) => {
                if let Some(part) = segment(&words) {
                    parts.push((join, part));
                    join = next;
                } else if *next != ";" {
                    join = next;
                }
                words.clear();
            }
            Token::Heredoc => script = true,
            other => words.push(other),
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
    if script {
        out.push_str(" <<script");
        if out.starts_with("python") || out.contains(" python") {
            let names = scan.bodies.first().map_or_else(String::new, |b| imports(b));
            if !names.is_empty() {
                out = out + " (imports " + &names + ")";
            }
        }
    }
    if more {
        out.push_str(" …");
    }
    clipped(out)
}

/// The text of the JavaScript string that opens at `at`, and the place after it.
/// Substitutions in a template are replaced. `None` when it never closes.
fn literal(chars: &[char], at: usize) -> (Option<String>, usize) {
    let quote = chars[at];
    let mut text = String::new();
    let mut at = at + 1;
    while let Some(&c) = chars.get(at) {
        at += 1;
        if c == quote {
            return (Some(text), at);
        }
        if c == '\\' {
            match chars.get(at) {
                Some('n') => text.push('\n'),
                Some('t') => text.push('\t'),
                Some('r' | '\n') => {}
                Some(&other) => text.push(other),
                None => {}
            }
            at += 1;
        } else if quote == '`' && c == '$' && chars.get(at) == Some(&'{') {
            let mut depth = 0;
            while let Some(&c) = chars.get(at) {
                match c {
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

/// A Code Mode script by the helpers it calls and the commands it runs.
pub fn code(script: &str) -> String {
    let chars: Vec<char> = script.chars().take(READ).collect();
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
                while at < chars.len() && !(chars[at] == '*' && chars.get(at + 1) == Some(&'/')) {
                    at += 1;
                }
                at += 2;
            }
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
                        Some(body) => format!("bash({})", bash(&body)),
                        None => "bash(…)".into(),
                    },
                    "patch" | "screen" | "fetch" | "image" => name,
                    "tool" => {
                        let inner: String = chars[argument..]
                            .iter()
                            .skip(usize::from(quoted))
                            .take_while(|c| c.is_ascii_lowercase() || **c == '_')
                            .take(24)
                            .collect();
                        format!("tool({inner})")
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

    const MARKER: &str = "zzmarker";

    /// Where a value can sit. `M` stands for it.
    const PLACES: [&str; 57] = [
        "{p} M",
        "{p} a b M",
        "{p} -x M",
        "{p} --flag M",
        "{p} --flag=M",
        "{p} -x=M",
        "{p} -pM",
        "{p} -u bob -p M",
        "{p} --password M",
        "{p} --password -M",
        "{p} --token --M",
        "{p} --otp M",
        "{p} --token M sub",
        "{p} --password=M",
        "{p} 'M'",
        "{p} \"M\"",
        "{p} $'it\\'s\nM x\ny'",
        "{p} \"a\nM\nb\"",
        "{p} 'open\nM",
        "{p} \"open\nM",
        "{p} $(echo\nM\n)",
        "{p} $(open\nM",
        "{p} (M)",
        "{p} (open\nM",
        "{p} { M; }",
        "{p} {\nM",
        "{p} `open\nM",
        "{p} \"$(cat <<'EOF'\nFix \"login\" (M)\nM now)\nEOF\n)\"",
        "X=$(cat <<'EOF'\nM\nanother line\nEOF\n)\n{p} x",
        "KEYS=(M M); {p} x",
        "KEYS=(\nM\n); {p} x",
        "{p} ${X-M}",
        "{p} ${X:-\"}\nM\"}",
        "{p} <<EOF\nM\nEOF\n{p} z",
        "{p} <<-END\n\tM\n\tEND",
        "{p} <<EOF\nM",
        "{p} <<< M",
        "{p} > M",
        "{p} 2>>M x",
        "{p} < M",
        "{p} # M",
        "{p} \\\n M",
        "{p} a?b=1&M",
        "https_proxy=http://u:M@h {p}",
        "export T=M; {p}",
        "echo M | {p} x",
        "printf M && {p}",
        "sudo -u M {p}",
        "sudo -uroot {p} M",
        "timeout -s M 5 {p}",
        "nice -n M {p}",
        "env -u M {p}",
        "case x in M) {p} M;; esac",
        "for a in M; do {p} M; done",
        "if {p} M; then {p} M; fi",
        "{p} $(case x in a) M;; esac) M",
        "f() { {p} M; }; f M",
    ];

    const PROGRAMS: [&str; 24] = [
        "docker login",
        "npm login",
        "npm publish",
        "uv publish",
        "kubectl",
        "kubectl get pods",
        "curl",
        "curl https://h",
        "mysql",
        "git",
        "git checkout",
        "gh auth login",
        "cargo test",
        "python3",
        "python3 run.py",
        "bash -c",
        "ssh host",
        "psql -c",
        "security add-generic-password",
        "npm config set password",
        "kubectl create secret generic db",
        "make",
        "brew install",
        "./deploy.sh",
    ];

    /// `text` as a JavaScript string between `quote`s.
    fn literal(text: &str, quote: char) -> String {
        let mut out = String::from(quote);
        for c in text.chars() {
            match c {
                '\n' => out.push_str("\\n"),
                '\\' => out.push_str("\\\\"),
                '$' if quote == '`' => out.push_str("\\$"),
                c if c == quote => {
                    out.push('\\');
                    out.push(c);
                }
                c => out.push(c),
            }
        }
        out.push(quote);
        out
    }

    #[test]
    fn a_value_in_any_argument_position_never_reaches_the_shape() {
        let mut leaks = vec![];
        for place in PLACES {
            for program in PROGRAMS {
                let command = place.replace("{p}", program).replace('M', MARKER);
                let shapes = [
                    bash(&command),
                    code(&format!(
                        "const p='bash('; bash({})",
                        literal(&command, '\'')
                    )),
                    code(&format!("// it's\nbash({})", literal(&command, '"'))),
                    code(&format!("await bash({})", literal(&command, '`'))),
                    code(&format!(
                        "bash(`x ${{ '{MARKER}' }} ` + y); bash({}",
                        literal(&command, '\'')
                    )),
                ];
                for shape in shapes {
                    if shape.contains(MARKER) {
                        leaks.push(format!("{command:?} => {shape}"));
                    }
                }
            }
        }
        assert!(
            leaks.is_empty(),
            "{} leaks:\n{}",
            leaks.len(),
            leaks[..leaks.len().min(60)].join("\n")
        );
    }

    #[test]
    fn hostile_commands_keep_their_values() {
        for command in [
            "docker login -u bob -p zzmarker registry.test",
            "KEYS=(zzmarker abc123); run",
            "SECRET=$(cat <<'EOF'\nzzmarker\nEOF\n)\ncurl x",
            "git commit -m \"$(cat <<'EOF'\nSay \"why\" (zzmarker)\nzzmarker\nEOF\n)\"",
            "gh pr create --body \"$(cat <<'EOF'\nUse `x` and \"y\"\nzzmarker\nEOF\n)\"",
            "x=$(ls;# )\nzzmarker\n)",
            "x=$(ls #)\nzzmarker\n)",
            "x=$((1<<2))\ny=$(\nzzmarker\n)",
            "curl https://u:zzmarker@x.test/a?b=1&zzmarker",
            "git push https://bob:zzmarker@x.test/r.git",
            "echo zzmarker | docker login --password-stdin",
            "cat > .env <<EOF\nA=zzmarker\nEOF\ncurl z",
            "cat <<\"E F\"\nzzmarker\nE F",
            "python3 -c \"\nx='it''s'\nzzmarker\"",
            "cat file \\\n && mysql -pzzmarker",
            "printf %s $'it\\'s\\nzzmarker x\\ny'",
            "kubectl create secret generic db --from-literal=password=zzmarker",
            "security add-generic-password -a me -s x -w zzmarker",
            "coproc { zzmarker; }\n) zzmarker",
        ] {
            let shape = bash(command);
            assert!(!shape.contains("zzmarker"), "{command:?} => {shape}");
        }
        assert!(!code("bash('X=$(cat <<EOF\\nzzmarker\\nEOF\\n)')").contains("zzmarker"));
    }

    #[test]
    fn wrappers_and_options_keep_the_command() {
        for (command, shape) in [
            ("sudo -u x psql -c \"x\"", "psql -c …"),
            ("sudo -Eu postgres psql", "psql"),
            ("timeout -s KILL 5 cargo test", "cargo test"),
            ("nice -n 10 cargo build", "cargo build"),
            ("cargo -q test -p web", "cargo test -p …"),
            ("kubectl -n prod get pods", "kubectl get pods"),
            ("npm run build", "npm run build"),
            ("git stash pop", "git stash pop"),
            ("(cd web && npm test)", "…"),
            ("cargo test 2>&1 > log.txt", "cargo test"),
            ("make build", "make build"),
            ("git checkout acme-merger-secret", "git checkout …"),
            ("npm config set password hunterpass", "npm config set …"),
        ] {
            assert_eq!(bash(command), shape, "{command}");
        }
    }
}
