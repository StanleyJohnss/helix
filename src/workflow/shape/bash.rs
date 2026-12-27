//! Summarize shell commands, including Python imports in heredocs.
use super::scan::{Token, scan};
use super::{SEGMENTS, Shapes, clipped};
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
/// Options ahead of a subcommand that take the next word, as in `git -C dir log`.
/// They are keyed by what has been read so far.
const VALUE_FIRST: &[(&str, &[&str])] = &[
    ("docker compose", &["-f", "--file", "-p", "--project-name"]),
    ("git", &["-C", "-c"]),
    ("kubectl", &["-n", "--namespace", "--context"]),
    ("make", &["-C"]),
    ("npm", &["--prefix"]),
    ("pnpm", &["--filter", "-F", "-C", "--dir"]),
    ("yarn", &["--cwd"]),
];
/// Options ahead of the subcommand that stand alone.
const QUIET: [&str; 5] = ["-q", "-v", "--locked", "--no-pager", "--offline"];
/// Test harness flags, shown after the `--` of `cargo test`.
const HARNESS: [&str; 7] = [
    "--exact",
    "--ignored",
    "--include-ignored",
    "--list",
    "--nocapture",
    "--show-output",
    "--test-threads",
];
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
/// An interpreter with its one-letter and long options that take no value.
/// The script name after them is kept.
const INTERPRETERS: &[(&str, &str, &[&str])] = &[
    ("bash", "efilnuvx", &["--norc", "--noprofile", "--posix"]),
    ("bun", "", &["--bun", "--hot", "--watch"]),
    ("deno", "q", &["--quiet"]),
    (
        "node",
        "",
        &[
            "--enable-source-maps",
            "--no-warnings",
            "--trace-warnings",
            "--watch",
        ],
    ),
    ("python", "BbdEhIiOPqsSuvx", &[]),
    ("python3", "BbdEhIiOPqsSuvx", &[]),
    ("ruby", "vw", &["--verbose"]),
    ("sh", "efilnuvx", &[]),
    ("zsh", "efilnuvx", &[]),
];
/// Modules that `python -m` may name.
const MODULES: [&str; 6] = [
    "http.server",
    "json.tool",
    "pip",
    "pytest",
    "unittest",
    "venv",
];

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

