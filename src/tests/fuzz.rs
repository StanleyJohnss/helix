//! Seeded fuzzing of the local IPC decoder and the commands behind it: damaged
//! frames, wrong types and stale identifiers. See `scripts/fuzz.sh`.
use super::*;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering, Ordering::SeqCst};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

/// Names the case that is running. A stack overflow or an abort ends the
/// process without a message, so the seed goes to a file before each case. A
/// case that never returns cannot fail the test, so a thread stops the process.
struct Watch {
    began: std::time::Instant,
    file: Option<std::fs::File>,
}

impl Watch {
    fn new() -> Self {
        let began = std::time::Instant::now();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                if began.elapsed().as_secs() > SINCE.load(SeqCst) + 60 {
                    eprintln!("hang: HELIX_FUZZ_START={}", CURRENT.load(SeqCst));
                    std::process::exit(3);
                }
            }
        });
        let file = std::env::var_os("HELIX_FUZZ_SEED_FILE")
            .map(|path| std::fs::File::create(path).expect("seed file"));
        Self { began, file }
    }

    fn case(&self, seed: u64) {
        CURRENT.store(seed, SeqCst);
        SINCE.store(self.began.elapsed().as_secs(), SeqCst);
        if let Some(file) = &self.file {
            file.write_all_at(format!("{seed:<20}\n").as_bytes(), 0)
                .expect("seed file");
        }
    }
}

static CURRENT: AtomicU64 = AtomicU64::new(0);
static SINCE: AtomicU64 = AtomicU64::new(0);

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n.max(1) as u64) as usize
    }
    fn pick<T: Copy>(&mut self, list: &[T]) -> T {
        list[self.below(list.len())]
    }
}

/// Commands that stay inside this process and the temporary folder. Provider,
/// Gmail, update, broker long-poll and calendar commands are left out.
const COMMANDS: &[&str] = &[
    "service.status",
    "snapshot",
    "history.before",
    "memory.history",
    "activity.transcript",
    "job.control",
    "command.full",
    "source",
    "approval.decide",
    "project.create",
    "project.folders",
    "project.changes",
    "project.apply",
    "project.discard",
    "project.trust",
    "project.delete",
    "thread.create",
    "thread.assign",
    "thread.pin",
    "thread.rename",
    "thread.delete",
    "chat.start",
    "send",
    "context.compact",
    "followup.queue",
    "followup.edit",
    "followup.retract",
    "answer",
    "wake",
    "steer",
    "cancel",
    "pause",
    "resume",
    "artifact_state",
    "run.thread",
    "rewind.preview",
    "rewind.apply",
    "rewind.undo",
    "schedule.create",
    "schedule.update",
    "schedule.pause",
    "schedule.resume",
    "schedule.cancel",
    "schedule.run_now",
    "schedule.list",
    "schedule.get",
    "schedule.history",
    "prompt.list",
    "prompt.save",
    "prompt.delete",
    "document.open",
    "document.state",
    "document.cells",
    "document.edit",
    "document.compare",
    "document.review",
    "document.restore",
    "document.comment",
    "document.comments",
    "document.search",
    "document.recent",
    "instructions.get",
    "claude.get",
    "protected.get",
    "broker.reply",
    "nope",
    "",
];
const PATHS: &[&str] = &["path", "paths", "files", "file", "folder", "folders"];
const KEYS: &[&str] = &[
    "account",
    "action",
    "activity",
    "after_event",
    "all",
    "answers",
    "artifact",
    "at",
    "auto_title",
    "base",
    "before",
    "body",
    "changes",
    "command",
    "context",
    "cursor",
    "date",
    "description",
    "draft",
    "effort",
    "enabled",
    "end",
    "event",
    "focus",
    "from",
    "from_project",
    "graph",
    "id",
    "ids",
    "job",
    "key",
    "limit",
    "memory",
    "mode",
    "model",
    "name",
    "note",
    "offset",
    "op",
    "path",
    "paths",
    "files",
    "file",
    "folder",
    "folders",
    "pinned",
    "preview",
    "project",
    "prompt",
    "query",
    "question",
    "questions",
    "repeat",
    "result",
    "revision",
    "run",
    "run_deltas",
    "sheet",
    "source_id",
    "state",
    "status",
    "stdin",
    "surface",
    "text",
    "thread",
    "time",
    "title",
    "to",
    "topic",
    "trusted",
    "type",
    "value",
    "version",
    "wait_id",
    "windowed",
    "workspace",
    "zone",
    "lists_after",
    "row",
    "comment",
    "eof",
    "decision",
    "gmail",
];
const WORDS: &[&str] = &[
    "",
    " ",
    "x",
    "0",
    "-1",
    "new",
    "true",
    "a\0b",
    "\u{feff}",
    "\u{202e}txt",
    "👨‍👩‍👧",
    "../..",
    "%s",
    "' OR 1=1 --",
    "p=1",
    "cells=Main!A1:XFD1048576",
    "line=9999999999-1",
    "Europe/Kyiv",
    "2026-02-30",
    "-009999-01-01",
    "24:00",
    "daily",
    "local",
    "persistent",
    "fixture",
    "task-folder",
    "restore",
    "allow",
    "deny",
    "edit",
    "resolve",
    "create",
    "list",
    "cancel",
];

