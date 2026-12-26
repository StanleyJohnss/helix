//! The editor and model read the same owner file. Project rules are captured
//! when a task starts so forks, recovery and linked folders keep their scope.
use crate::*;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

const GLOBAL: &str = "agents.md";
const OVERRIDES: [&str; 2] = ["AGENTS.override.md", "agents.override.md"];

pub fn init(db: &Connection, root: &Path, fixture: bool) -> Result<PathBuf> {
    let parent = if fixture {
        root.to_owned()
    } else {
        std::env::home_dir().context("No login directory available")?
    };
    let home = parent.join(".helix");
    for path in [&home, &home.join("skills"), &home.join("scratch")] {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)?;
    }
    let home = home.canonicalize()?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS instruction_settings(
             singleton INTEGER PRIMARY KEY CHECK(singleton=1), claude INTEGER NOT NULL
         );",
    )?;
    // Initialize once. Deleting the file later must not revive old preferences.
    if db.execute("INSERT OR IGNORE INTO instruction_settings VALUES(1,1)", [])? > 0 {
        let saved = owner_instructions(db)?;
        if !home.join(GLOBAL).try_exists()? && !home.join("AGENTS.md").try_exists()? {
            stage(&home, &saved)?.persist_noclobber(home.join(GLOBAL))?;
        }
        // A pre-existing file wins. Preserve any different legacy text in SQLite.
        if !saved.is_empty() && global(&home)?.1 == saved {
            db.execute("DELETE FROM owner_instructions", [])?;
        }
    }
    Ok(home)
}

fn stage(home: &Path, text: &str) -> Result<tempfile::NamedTempFile> {
    let mut temp = tempfile::NamedTempFile::new_in(home)?;
    temp.write_all(text.as_bytes())?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

pub fn claude(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT claude FROM instruction_settings WHERE singleton=1",
        [],
        |row| row.get(0),
    )?)
}

pub fn global(home: &Path) -> Result<(&'static str, String)> {
    for name in OVERRIDES.into_iter().chain([GLOBAL, "AGENTS.md"]) {
        let file = home.join(name);
        let mut input = match fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&file)
        {
            Ok(input) => input,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("Cannot open ~/.helix/{name}"));
            }
        };
        ensure!(
            input.metadata()?.is_file(),
            "Expected a file at ~/.helix/{name}"
        );
        let mut text = String::new();
        input
            .read_to_string(&mut text)
            .with_context(|| format!("Cannot read ~/.helix/{name} as UTF-8"))?;
        if !OVERRIDES.contains(&name) || !text.trim().is_empty() {
            return Ok((name, text));
        }
    }
    Ok((GLOBAL, String::new()))
}

pub fn settings(home: &Path) -> Result<Value> {
    let (name, text) = global(home)?;
    Ok(json!({"file":format!("~/.helix/{name}"), "text":text}))
}

#[derive(PartialEq)]
struct Original {
    name: &'static str,
    text: String,
    target: PathBuf,
}

impl Original {
    fn read(home: &Path) -> Result<Self> {
        let (name, text) = global(home)?;
        let path = home.join(name);
        let target = if path.is_symlink() {
            path.canonicalize()?
        } else {
            path
        };
        Ok(Self { name, text, target })
    }
}

pub struct Edit {
    original: Original,
    file: tempfile::NamedTempFile,
}

const CHANGED: &str = "Instructions changed on disk. Reload the file before saving.";

/// Serialize only instruction saves. The short reservation is installed while
/// holding the database writer, so no other command can claim this id between
/// checking the receipt and publishing the replacement on disk.
#[derive(Default)]
pub struct Writer {
    writes: Mutex<()>,
    pending: Mutex<Option<String>>,
    generation: std::sync::atomic::AtomicU64,
}

impl Writer {
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn reserved(&self, id: &str) -> bool {
        self.pending.lock().as_deref() == Some(id)
    }

