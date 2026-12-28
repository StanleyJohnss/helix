//! The shape of a command: program names, known subcommands and flag names.
//! A program is named only if it is common or installed here, and everything
//! else that is not recognised becomes `…`. Quoted and substituted text,
//! groups, script bodies and whatever follows an unclosed quote or bracket are
//! left out, so passwords, tokens and file contents never reach the summary.
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

mod bash;
mod code;
mod scan;
pub(crate) use bash::read_paths;

/// Shell builtins and common programs, named even where they are not installed.
const COMMON: &str = "[ [[ . : alias bg break builtin cd command continue declare dirs eval exec exit export fg getopts hash history jobs let local popd printf pushd pwd read readonly return set shift shopt source test trap type typeset ulimit umask unalias unset wait echo true false \
 ansible apt awk aws az base64 basename bash bc brew bun bundle bzip2 cargo cat cc chmod chown clang cmake cmp codesign column comm convert cp curl cut date dd defaults deno df diff dig dirname docker du env expr ffmpeg ffprobe file find fmt fold gcc gcloud gem gh git go grep gunzip gzip head helm host hostname id ifconfig install join jq kill killall kubectl launchctl less ln ls lsof make man md5 mkdir mktemp more mv mysql nc netstat ninja nl node nohup npm npx od open openssl osascript paste patch perl ping pip pip3 pkill plutil pnpm podman ps psql python python3 readlink realpath rg rm rmdir rsync ruby rustc rustup scp security sed seq sh sha1sum sha256sum shasum sips sleep sort split sqlite3 ssh stat strings sudo swift swiftc sync systemctl tail tar tee terraform time timeout top touch tr traceroute tree uname uniq unzip uv wc wget which whoami xargs xcodebuild xcrun xxd yarn yes yq zip zsh";

/// Only this much of a command shapes its group.
const READ: usize = 4_000;

const SEGMENTS: usize = 4;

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