struct Case {
    rng: Rng,
    /// Identifiers and revisions seen in replies.
    seen: Vec<Value>,
    /// The same, by what they name, so that commands get past their first check.
    known: std::collections::BTreeMap<&'static str, Vec<Value>>,
    folder: String,
}

impl Case {
    fn word(&mut self) -> Value {
        match self.rng.below(12) {
            0 => json!("x".repeat(self.rng.pick(&[121, 2049, 70_000, 1_100_000]))),
            1 => json!("é".repeat(self.rng.below(4000))),
            _ => json!(self.rng.pick(WORDS)),
        }
    }

    fn value(&mut self, depth: usize) -> Value {
        match self.rng.below(14) {
            0 => Value::Null,
            1 => json!(self.rng.below(2) == 0),
            2 => json!(self.rng.pick(&[0, 1, 2, -1, i64::MAX, i64::MIN])),
            3 => json!(self.rng.pick(&[u64::MAX, 1 << 63, 1 << 32])),
            4 => json!(self.rng.pick(&[1e308, -0.0, 0.5, -1e-300])),
            5 if depth < 3 => (0..self.rng.below(5))
                .map(|_| self.value(depth + 1))
                .collect(),
            6 if depth < 3 => {
                let mut object = serde_json::Map::new();
                for _ in 0..self.rng.below(5) {
                    object.insert(self.rng.pick(KEYS).into(), self.value(depth + 1));
                }
                Value::Object(object)
            }
            7..=10 if !self.seen.is_empty() => self.seen[self.rng.below(self.seen.len())].clone(),
            _ => self.word(),
        }
    }

    /// Paths stay in the temporary folder or are refused for their spelling.
    fn path(&mut self) -> Value {
        match self.rng.below(8) {
            0 => json!(self.rng.pick(&["", "relative", "..", "a\0b", "/dev/null"])),
            1 => json!(format!(
                "{}/{}",
                self.folder,
                "n".repeat(self.rng.below(400))
            )),
            2 => json!(format!("{}/missing", self.folder)),
            3 => json!(format!("{}/folder", self.folder)),
            _ => {
                let name = self
                    .rng
                    .pick(&["n.md", "c.csv", "bad.docx", "bad.xlsx", "l"]);
                json!(format!("{}/{name}", self.folder))
            }
        }
    }