/// Whether the interpreter option takes no value.
fn alone(word: &str, (_, letters, long): &(&str, &str, &[&str])) -> bool {
    long.contains(&word)
        || word
            .strip_prefix('-')
            .is_some_and(|short| !short.is_empty() && short.chars().all(|c| letters.contains(c)))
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

/// One simple command as it appears in the shape.
struct Part {
    text: String,
    /// It is Python that reads its code from the script body.
    python: bool,
}

impl From<String> for Part {
    fn from(text: String) -> Self {
        Self {
            text,
            python: false,
        }
    }
}

impl Shapes {
    /// The program and the parts of one simple command that describe it.
    fn segment(&mut self, words: &[&Token]) -> Option<Part> {
        let mut rest = words.iter().peekable();
        let mut wrapper: Option<String> = None;
        let program = loop {
            let Some(token) = rest.next() else {
                return wrapper.map(Part::from);
            };
            let Token::Word(word) = token else {
                return Some(Part::from("…".to_owned()));
            };
            let assignment = word
                .split_once('=')
                .is_some_and(|(name, _)| plain(name.trim_end_matches('+'), "_", 64));
            // What follows these words is a command of its own.
            if assignment
                || matches!(
                    word.as_str(),
                    "!" | "if" | "then" | "elif" | "else" | "while" | "until" | "do"
                )
            {
                continue;
            }
            if let Some(known) = WRAPPERS.iter().find(|w| w.0 == word) {
                wrapper = Some(word.clone());
                if unwrap(known, &mut rest).is_none() {
                    return Some(Part::from(format!("{word} …")));
                }
                continue;
            }
            break word.as_str();
        };
        let path = program.contains('/');
        let program = program.rsplit('/').next().unwrap_or_default();
        // Changing folders and printing markers say nothing about the work, and a
        // loop header holds only values.
        if matches!(
            program,
            "cd" | "export" | "set" | "echo" | "printf" | "true" | "for" | "done" | "fi" | "esac"
        ) {
            return None;
        }
        if program == "case" {
            return Some(Part::from("case …".to_owned()));
        }
        // A script given by path keeps its file name, like one an interpreter runs.
        let script_file = path && plain(program, "._-", 48) && is_script(program);
        if !script_file && !(plain(program, "._+-[:", 32) && self.known(program)) {
            return Some(Part::from(self.placeholder(program)));
        }
        let mut out = program.to_owned();
        let mut verbs = VERBS.iter().find(|v| v.0 == program);
        // How many subcommands were taken, and whether another may follow.
        let (mut taken, mut open) = (0, verbs.is_some());
        let interpreter = INTERPRETERS.iter().find(|i| i.0 == program);
        let mut script = interpreter.is_some();
        let python = matches!(program, "python" | "python3");
        let mut stdin = python;
        let (mut flags, mut more) = (0, false);
        // Words after `--` are data. `cargo test` still takes flags there.
        let mut positional = false;
        while let Some(token) = rest.next() {
            let Token::Word(word) = token else {
                (open, script, stdin, more) = (false, false, false, true);
                continue;
            };
            if word == "--" {
                (open, script, positional) = (false, false, true);
                continue;
            }
            let harness = HARNESS.contains(&word.split('=').next().unwrap_or_default())
                && (out.starts_with("cargo test") || out.starts_with("cargo nextest"));
            if positional && !harness {
                more = true;
                continue;
            }
            if word == "-" && script {
                // The code comes from standard input, and what follows is for it.
                (script, more) = (false, true);
                continue;
            }
            if word.starts_with('-') {
                if script && python && word == "-m" {
                    stdin = false;
                    script = false;
                    let module = rest.peek().and_then(|next| match next {
                        Token::Word(name) => MODULES.iter().find(|known| *known == name),
                        _ => None,
                    });
                    out.push_str(" -m");
                    if let Some(module) = module {
                        rest.next();
                        out = out + " " + module;
                        if *module == "pip" {
                            verbs = VERBS.iter().find(|v| v.0 == "pip");
                            (open, taken) = (true, 0);
                        }
                    }
                    continue;
                }
                if open {
                    let key = if taken == 0 { program } else { &out };
                    let values = VALUE_FIRST
                        .iter()
                        .find(|v| v.0 == key)
                        .map_or(&[][..], |v| v.1);
                    let name = word.split_once('=').map_or(word.as_str(), |(name, _)| name);
                    if values.contains(&name) {
                        if name == word {
                            rest.next();
                        }
                        continue;
                    }
                    if taken == 0 && QUIET.contains(&word.as_str()) {
                        continue;
                    }
                    if program == "make"
                        && word
                            .strip_prefix("-j")
                            .is_some_and(|jobs| jobs.chars().all(|c| c.is_ascii_digit()))
                    {
                        let count = |token: &&&Token| match token {
                            Token::Word(next) => next.chars().all(|c| c.is_ascii_digit()),
                            _ => false,
                        };
                        if word == "-j" {
                            rest.next_if(count);
                        }
                        continue;
                    }
                }
                let boolean = script && interpreter.is_some_and(|known| alone(word, known));
                // After any other option a word may be its value.
                open = false;
                if !boolean {
                    (script, stdin) = (false, stdin && !script);
                }
                match flag(word) {
                    Some(name) if flags < 4 => {
                        flags += 1;
                        out = out + " " + &name;
                    }
                    _ => more = true,
                }
                if !boolean && keeps_next(word) && rest.next().is_some() {
                    more = true;
                }
                continue;
            }
            // The first plain word after `python` is its script.
            stdin &= !script;
            let known = verbs.is_some_and(|(_, first, second)| {
                let list = if taken == 0 { first } else { second };
                open && taken < 2 && list.split(' ').any(|verb| verb == word)
            });
            let file = word.rsplit('/').next().unwrap_or_default();
            if known {
                taken += 1;
                out = out + " " + word;
                // What `bun add` takes is a package, however it is spelt.
                script &= word == "run";
            } else if script && plain(file, "._-", 48) && is_script(file) {
                out = out + " " + file;
                (open, script) = (false, false);
            } else {
                (open, script, more) = (false, false, true);
            }
        }
        if more {
            out.push_str(" …");
        }
        Some(Part {
            text: out,
            python: stdin,
        })
    }
}

fn is_script(file: &str) -> bool {
    [".py", ".sh", ".js", ".mjs", ".ts", ".rb"]
        .iter()
        .any(|end| file.ends_with(end))
}

/// A dotted module name, as Python spells one.
fn module(name: &str) -> bool {
    plain(name, "._", 32) && !name.starts_with(|c: char| c.is_ascii_digit())
}

/// `name` or `name as other`.
fn alias(item: &str) -> Option<&str> {
    let mut words = item.split_whitespace();
    let name = words.next().filter(|name| module(name))?;
    match (words.next(), words.next(), words.next()) {
        (None, ..) => Some(name),
        (Some("as"), Some(other), None) if module(other) => Some(name),
        _ => None,
    }
}

/// The modules one line imports, or `None` when it is something else.
fn imported(line: &str) -> Option<Vec<&str>> {
    if let Some(list) = line.strip_prefix("import ") {
        return list.split(',').map(alias).collect();
    }
    let (name, list) = line.strip_prefix("from ")?.split_once(" import ")?;
    let list = list
        .trim()
        .trim_start_matches('(')
        .trim_end_matches([')', ',']);
    let named = list.is_empty() || list == "*" || list.split(',').all(|n| alias(n).is_some());
    (named && module(name.trim())).then(|| vec![name.trim()])
}

/// Module names at the top of a Python script, which tell one-off scripts apart.
/// Reading stops at the first other line, so no string or data is mistaken for one.
fn imports(body: &str) -> String {
    let mut found = BTreeSet::new();
    'lines: for line in body.lines().take(60) {
        let line = line.split('#').next().unwrap_or_default();
        for statement in line.split(';').map(str::trim) {
            if statement.is_empty() {
                continue;
            }
            // An indented or unfinished statement ends the block too.
            let Some(names) = imported(statement) else {
                break 'lines;
            };
            for name in names {
                if found.len() < 6 {
                    found.insert(name);
                }
            }
        }
        if line.trim_end().ends_with(['(', '\\']) {
            break;
        }
    }
    found.into_iter().collect::<Vec<_>>().join(",")
}

