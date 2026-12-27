//! Scan shell words, operators and heredocs together across line breaks.
use super::READ;

#[derive(Debug, PartialEq)]
pub(super) enum Token {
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

pub(super) fn scan(command: &str) -> (Vec<Token>, Vec<String>) {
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
    (scan.tokens, scan.bodies)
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