    fn args(&mut self) -> Value {
        let mut args = serde_json::Map::new();
        for _ in 0..self.rng.below(10) {
            let key = self.rng.pick(KEYS);
            let value = if PATHS.contains(&key) {
                match key {
                    "paths" | "files" | "folders" => {
                        (0..self.rng.below(4)).map(|_| self.path()).collect()
                    }
                    _ => self.path(),
                }
            } else {
                self.value(0)
            };
            args.insert(key.into(), value);
        }
        for key in ["project", "thread", "run"] {
            if let Some(list) = self.known.get(key)
                && self.rng.below(3) > 0
            {
                let value = list[self.rng.below(list.len())].clone();
                args.insert(key.into(), value);
            }
        }
        if self.rng.below(3) > 0 {
            let text = self.rng.pick(WORDS);
            for key in ["text", "title", "name", "prompt"] {
                args.entry(key).or_insert_with(|| json!(text));
            }
        }
        if self.rng.below(3) > 0 {
            args.entry("account").or_insert_with(|| json!("fixture"));
        }
        Value::Object(args)
    }

    fn frame(&mut self) -> (&'static str, Vec<u8>) {
        let id = format!("00000000-0000-4000-8000-{:012x}", self.rng.below(1 << 30));
        // Records have to exist before most commands mean anything.
        let cmd = match self.rng.below(10) {
            0 => self.rng.pick(&["project.create", "thread.create", "send"]),
            _ => self.rng.pick(COMMANDS),
        };
        let mut bytes = serde_json::to_vec(&json!({"id":id,"cmd":cmd,"args":self.args()})).unwrap();
        bytes.push(b'\n');
        match self.rng.below(20) {
            0 => {
                let at = self.rng.below(bytes.len());
                bytes[at] = self.rng.below(256) as u8;
            }
            1 => bytes.truncate(self.rng.below(bytes.len())),
            2 => {
                bytes = (0..self.rng.below(200))
                    .map(|_| self.rng.below(256) as u8)
                    .collect()
            }
            3 => {
                let open = self.rng.pick(&["[", "{\"a\":"]);
                bytes = format!(
                    "{{\"id\":\"{id}\",\"cmd\":\"send\",\"args\":{}",
                    open.repeat(100_000)
                )
                .into_bytes();
                bytes.push(b'\n');
            }
            4 => {
                let other = serde_json::to_vec(&self.value(0)).unwrap();
                bytes = [other, b"\n".to_vec()].concat();
            }
            5 => {
                let at = self.rng.below(bytes.len());
                let copy = bytes[at..].to_vec();
                bytes.extend(copy);
            }
            _ => {}
        }
        (cmd, bytes)
    }

    /// What the reply to `cmd` created, filed under what it names.
    fn keep(&mut self, cmd: &str, data: &Value) {
        for (key, field) in [("project", "id"), ("thread", "id"), ("run", "run")] {
            let creates = cmd == format!("{key}.create") || (key == "run" && cmd == "send");
            if creates && data[field].is_string() {
                let list = self.known.entry(key).or_default();
                list.push(data[field].clone());
                if list.len() > 12 {
                    list.remove(0);
                }
            }
        }
        self.remember(data);
    }

    fn remember(&mut self, value: &Value) {
        match value {
            Value::Object(object) => {
                for (key, value) in object {
                    if matches!(
                        key.as_str(),
                        "id" | "run"
                            | "thread"
                            | "project"
                            | "event"
                            | "revision"
                            | "version"
                            | "cursor"
                            | "wait_id"
                            | "base"
                            | "question"
                    ) && (value.is_string() || value.is_number())
                    {
                        if self.seen.len() < 200 {
                            self.seen.push(value.clone());
                        } else {
                            let at = self.rng.below(200);
                            self.seen[at] = value.clone();
                        }
                    }
                    self.remember(value);
                }
            }
            Value::Array(list) => list.iter().for_each(|value| self.remember(value)),
            _ => {}
        }
    }
}