    // Runs on the blocking pool with the update activity held until commit.
    pub fn save(&self, app: &Service, id: &str, args: &Value) -> Result<Value> {
        let _write = self.writes.lock();
        let key = digest(format!("instructions.set:{args}"));
        {
            let db = app.db.lock();
            if let Some(saved) = find(&db, "SELECT command FROM receipts WHERE id=?", [id])? {
                ensure!(saved == key, "Command was already used for another action.");
                drop(db);
                return settings(&app.home);
            }
            *self.pending.lock() = Some(id.to_owned());
        }
        let result = (|| {
            let current = prepare(&app.home, args)?.publish(&app.home)?;
            app.transaction(|db| {
                self.generation.fetch_add(1, Ordering::Release);
                // Never persist owner instructions in receipts.
                db.execute("INSERT INTO receipts VALUES(?,?,'{}')", params![id, key])?;
                Ok(())
            })?;
            app.dispatch.notify_one();
            Ok(current)
        })();
        self.pending.lock().take();
        result
    }
}

pub fn prepare(home: &Path, args: &Value) -> Result<Edit> {
    let next = args["text"]
        .as_str()
        .context("Expected instruction text.")?;
    let original = Original::read(home)?;
    let file = format!("~/.helix/{}", original.name);
    ensure!(
        args.get("previous").is_none_or(|v| v == &original.text)
            && args.get("file").is_none_or(|v| v == &file),
        CHANGED
    );
    let parent = original
        .target
        .parent()
        .context("Invalid instruction path")?;
    let file = stage(parent, next)?;
    Ok(Edit { original, file })
}

impl Edit {
    pub fn publish(self, home: &Path) -> Result<Value> {
        // A second save, an override or a symlink retarget may have won
        // while the blocking worker was syncing the replacement.
        ensure!(Original::read(home)? == self.original, CHANGED);
        self.file.persist(self.original.target)?;
        // Clearing an override exposes the base file again.
        settings(home)
    }
}

/// In a folder, the first of these files that isn't empty counts.
pub fn names(db: &Connection) -> Result<Vec<&'static str>> {
    let mut names = OVERRIDES.to_vec();
    names.extend(["AGENTS.md", "agents.md"]);
    if claude(db)? {
        names.extend(["CLAUDE.md", "claude.md"]);
    }
    Ok(names)
}

#[cfg(test)]
pub fn project(db: &Connection, app: &Service, original: &Path, cwd: &Path) -> Result<String> {
    Ok(read_project(app, original, cwd, &names(db)?))
}

pub fn read_project(app: &Service, original: &Path, cwd: &Path, names: &[&str]) -> String {
    let mut dirs = vec![cwd];
    // A working copy may have its own .git. Locate the repository above
    // the selected folder using the original path, but read edits in the copy.
    if (!original.starts_with(&app.root) || original.starts_with(app.home.join("worktrees")))
        && let Some(root) = original.ancestors().find(|dir| dir.join(".git").exists())
    {
        dirs.extend(
            original
                .ancestors()
                .skip(1)
                .take_while(|dir| dir.starts_with(root)),
        );
    }
    let mut sections = Vec::new();
    for dir in dirs.into_iter().rev() {
        for name in names {
            let text = commands::project_guidance(&dir.join(name));
            if !text.trim().is_empty() {
                sections.push(format!("## {}\n\n{text}", dir.join(name).display()));
                break;
            }
        }
    }
    sections.join("\n\n")
}

const NESTED: &str = "## Rules in subfolders\n\nThese files hold more rules for their own folders. Before you change something in or below such a folder, read its file. There it takes priority over the rules above.\n";
const MAX_NESTED: usize = 20;

/// Name the rules below the folders of a new task. This runs before its first
/// request and outside the database lock, as a large folder takes a moment.
/// Subagents and forks copy the result.
pub async fn capture_nested(app: &App, r: &Run) -> Result<()> {
    let (names, folders) = {
        let db = app.db.lock();
        let sent: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM requests WHERE run=?)",
            [&r.id],
            |row| row.get(0),
        )?;
        if sent || r.parent.is_some() || r.standalone() {
            return Ok(());
        }
        let folders = rows(
            &db,
            "SELECT json_array(cwd,guidance) FROM run_folders WHERE run=? ORDER BY rowid",
            [&r.id],
        )?;
        (names(&db)?, folders)
    };
    let mut found = Vec::new();
    let main = json!([r.cwd, r.instructions]);
    for (index, folder) in std::iter::once(&main).chain(&folders).enumerate() {
        let (cwd, rules) = (s(&folder[0]), s(&folder[1]));
        // A restart can repeat this step before the first request.
        if rules.contains(NESTED) {
            continue;
        }
        match nested(&app.root, Path::new(cwd), &names).await {
            Ok(Some(list)) if rules.is_empty() => found.push((index, cwd, list)),
            Ok(Some(list)) => found.push((index, cwd, format!("{rules}\n\n{list}"))),
            Ok(None) => (),
            Err(error) => eprintln!("Unable to look for rules in subfolders: {error:#}"),
        }
    }
    if found.is_empty() {
        return Ok(());
    }
    app.transaction(|db| {
        for (index, cwd, rules) in &found {
            if *index == 0 {
                db.execute(
                    "UPDATE runs SET instructions=? WHERE id=?",
                    params![rules, r.id],
                )?;
            } else {
                db.execute(
                    "UPDATE run_folders SET guidance=? WHERE run=? AND cwd=?",
                    params![rules, r.id, cwd],
                )?;
            }
        }
        Ok(())
    })
}