impl Shapes {
    pub fn bash(&mut self, command: &str) -> String {
        let (tokens, bodies) = scan(command);
        let mut parts: Vec<(&str, String)> = vec![];
        let (mut words, mut join, mut body) = (vec![], ";", None);
        let (mut script, mut names) = (false, String::new());
        for token in tokens.iter().chain([&Token::Join(";")]) {
            match token {
                Token::Join(next) => {
                    if let Some(part) = self.segment(&words) {
                        if part.python
                            && names.is_empty()
                            && let Some(text) = body.and_then(|at: usize| bodies.get(at))
                        {
                            names = imports(text);
                        }
                        parts.push((join, part.text));
                        join = next;
                    } else if *next != ";" {
                        join = next;
                    }
                    words.clear();
                    body = None;
                }
                Token::Heredoc(at) => (script, body) = (true, Some(*at)),
                // A later redirection replaces the script body as input.
                Token::Input => body = None,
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
            if !names.is_empty() {
                out = out + " (imports " + &names + ")";
            }
        }
        if more {
            out.push_str(" …");
        }
        clipped(out)
    }
}

/// Estimate file operands without running a shell or walking the project.
/// The scanner already skips comments, redirections, quoted text and heredocs.
/// Never use this approximation to execute a command or decide its outcome.
pub(crate) fn read_paths(command: &str, cwd: &std::path::Path) -> Vec<std::path::PathBuf> {
    let (tokens, _) = scan(command);
    let mut paths = Vec::new();
    let mut dir = cwd.to_owned();
    for segment in tokens.split(|t| matches!(t, Token::Join(_))) {
        let [Token::Word(program), args @ ..] = segment else {
            continue;
        };
        let program = program.rsplit('/').next().unwrap_or_default();
        let mut pattern = match program {
            "cd" => {
                let [Token::Word(path)] = args else { break };
                if path.contains(['$', '~', '*', '?', '[']) || path.starts_with('-') {
                    break;
                }
                dir.push(path);
                continue;
            }
            "cat" | "nl" | "head" | "tail" | "wc" => false,
            "sed" | "awk" | "grep" | "rg" => true,
            _ => continue,
        };
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            if let Token::Word(flag) = arg
                && flag.starts_with('-')
            {
                match (program, flag.as_str()) {
                    ("head" | "tail", "-n" | "-c" | "--lines" | "--bytes")
                    | ("rg" | "grep", "-A" | "-B" | "-C" | "-m" | "-t" | "-g")
                    | ("awk", "-F" | "-v") => {
                        rest.next();
                    }
                    ("sed" | "rg" | "grep", "-e" | "-f") => {
                        rest.next();
                        pattern = false;
                    }
                    ("sed", opt) if opt.starts_with("-i") => break,
                    _ => {}
                }
                continue;
            }
            if std::mem::take(&mut pattern) {
                continue;
            }
            let Token::Word(file) = arg else { continue };
            if file.contains(['$', '~', '*', '?', '[']) || file.ends_with('/') {
                continue;
            }
            let path = dir.join(file);
            // Search tools also accept directory roots. Avoid treating "rg ... src"
            // and "rg ... ." as reads of a single file.
            if matches!(program, "rg" | "grep") && path.extension().is_none() {
                continue;
            }
            paths.push(path.components().collect());
        }
    }
    paths
}
