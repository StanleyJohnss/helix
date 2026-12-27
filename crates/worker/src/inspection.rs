//! Recognize plain inspection lists without rewriting shell control flow.
//! If any part is ambiguous, run the entire script as supplied.

/// A failed pipeline may have more than one nonzero status. Keep the last
/// actual failure even when followed by an empty search or an early reader.
const CHECK: &str = r#"
__helix_inspection() {
    local stages=$1 rc=$2 i=0 status failure=0
    shift 2
    [[ ${#stages} == $# ]] || return "$rc"
    for status in "$@"; do
        case "${stages:i:1}:$status" in
            *:0|s:1) ;;
            [srh]:141) [[ ${stages:i+1} == *h* ]] || failure=$status ;;
            *) failure=$status ;;
        esac
        i=$((i+1))
    done
    return "$failure"
}
"#;

// Search/diff (s), early reader (h), other stream producer (r), and
// embedded scripts (x), whose explicit exit status must always survive.
fn stage(command: &str) -> Option<char> {
    let mut words = command.split([' ', '\t']).filter(|s| !s.is_empty());
    let name = words.next()?;
    let name = name
        .strip_prefix("/usr/bin/")
        .or_else(|| name.strip_prefix("/opt/homebrew/bin/"))
        .unwrap_or(name);
    match name {
        "rg" | "grep" | "egrep" | "fgrep" | "diff" => Some('s'),
        "head" => Some('h'),
        "git" => match words.next()? {
            "grep" => Some('s'),
            "diff" | "show" | "log" | "ls-files" | "status" | "blame" => Some('r'),
            _ => None,
        },
        "awk" | "sed" => Some('x'),
        "cat" | "ls" | "pwd" | "echo" | "printf" | "wc" | "find" | "sort" | "uniq" | "cut"
        | "nl" | "tail" | "tr" | "yes" | "seq" | "tree" | "file" | "du" => Some('r'),
        _ => None,
    }
}

// A failed redirection also returns 1. Accept only an exact device path.
fn null_redirect(target: &str) -> bool {
    target
        .strip_prefix("/dev/null")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t', ';', '|', '\n']))
}

fn guard(script: &str) -> Option<String> {
    let mut out = String::new();
    let mut stages = String::new();
    let mut start = 0;
    let mut copied = 0;
    let mut quote = None;
    let mut chars = script.char_indices();
    loop {
        let (at, c) = chars.next().unwrap_or((script.len(), '\n'));
        if at == script.len() && quote.is_some() {
            return None;
        }
        if c == '\\' && quote != Some('\'') {
            if chars.next()?.1.is_ascii_whitespace() {
                return None;
            }
            continue;
        }
        if quote != Some('\'') {
            if c == '`' {
                return None;
            }
            if c == '$' {
                let rest = &script[at + 1..];
                if rest.starts_with(['(', '{', '\'', '"', '?']) || rest.starts_with("PIPESTATUS") {
                    return None;
                }
            }
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '<' | '>' if null_redirect(&script[at + 1..]) => (),
            '&' | '(' | ')' | '<' | '>' => return None,
            '#' if at > start && !script[..at].ends_with([' ', '\t']) => (),
            '|' | ';' | '\n' | '#' => {
                let command = script[start..at].trim_matches([' ', '\t']);
                if !command.is_empty() {
                    stages.push(stage(command)?);
                } else if c == '|' || !stages.is_empty() {
                    return None;
                }
                if c != '|' {
                    if stages.contains('s') || (stages.len() > 1 && stages[1..].contains('h')) {
                        if out.is_empty() {
                            out.push_str(CHECK);
                        }
                        out.push_str(&script[copied..at]);
                        out.push_str(" || __helix_inspection ");
                        out.push_str(&stages);
                        out.push_str(r#" "$?" "${PIPESTATUS[@]}" "#);
                        copied = at;
                    }
                    stages.clear();
                }
                if at == script.len() {
                    break;
                }
                start = at + 1;
                if c == '#' {
                    start = chars
                        .find(|(_, c)| *c == '\n')
                        .map_or(script.len(), |(i, _)| i + 1);
                }
            }
            _ => (),
        }
    }
    if out.is_empty() {
        return None;
    }
    out.push_str(&script[copied..]);
    Some(out)
}

/// The main worker and Code Mode feed Bash the same NUL-terminated script.
pub fn bash_input(script: &str) -> Vec<u8> {
    let mut bytes = guard(script)
        .unwrap_or_else(|| script.to_owned())
        .into_bytes();
    bytes.push(0);
    bytes
}