async fn start(folder: &std::path::Path) -> Result<(tempfile::TempDir, App)> {
    let tmp = tempfile::tempdir()?;
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    std::fs::create_dir_all(folder.join("folder"))?;
    std::fs::write(folder.join("n.md"), "# a\n\nb\n")?;
    std::fs::write(folder.join("c.csv"), "a,b\n1,\"2\n")?;
    std::fs::write(folder.join("bad.docx"), b"PK\x03\x04zz")?;
    std::fs::write(folder.join("bad.xlsx"), b"")?;
    let _ = std::os::unix::fs::symlink("l", folder.join("l"));
    Ok((tmp, app))
}

/// Seeds in one block share a service, so replay from the start of a block.
const BLOCK: u64 = 500;

#[tokio::test]
#[ignore = "seeded fuzzing, run by scripts/fuzz.sh"]
async fn fuzz_ipc_requests() -> Result<()> {
    static PANICS: AtomicUsize = AtomicUsize::new(0);
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        PANICS.fetch_add(1, Ordering::SeqCst);
        report(panic);
    }));
    let number = |name, default| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (start_seed, count): (u64, u64) = (
        number("HELIX_FUZZ_START", 0),
        number("HELIX_FUZZ_SEEDS", 2000),
    );
    let files = tempfile::tempdir()?;
    let folder = files.path().canonicalize()?;
    let started = std::time::Instant::now();
    let (mut accepted, mut refused, mut closed, mut slowest) = (0_u64, 0_u64, 0_u64, (0, 0));
    let mut service = None;
    let mut per = std::collections::BTreeMap::new();
    let mut case = Case {
        rng: Rng(0),
        seen: vec![],
        known: Default::default(),
        folder: folder.to_string_lossy().into_owned(),
    };
    let watch = Watch::new();
    for seed in start_seed..start_seed.saturating_add(count) {
        watch.case(seed);
        if service.is_none() || seed % BLOCK == 0 {
            service = Some(start(&folder).await?);
            case.seen.clear();
            case.known.clear();
        }
        let app = service.as_ref().unwrap().1.clone();
        case.rng = Rng(seed);
        let (cmd, bytes) = case.frame();
        let shown = String::from_utf8_lossy(&bytes[..bytes.len().min(600)]).into_owned();
        let (client, server) = UnixStream::pair()?;
        let began = std::time::Instant::now();
        let served = tokio::spawn(ipc::serve(app, server));
        let reply = tokio::time::timeout(Duration::from_secs(60), async {
            let (mut from, mut to) = client.into_split();
            let mut reply = vec![];
            // Read while writing: the service answers the first line and may
            // close before it has taken the rest.
            let _ = tokio::join!(
                async {
                    let _ = to.write_all(&bytes).await;
                    let _ = to.shutdown().await;
                },
                from.read_to_end(&mut reply)
            );
            (reply, served.await)
        })
        .await;
        let (reply, served) = reply.unwrap_or_else(|_| panic!("hang: seed {seed} {shown}"));
        let time = began.elapsed().as_millis();
        slowest = slowest.max((time, seed));
        assert!(
            served.is_ok() && PANICS.load(Ordering::SeqCst) == 0,
            "panic: seed {seed} {shown}"
        );
        if reply.is_empty() {
            closed += 1;
            continue;
        }
        let reply: Value = serde_json::from_slice(&reply)
            .unwrap_or_else(|e| panic!("unreadable reply: seed {seed} {shown}: {e}"));
        if reply["ok"] == true {
            accepted += 1;
            *per.entry(cmd).or_insert(0_u64) += 1;
            case.keep(cmd, &reply["data"]);
        } else {
            refused += 1;
        }
    }
    eprintln!(
        "ipc: {count} seeds from {start_seed}, {accepted} accepted, {refused} refused, {closed} closed, slowest {} ms (seed {}), {:.0} s",
        slowest.0,
        slowest.1,
        started.elapsed().as_secs_f64()
    );
    let never: Vec<_> = COMMANDS
        .iter()
        .filter(|cmd| !per.contains_key(*cmd))
        .collect();
    eprintln!("ipc: accepted by command {per:?}; never accepted {never:?}");
    Ok(())
}
