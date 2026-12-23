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

pub fn settings(home: &Path, update: Option<&Value>) -> Result<Value> {
    let (name, text) = global(home)?;
    let file = format!("~/.helix/{name}");
    if let Some(args) = update {
        let next = args["text"]
            .as_str()
            .context("Expected instruction text.")?;
        ensure!(
            args.get("previous").is_none_or(|v| v == &text)
                && args.get("file").is_none_or(|v| v == &file),
            "Instructions changed on disk. Reload the file before saving."
        );
        let path = home.join(name);
        let target = if path.is_symlink() {
            path.canonicalize()?
        } else {
            path
        };
        stage(target.parent().context("Invalid instruction path")?, next)?.persist(target)?;
        // Clearing an override exposes the base file again.
        return settings(home, None);
    }
    Ok(json!({"file":file, "text":text}))
}

pub fn project(db: &Connection, app: &Service, original: &Path, cwd: &Path) -> Result<String> {
    let mut dirs = vec![cwd];
    // A working copy may have its own .git. Locate the repository above
    // the selected folder using the original path, but read edits in the copy.
    if !original.starts_with(&app.root)
        && let Some(root) = original.ancestors().find(|dir| dir.join(".git").exists())
    {
        dirs.extend(
            original
                .ancestors()
                .skip(1)
                .take_while(|dir| dir.starts_with(root)),
        );
    }
    let mut names = OVERRIDES.to_vec();
    names.extend(["AGENTS.md", "agents.md"]);
    if claude(db)? {
        names.extend(["CLAUDE.md", "claude.md"]);
    }
    let mut sections = Vec::new();
    for dir in dirs.into_iter().rev() {
        for name in &names {
            let text = commands::project_guidance(&dir.join(name));
            if !text.trim().is_empty() {
                sections.push(format!("## {}\n\n{text}", dir.join(name).display()));
                break;
            }
        }
    }
    Ok(sections.join("\n\n"))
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
