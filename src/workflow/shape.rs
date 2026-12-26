//! The shape of a command: program names, known subcommands and flag names.
//! A program is named only if it is common or installed here, and everything
//! else that is not recognised becomes `…`. Quoted and substituted text,
//! groups, script bodies and whatever follows an unclosed quote or bracket are
//! left out, so passwords, tokens and file contents never reach the summary.
use std::collections::{BTreeSet, HashMap, HashSet};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

/// Shell builtins and common programs, named even where they are not installed.
const COMMON: &str = "[ [[ . : alias bg break builtin cd command continue declare dirs eval exec exit export fg getopts hash history jobs let local popd printf pushd pwd read readonly return set shift shopt source test trap type typeset ulimit umask unalias unset wait echo true false \
 ansible apt awk aws az base64 basename bash bc brew bun bundle bzip2 cargo cat cc chmod chown clang cmake cmp codesign column comm convert cp curl cut date dd defaults deno df diff dig dirname docker du env expr ffmpeg ffprobe file find fmt fold gcc gcloud gem gh git go grep gunzip gzip head helm host hostname id ifconfig install join jq kill killall kubectl launchctl less ln ls lsof make man md5 mkdir mktemp more mv mysql nc netstat ninja nl node nohup npm npx od open openssl osascript paste patch perl ping pip pip3 pkill plutil pnpm podman ps psql python python3 readlink realpath rg rm rmdir rsync ruby rustc rustup scp security sed seq sh sha1sum sha256sum shasum sips sleep sort split sqlite3 ssh stat strings sudo swift swiftc sync systemctl tail tar tee terraform time timeout top touch tr traceroute tree uname uniq unzip uv wc wget which whoami xargs xcodebuild xcrun xxd yarn yes yq zip zsh";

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
/// Only this much of a command shapes its group.
const READ: usize = 4_000;
/// The Helix tools a script can call by name. Any other text there is a value.
const TOOLS: &str = "help ask memory config artifact wait jobs agent workspace document research \
extensions screen gmail schedule video_read_call video_metadata_call";
const SEGMENTS: usize = 4;

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    /// Quoted, substituted or grouped text.
    Text,
    Join(&'static str),
    /// A script body, by its place in the order they appear.
    Heredoc(usize),
    /// Input redirected from somewhere else.
    Input,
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
        let quote = self.peek(0).filter(|c| matches!(c, '\'' | '"'));
        // `<<\EOF` quotes a delimiter as well.
        let escaped = self.peek(0) == Some('\\')
            && self
                .peek(1)
                .is_some_and(|c| c.is_ascii_alphanumeric() || "_-.".contains(c));
        if quote.is_some() || escaped {
            self.at += 1;
        }
        let mut delimiter = String::new();
        while let Some(c) = self.peek(0) {
            if !(c.is_ascii_alphanumeric() || "_-.".contains(c)) {
                break;
            }
            self.at += 1;
            delimiter.push(c);
        }
        let closed = quote.is_none_or(|quote| self.next() == Some(quote));
        let ended = self
            .peek(0)
            .is_none_or(|c| c.is_whitespace() || ";|&<>()".contains(c));
        // Where any other delimiter ends the body is not certain.
        if delimiter.is_empty() || !closed || !ended {
            self.at = self.chars.len();
            return;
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
                '$' if self.peek(0) == Some('$') => self.at += 1,
                '$' if self.peek(0) == Some('(') => {
                    self.at += 1;
                    self.parenthesis(0);
                }
                '$' if self.peek(0) == Some('{') => {
                    self.at += 1;
                    self.group('}', 0, true, false);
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

    /// Skips `((…))` on one line, where `<<` shifts instead of starting a
    /// script. Anything that could be a command inside is left to `group`.
    fn arithmetic(&mut self) -> bool {
        let mut depth = 1;
        for (offset, &c) in self.chars[self.at..].iter().enumerate() {
            match c {
                '(' => depth += 1,
                ')' if depth == 2 => {
                    let closed = self.peek(offset + 1) == Some(')');
                    if closed {
                        self.at += offset + 2;
                    }
                    return closed;
                }
                ')' => depth -= 1,
                c if c.is_ascii_alphanumeric() || " \t_+-*/%<>=&|^!~?:,.${}[]#".contains(c) => {}
                _ => return false,
            }
        }
        false
    }

    /// What follows an opening `(`.
    fn parenthesis(&mut self, depth: usize) {
        if self.peek(0) != Some('(') || !self.arithmetic() {
            self.group(')', depth, false, true);
        }
    }

    /// Skips to the bracket that closes a group, or to the end of the command.
    /// `quoted` is for `${…}` inside double quotes. `commands` is off inside
    /// `${…}`, where `#`, `(` and `<<` are plain characters.
    fn group(&mut self, close: char, depth: usize, quoted: bool, commands: bool) {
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
            let after = self.at.checked_sub(2).map(|at| self.chars[at]);
            match c {
                c if c == close => return,
                '$' if self.peek(0) == Some('$') => self.at += 1,
                '$' if self.peek(0) == Some('\'') => {
                    self.at += 1;
                    self.single(true);
                }
                '(' if commands || after == Some('$') => self.parenthesis(depth + 1),
                // Inside `${…}` bash may or may not count a plain `{`. Only
                // `{}}` ends on the same line either way.
                '{' if !commands && after != Some('$') => {
                    if self.peek(0) == Some('}') && self.peek(1) == Some('}') {
                        self.at += 1;
                    } else {
                        self.at = self.chars.len();
                    }
                }
                '{' => {
                    let inner = commands && after != Some('$');
                    self.group('}', depth + 1, quoted, inner);
                }
                // Bash may read this quote as a plain character, so where the
                // string ends is not certain. Nothing after it is read.
                '\'' if quoted => self.at = self.chars.len(),
                '\'' => self.single(false),
                '"' => self.double(),
                '`' => self.backtick(),
                '\\' => self.at += 1,
                '#' if commands
                    && after.is_some_and(|c| c.is_whitespace() || ";&|(".contains(c)) =>
                {
                    self.comment()
                }
                '<' if commands && self.peek(0) == Some('<') && self.peek(1) != Some('<') => {
                    self.at += 1;
                    self.heredoc();
                }
                '<' if commands && self.peek(0) == Some('<') => self.at += 2,
                '\n' if commands => self.bodies(),
                _ => {}
            }
        }
    }

    /// Skips the condition of `[[`, up to a `]]` standing on its own. Its
    /// operators and patterns are not commands.
    fn condition(&mut self) {
        while let Some(c) = self.next() {
            match c {
                ']' if self.peek(0) == Some(']')
                    && self.chars[self.at - 2].is_whitespace()
                    && self
                        .peek(1)
                        .is_none_or(|c| c.is_whitespace() || ";&|)".contains(c)) =>
                {
                    self.at += 1;
                    return;
                }
                // Bash may not read this as a condition, and then a script
                // body would start here.
                '<' if self.peek(0) == Some('<') => self.at = self.chars.len(),
                '\'' => self.single(false),
                '"' => self.double(),
                '`' => self.backtick(),
                '\\' => self.at += 1,
                '$' if self.peek(0) == Some('$') => self.at += 1,
                '$' if self.peek(0) == Some('\'') => {
                    self.at += 1;
                    self.single(true);
                }
                '$' if self.peek(0) == Some('(') => {
                    self.at += 1;
                    self.parenthesis(0);
                }
                '$' if self.peek(0) == Some('{') => {
                    self.at += 1;
                    self.group('}', 0, false, false);
                }
                _ => {}
            }
        }
    }

    fn run(&mut self) {
        // Where each open subshell began. Its commands are read like the rest.
        let mut shells: Vec<usize> = vec![];
        while let Some(c) = self.next() {
            if self.word == "[["
                && !self.hidden
                && " \t\r\n(".contains(c)
                && self.starts_condition()
            {
                self.end();
                self.at -= 1;
                self.condition();
                self.tokens.push(Token::Text);
                continue;
            }
            match c {
                '$' if self.peek(0) == Some('$') => {
                    self.at += 1;
                    self.word.push_str("$$");
                }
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
                    if self.next() == Some('(') {
                        self.parenthesis(0);
                    } else {
                        self.group('}', 0, false, false);
                    }
                }
                '(' if self.peek(0) != Some('(') && self.starts_command() => {
                    shells.push(self.tokens.len());
                }
                ')' if !shells.is_empty() => {
                    self.join(";");
                    shells.pop();
                }
                '(' => {
                    self.hidden = true;
                    self.parenthesis(0);
                }
                '{' => {
                    self.hidden = true;
                    self.group('}', 0, false, true);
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
                    // With a number in front it need not be standard input.
                    let numbered =
                        !self.word.is_empty() && self.word.chars().all(|c| c.is_ascii_digit());
                    if numbered {
                        self.word.clear();
                    }
                    self.end();
                    let body = self.bodies.len() + self.pending.len();
                    self.heredoc();
                    self.tokens
                        .push(Token::Heredoc(if numbered { usize::MAX } else { body }));
                }
                '<' => {
                    self.redirect();
                    self.tokens.push(Token::Input);
                }
                '>' => self.redirect(),
                _ => self.word.push(c),
            }
        }
        self.end();
        // A subshell that never closes hides what it holds.
        if let Some(&start) = shells.first() {
            self.tokens.truncate(start);
            self.tokens.push(Token::Text);
        }
    }

    /// Whether nothing of a command has been read yet.
    fn starts_command(&self) -> bool {
        self.word.is_empty()
            && !self.hidden
            && !self.drop_next
            && matches!(self.tokens.last(), None | Some(Token::Join(_)))
    }

    /// Whether `[[` here is the keyword rather than an argument.
    fn starts_condition(&self) -> bool {
        !self.drop_next
            && match self.tokens.last() {
                None | Some(Token::Join(_)) => true,
                Some(Token::Word(word)) => matches!(
                    word.as_str(),
                    "if" | "while" | "until" | "!" | "then" | "do" | "else" | "elif"
                ),
                _ => false,
            }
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

/// The names of the executables in the usual places. Only the folders are
/// listed; nothing is run.
pub fn installed() -> HashSet<String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut folders: Vec<PathBuf> = std::env::split_paths(&path).collect();
    folders.extend(
        [
            "/opt/homebrew/bin",
            "/opt/homebrew/sbin",
            "/usr/local/bin",
            "/usr/local/sbin",
        ]
        .map(PathBuf::from),
    );
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        folders.extend([".local/bin", ".cargo/bin", ".helix/bin"].map(|at| home.join(at)));
    }
    // A relative entry would list whatever folder the service happens to be in.
    folders.retain(|folder| folder.is_absolute());
    folders.sort();
    folders.dedup();
    folders
        .iter()
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flatten()
        .flatten()
        .filter(|entry| {
            std::fs::metadata(entry.path())
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

/// Shapes the commands of one summary.
pub struct Shapes {
    installed: HashSet<String>,
    /// Programs that may not be named, numbered so that they stay apart.
    unknown: HashMap<String, usize>,
}

/// Whether a shape says nothing about which command ran, so that counting it
/// would add up unrelated ones.
pub fn anonymous(shape: &str) -> bool {
    shape == "code: script"
        || shape
            .replace("bash(", " ")
            .replace("tool(", " ")
            .split(|c: char| c.is_whitespace() || c == ',' || c == ')')
            .all(|part| {
                matches!(
                    part,
                    "" | "…" | ";" | "|" | "&&" | "||" | "<<script" | "shell" | "code:"
                )
            })
}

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

impl Shapes {
    pub fn new(installed: HashSet<String>) -> Self {
        Self {
            installed,
            unknown: HashMap::new(),
        }
    }

    fn known(&self, program: &str) -> bool {
        self.installed.contains(program) || COMMON.split(' ').any(|name| name == program)
    }

    fn placeholder(&mut self, program: &str) -> String {
        let next = self.unknown.len() + 1;
        let number = *self.unknown.entry(program.to_owned()).or_insert(next);
        format!("…{number}")
    }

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

fn clipped(mut text: String) -> String {
    // A backtick would end the code span around it.
    text = text.replace('`', "");
    if let Some((end, _)) = text.char_indices().nth(120) {
        text.truncate(end);
        text.push('…');
    }
    text
}

impl Shapes {
    pub fn bash(&mut self, command: &str) -> String {
        let mut scan = Scan {
            // A carriage return must not stop a backslash from continuing a line.
            chars: command.replace("\r\n", "\n").chars().take(READ).collect(),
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
        let (mut words, mut join, mut body) = (vec![], ";", None);
        let (mut script, mut names) = (false, String::new());
        for token in scan.tokens.iter().chain([&Token::Join(";")]) {
            match token {
                Token::Join(next) => {
                    if let Some(part) = self.segment(&words) {
                        if part.python
                            && names.is_empty()
                            && let Some(text) = body.and_then(|at: usize| scan.bodies.get(at))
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
    const PLACES: [&str; 95] = [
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
        "{p} \\\r\nM",
        "{p} \\\r\n -p \\\r\n M",
        "{p} \"${X:-it's}\" \"M'\"",
        "{p} \"${X:-it's}\nM\"",
        "({p} M)",
        "(cd a && {p} M)",
        "({p} 'M')",
        "(\n{p} $(\nM\n))",
        "{p} $((1<<2)) M",
        "{p} $((cat <<E) )\nM\nE",
        "for a in M; do ({p} M); done",
        "while {p} M; do {p} M; done",
        "python3 {p} <<EOF\nimport os\nfrom M with love\nimport M now\nEOF",
        "cat <<EOF\nimport M\nEOF\n{p}; python3 x.py",
        "python3 -m M {p}",
        "python3 -u M",
        "bash -x M",
        "docker compose -f M up; {p}",
        "npm --prefix M run M",
        "pnpm --filter=M test M",
        "make -j M build",
        "then {p} M",
        "python3 <<EOF\nx = '''\nimport M\n'''\nEOF\n{p}",
        "[[ $h =~ prod|M ]] && {p}",
        "[[ -n $a && (M == $a) ]]; {p}",
        "{p} ${T// #/} \"{\n}\nM\"",
        "{p} \"${X:-(don't)}\" 'b ) }\" \nM x'",
        "{p} <<\\\nEOF\nM\nEOF",
        "{p} <<'E'\"\nE\nM",
        "{p} $$'a\\' \"\nM\"",
        "bun add M.js; {p}",
        "python3 - 3<<EOF\nimport M\nEOF\n{p}",
        "python3 <<EOF < d\nimport M\nEOF\n{p}",
        "{p} -- M",
        "{p} -- --M",
        "M {p}",
        "./M {p}",
        "{p}; M --x",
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
    fn interpreter_options_keep_the_script_apart() {
        for (command, shape) in [
            ("python3 -B tools/a.py", "python3 -B a.py"),
            ("python3 -u a.py --x", "python3 -u a.py --x"),
            ("python3 -uB a.py", "python3 -u a.py"),
            ("bash -x build.sh", "bash -x build.sh"),
            ("bash -eux build.sh", "bash build.sh …"),
            ("sh -e -u run.sh", "sh -e -u run.sh"),
            ("node --no-warnings x.mjs", "node --no-warnings x.mjs"),
            ("python3 -c x.py", "python3 -c …"),
            ("python3 -W x.py", "python3 -W …"),
            ("python3 a.py -u bob", "python3 a.py -u …"),
        ] {
            assert_eq!(bash(command), shape, "{command}");
        }
    }

    #[test]
    fn only_python_code_names_its_imports() {
        for (command, shape) in [
            (
                "cat > mail.txt <<EOF\nDear Bob\nfrom hunter2 with love\nimport hunter3 now\nEOF\npython3 send.py",
                "cat ; python3 send.py <<script",
            ),
            (
                "python3 send.py <<EOF\nimport hunter2\nEOF",
                "python3 send.py <<script",
            ),
            (
                "python3 <<EOF\n\"\"\"\nimport hunter2\n\"\"\"\nEOF",
                "python3 <<script",
            ),
            (
                "python3 <<EOF\nx = \'\'\'\nimport hunter2\n\'\'\'\nEOF",
                "python3 <<script",
            ),
            (
                "python3 - <<EOF\n# tidy\n\nimport os, sys as s\nfrom a.b import (c)\nfrom hunter2 with love\nimport hunter3\nEOF",
                "python3 … <<script (imports a.b,os,sys)",
            ),
            (
                "python3 <<EOF\nimport hunter2 now\nimport hunter3\nEOF",
                "python3 <<script",
            ),
        ] {
            assert_eq!(bash(command), shape, "{command:?}");
        }
    }

    #[test]
    fn line_ends_quotes_and_arithmetic_neither_leak_nor_hide() {
        for command in [
            "docker login \\\r\n -p \\\r\n zzmarker",
            "cat <<EOF\r\nzzmarker\r\nEOF\r\nls",
            "echo \"${X:-it\'s}\" \"zzmarker\'\"",
            "git commit -m \"${X:-it\'s}\" \"\nzzmarker \'\"",
            "x=\"${X:-{it\'s}}\"\n\"\nzzmarker\n\'",
            "x=$((cat <<EOF) )\nzzmarker\nEOF",
            "x=$((cat <<EOF\nzzmarker\nEOF\n))",
            "(\nzzmarker",
            "(cd a && zzmarker",
            "f () ( x )\ny=(\nzzmarker\n)",
        ] {
            let shape = bash(command);
            assert!(!shape.contains("zzmarker"), "{command:?} => {shape}");
        }
        for command in [
            "echo $((1<<2)); cargo test",
            "((x<<=1))\ncargo test",
            "echo \"$((1<<2))\"\ncargo test",
            "x=$(( (1<<2) + 1 ))\ncargo test",
        ] {
            let shape = bash(command);
            assert!(shape.ends_with("cargo test"), "{command:?} => {shape}");
        }
    }

    #[test]
    fn inner_commands_and_subcommands_show() {
        for (command, shape) in [
            ("(cd web && npm test)", "npm test"),
            ("(cargo build) && cargo test", "cargo build && cargo test"),
            ("for f in a b; do wc -l \"$f\"; done", "wc -l …"),
            ("while read x; do git log; done", "read … ; git log"),
            (
                "if cargo check; then cargo test; else make build; fi",
                "cargo check ; cargo test ; make build",
            ),
            ("python3 -m pytest -q tests", "python3 -m pytest -q …"),
            ("python3 -m json.tool x.json", "python3 -m json.tool …"),
            ("python3 -m http.server 80", "python3 -m http.server …"),
            ("python3 -m venv .venv", "python3 -m venv …"),
            ("python -m pip install requests", "python -m pip install …"),
            ("python3 -m unittest", "python3 -m unittest"),
            ("python3 -m acme.secret", "python3 -m …"),
            ("docker compose -f x.yml up", "docker compose up"),
            ("npm --prefix web run build", "npm run build"),
            ("pnpm --filter web test", "pnpm test"),
            ("make -j8 build", "make build"),
            ("make -j 8 build", "make build"),
        ] {
            assert_eq!(bash(command), shape, "{command}");
        }
    }

    /// With the marker installed, only the parsing keeps it out.
    #[test]
    fn parsing_alone_keeps_the_value() {
        for command in [
            "[[ $host =~ prod|zzmarker ]] && ls",
            "[[ -n $a && (zzmarker == $a) ]]",
            "[[ $a == \"]]\" || zzmarker ]]",
            "[[ x\nzzmarker",
            "curl -H ${T// #/} -d \"{\n  \\\"a\\\": 1\n}\nzzmarker tail\"",
            "git commit -m \"${M:-(don't)}\" -m 'b ) }\" \nzzmarker x'",
            "echo ${M:-(x} \"\nzzmarker\"",
            "cat <<\\\nEOF\nzzmarker\nEOF",
            "echo <<'E'\"\nE\nzzmarker",
            "cat <<\"\"\nx\n\nzzmarker",
            "cat <<E$X\nE$X\nzzmarker",
            "echo $$'a\\' \"\nzzmarker\"",
            "x=$(echo $$'a\\'); echo \"\nzzmarker\"",
            "bun add zzmarker.js",
            "bun install zzmarker.js",
            "bun remove zzmarker.js",
            "python3 - 3<<EOF\nimport zzmarker\nEOF",
            "python3 <<EOF < d\nimport zzmarker\nEOF",
            "python3 <<EOF <<<x\nimport zzmarker\nEOF",
            "grep -- zzmarker f",
            "mytool -- --zzmarker",
            "npm run x -- --zzmarker",
            "python3 -- zzmarker.py",
            "cargo test -- zzmarker",
        ] {
            let shape = bash(command);
            assert!(!shape.contains("zzmarker"), "{command:?} => {shape}");
        }
        for script in [
            "bash('echo \\x27a\\nzzmarker b\\x27')",
            "bash('echo \\u0027a\\nzzmarker b\\u0027')",
            "bash('echo \\47a\\nzzmarker b\\47')",
            "bash(`docker login \\\r\n-p \\\r\nzzmarker`)",
        ] {
            let shape = code(script);
            assert!(!shape.contains("zzmarker"), "{script:?} => {shape}");
        }
        assert_eq!(bash("bun run build.js"), "bun run build.js");
        assert_eq!(
            bash("cargo test -- --nocapture x"),
            "cargo test --nocapture …"
        );
        assert_eq!(bash("[[ -f x ]] && cargo test"), "[[ … && cargo test");
    }

    #[test]
    fn only_known_or_installed_programs_are_named() {
        let mut shapes = Shapes::new(["mytool".to_owned()].into());
        assert_eq!(shapes.bash("mytool --fast x"), "mytool --fast …");
        assert_eq!(
            shapes.bash("cargo test && zzmarker --token x"),
            "cargo test && …1"
        );
        assert_eq!(shapes.bash("./bin/zzmarker a"), "…1");
        assert_eq!(shapes.bash("zzother"), "…2");
        assert_eq!(shapes.bash("./scripts/zzmarker.sh a"), "zzmarker.sh …");
        assert_eq!(shapes.bash("/usr/bin/grep x"), "grep …");
        assert_eq!(shapes.code("bash('zzother -x')"), "code: bash(…2)");
        assert!(anonymous("… | …"));
        assert!(!anonymous("…1 | …"));
    }

    /// Nothing installed: only the common programs are named.
    fn bash(command: &str) -> String {
        Shapes::new(HashSet::new()).bash(command)
    }

    fn code(script: &str) -> String {
        Shapes::new(HashSet::new()).code(script)
    }

    #[test]
    fn what_is_not_certain_stays_hidden() {
        for command in [
            "echo ${X%%{*}\ncat <<EOF\n}\n./zzmarker.py x\nEOF",
            "echo ${X%%{}\ncat <<EOF\n}\n./zzmarker.py x\nEOF",
            "grep [[ <<'E' ]]\n./zzmarker.py\nE",
            "[[ a <<'E' ]]\n./zzmarker.py\nE",
            "cat <<'E' ${X:-a\nE\nb}\n./zzmarker.py x\nE",
            "cat <<\\E\n./zzmarker.py\nE",
            "cat <<\\\nE\n./zzmarker.py\nE",
        ] {
            let shape = bash(command);
            assert!(!shape.contains("zzmarker"), "{command:?} => {shape}");
        }
        assert_eq!(bash("echo ${X:-{}} && cargo test"), "cargo test");
        assert_eq!(
            bash("if [[ -f x ]]; then cargo test; fi"),
            "[[ … ; cargo test"
        );
        assert_eq!(
            bash("cat <<\\EOF\nx\nEOF\ncargo test"),
            "cat ; cargo test <<script"
        );
        for script in [
            "x.replace(/\"/g,''); const t=\"bash('./zzmarker.py x')\"",
            "const a = /'/; const t='bash(\"./zzmarker.py x\")'",
            "`${x.replace(/`/g,'')}`; const t=\"bash('./zzmarker.py x')\"",
        ] {
            let shape = code(script);
            assert!(!shape.contains("zzmarker"), "{script:?} => {shape}");
        }
        assert_eq!(code("const n = a.length / 2; bash('ls')"), "code: bash(ls)");
        assert_eq!(
            code("tool('jobs'); tool('zzmarker'); tool(name)"),
            "code: tool(jobs), tool(…)"
        );
        for shape in [
            "… <<script",
            "… ; … <<script …",
            "code: bash(…)",
            "code: bash(… <<script), tool(…)",
            "code: script",
            "shell",
        ] {
            assert!(anonymous(shape), "{shape}");
        }
        for shape in [
            "code: patch",
            "code: bash(…1)",
            "python3 <<script",
            "cargo test",
        ] {
            assert!(!anonymous(shape), "{shape}");
        }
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
            ("cargo test 2>&1 > log.txt", "cargo test"),
            ("make build", "make build"),
            ("git checkout acme-merger-secret", "git checkout …"),
            ("npm config set password hunterpass", "npm config set …"),
        ] {
            assert_eq!(bash(command), shape, "{command}");
        }
    }
}