/// Hidden and ignored folders are left out, and links are not followed.
pub(super) async fn nested(data: &Path, root: &Path, names: &[&str]) -> Result<Option<String>> {
    let home = std::env::home_dir().context("No login directory available")?;
    if home.canonicalize().unwrap_or(home).starts_with(root) {
        return Ok(None);
    }
    let mut command = tokio::process::Command::new(helix_memory::ripgrep()?);
    command.args(["--no-config", "--no-messages", "--files", "--null"]);
    // As in Git, ignore files count up to the root of the repository. One in
    // the login folder must not hide the rules of every project below it.
    let inside = !root.starts_with(data)
        && !root.join(".git").exists()
        && root.ancestors().any(|dir| dir.join(".git").exists());
    if !inside {
        command.args(["--no-ignore-parent", "--no-require-git"]);
    }
    // A type respects .gitignore. A glob would bring ignored files back.
    // The volume can ignore case, so accept any and check the names below.
    for name in names {
        let name: String = name
            .chars()
            .map(|c| match c.is_ascii_alphabetic() {
                true => format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase()),
                false => c.into(),
            })
            .collect();
        command.args(["--type-add", &format!("rules:{name}")]);
    }
    command
        .args(["--type", "rules"])
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(2), command.output())
        .await
        .context("The folder is too large")??;
    let mut folders = std::collections::BTreeSet::new();
    for path in output.stdout.split(|byte| *byte == 0) {
        if let Ok(path) = std::str::from_utf8(path)
            && let Some((folder, _)) = path.rsplit_once('/')
            && path.len() <= 512
            && !path.contains(char::is_control)
        {
            folders.insert((folder.matches('/').count(), folder));
        }
    }
    // Name one file per folder, the one that counts there.
    let files: Vec<_> = folders
        .into_iter()
        .filter_map(|(_, folder)| {
            let counts = |name: &&&str| {
                let file = root.join(folder).join(name);
                !commands::project_guidance(&file).trim().is_empty()
            };
            Some(format!("{folder}/{}", names.iter().find(counts)?))
        })
        .collect();
    if files.is_empty() {
        return Ok(None);
    }
    let mut text = NESTED.to_owned();
    for file in files.iter().take(MAX_NESTED) {
        text.push_str(&format!("\n- {file}"));
    }
    if files.len() > MAX_NESTED {
        text.push_str(&format!(
            "\n\n{} more are not listed. Look for one before you change another folder.",
            files.len() - MAX_NESTED
        ));
    }
    Ok(Some(text))
}

pub fn message(home: &Path, cwd: &Path, project: &str) -> Result<Option<Value>> {
    let (name, owner) = global(home)?;
    let mut sections = Vec::new();
    if !owner.trim().is_empty() {
        sections.push(format!("## ~/.helix/{name}\n\n{owner}"));
    }
    if !project.is_empty() {
        sections.push(project.to_owned());
    }
    Ok((!sections.is_empty()).then(|| frame(cwd, &sections.join("\n\n"))))
}

pub fn frame(cwd: &Path, rules: &str) -> Value {
    let text = format!(
        "# AGENTS.md instructions for {}\n\n<INSTRUCTIONS>\n{rules}\n</INSTRUCTIONS>",
        cwd.display()
    );
    json!({"type":"message","role":"user","content":[{"type":"input_text","text":text}]})
}
