//! Saved prompts are plain Markdown files owned by the user. Nothing here is
//! stored in the database or added to model context.
use crate::*;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::MetadataExt;

const LIMIT: usize = 64 * 1024;
/// Check and replace must not interleave between two interface requests.
static WRITES: Mutex<()> = Mutex::new(());

pub fn command(app: &App, cmd: &str, a: &Value) -> Result<Value> {
    match cmd {
        "prompt.list" => list(app, a),
        "prompt.save" => save(app, a),
        _ => delete(app, a),
    }
}

fn folder(app: &Service, project: Option<&str>) -> Result<Option<PathBuf>> {
    let Some(id) = project else { return Ok(None) };
    let path = find(&app.db.lock(), "SELECT path FROM projects WHERE id=?", [id])?
        .context("Project no longer exists")?;
    Ok(Some(path.into()))
}

fn scope(a: &Value) -> Result<Option<&str>> {
    match &a["project"] {
        Value::Null => Ok(None),
        id => Ok(Some(id.as_str().context("Choose a valid project")?)),
    }
}

/// The folder that holds the prompts of one scope.
fn directory(app: &Service, project: Option<&str>) -> Result<PathBuf> {
    Ok(match folder(app, project)? {
        Some(path) => {
            ensure!(path.is_dir(), "Project folder has moved");
            path.join(".helix/prompts")
        }
        None => app.home.join("prompts"),
    })
}

fn valid(name: &str) -> bool {
    (1..=64).contains(&name.chars().count())
        && name.starts_with(char::is_alphanumeric)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
}

pub fn checked(name: &str) -> Result<&str> {
    ensure!(
        valid(name),
        "Use 1 to 64 letters, digits, - or _, starting with a letter or digit."
    );
    Ok(name)
}

fn file(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.md"))
}

pub fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        meta => ensure!(meta?.is_file(), "Expected a prompt file"),
    }
    let mut bytes = vec![];
    fs::File::open(path)?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= LIMIT, "A prompt is at most 64 KiB.");
    Ok(Some(bytes))
}

/// Split the optional header from the body. An unclosed header is body text.
pub fn split(text: &str) -> (Option<&str>, &str) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next().filter(|line| line.trim_end() == "---") else {
        return (None, text);
    };
    let mut end = first.len();
    for line in lines {
        if line.trim_end() == "---" {
            return (Some(&text[first.len()..end]), &text[end + line.len()..]);
        }
        end += line.len();
    }
    (None, text)
}

/// The lines of the header that hold `description`, and its value.
pub fn described(lines: &[&str]) -> Option<(std::ops::Range<usize>, String)> {
    let start = lines.iter().position(|l| l.starts_with("description:"))?;
    let value = lines[start]["description:".len()..].trim();
    let mut end = start + 1;
    while lines
        .get(end)
        .is_some_and(|l| l.starts_with([' ', '\t']) && !l.trim().is_empty())
    {
        end += 1;
    }
    let value = if value.starts_with(['>', '|']) || value.is_empty() {
        let block: Vec<_> = lines[start + 1..end].iter().map(|l| l.trim()).collect();
        block.join(" ")
    } else {
        unquote(value)
    };
    Some((start..end, value))
}

fn parse(text: &str) -> (String, &str) {
    let (header, body) = split(text);
    let lines: Vec<_> = header.unwrap_or_default().lines().collect();
    let description = described(&lines).map(|d| d.1).unwrap_or_default();
    (description, body)
}

pub fn unquote(value: &str) -> String {
    if value.starts_with('"')
        && let Ok(text) = serde_json::from_str::<String>(value)
    {
        return text;
    }
    value
        .strip_prefix('\'')
        .and_then(|v| v.strip_suffix('\''))
        .map(|v| v.replace("''", "'"))
        .unwrap_or_else(|| value.to_owned())
}

/// Writes the description and keeps every other header line of the old file.
fn render(old: &str, description: &str, body: &str) -> String {
    let header = split(old).0.unwrap_or_default();
    let mut lines: Vec<String> = header.lines().map(str::to_owned).collect();
    let found = described(&header.lines().collect::<Vec<_>>());
    let line = (!description.is_empty()).then(|| {
        if description.starts_with(['"', '\'', '>', '|']) {
            format!("description: {}", json!(description))
        } else {
            format!("description: {description}")
        }
    });
    match found {
        Some((_, value)) if value == description => {}
        Some((range, _)) => {
            lines.splice(range, line);
        }
        None => lines.extend(line),
    }
    if !lines.is_empty() {
        format!("---\n{}\n---\n{body}", lines.join("\n"))
    } else if body.lines().next().is_some_and(|l| l.trim_end() == "---") {
        // Keep a leading rule in the body from reading as a header.
        format!("---\n---\n{body}")
    } else {
        body.to_owned()
    }
}

/// Distinct `{{name}}` placeholders in order of first use.
fn arguments(body: &str) -> Vec<&str> {
    let mut found = vec![];
    let mut at = 0;
    while let Some(start) = body[at..].find("{{").map(|i| at + i) {
        let rest = body[start + 2..].trim_start_matches([' ', '\t']);
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(rest.len());
        let tail = rest[end..].trim_start_matches([' ', '\t']);
        if end > 0 && tail.starts_with("}}") {
            if !found.contains(&&rest[..end]) {
                found.push(&rest[..end]);
            }
            at = body.len() - tail.len() + 2;
        } else {
            // One byte on, so `{{{name}}` is still found.
            at = start + 1;
        }
    }
    found
}

fn prompt(name: &str, project: Option<&str>, bytes: &[u8]) -> Result<Value> {
    let (description, body) = parse(std::str::from_utf8(bytes).context("Expected UTF-8 text")?);
    Ok(
        json!({"name":name,"description":description,"body":body,"arguments":arguments(body),
        "project":project,"version":digest(bytes)}),
    )
}

fn scan(dir: &Path, project: Option<&str>, issues: &mut Vec<String>) -> Vec<Value> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            if e.kind() != ErrorKind::NotFound {
                issues.push(format!("{}: {e}", dir.display()));
            }
            return vec![];
        }
    };
    let mut prompts = vec![];
    for path in entries.filter_map(|entry| entry.ok().map(|e| e.path())) {
        let hidden = path
            .file_name()
            .is_none_or(|n| n.to_string_lossy().starts_with('.'));
        if hidden || path.extension().is_none_or(|e| e != "md") {
            continue;
        }
        let result = path
            .file_stem()
            .and_then(|n| n.to_str())
            .context("Invalid prompt name")
            .and_then(checked)
            .and_then(|name| {
                prompt(
                    name,
                    project,
                    &read(&path)?.context("Prompt is unavailable")?,
                )
            });
        match result {
            Ok(item) => prompts.push(item),
            Err(e) => issues.push(format!("{}: {e:#}", path.display())),
        }
    }
    prompts.sort_by(|a, b| s(&a["name"]).cmp(s(&b["name"])));
    prompts
}

fn list(app: &App, a: &Value) -> Result<Value> {
    let selected = scope(a)?;
    let all = a["all"] == true;
    let path = folder(app, selected)?;
    let mut issues = vec![];
    let user = app.home.join("prompts");
    let mut prompts = scan(&user, None, &mut issues);
    let projects = if all {
        rows(
            &app.db.lock(),
            "SELECT json_array(id,path) FROM projects ORDER BY created,rowid",
            [],
        )?
    } else if let (Some(id), Some(path)) = (selected, &path) {
        vec![json!([id, path])]
    } else {
        vec![]
    };
    for project in &projects {
        let dir = Path::new(s(&project[1])).join(".helix/prompts");
        // A project at the login folder shares the user's own prompts.
        if dir.canonicalize().ok() == user.canonicalize().ok() && dir.exists() {
            continue;
        }
        let local = scan(&dir, project[0].as_str(), &mut issues);
        if !all {
            prompts.retain(|p| !local.iter().any(|l| l["name"] == p["name"]));
        }
        prompts.extend(local);
    }
    let skills = helix_extensions::skills(&app.root, path.as_deref(), &app.home)
        .or_else(|e| {
            issues.push(format!("Project skills unavailable. {e:#}"));
            helix_extensions::skills(&app.root, None, &app.home)
        })
        .map(|(skills, problems)| {
            issues.extend(problems);
            skills
        })?;
    let skills: Vec<_> = skills
        .iter()
        .map(|s| json!({"name":s["name"],"description":s["description"],"source":s["source"]}))
        .collect();
    Ok(json!({"prompts":prompts,"skills":skills,"issues":issues}))
}

/// Saving or deleting is safe to repeat: a request whose result is already on
/// disk succeeds again without a receipt.
fn save(app: &App, a: &Value) -> Result<Value> {
    let project = scope(a)?;
    let name = checked(required(a, "name")?)?;
    let previous = a["previous"].as_str().map(checked).transpose()?;
    let body = a["body"].as_str().context("Missing body")?;
    let description = a["description"].as_str().unwrap_or_default().trim();
    ensure!(
        !description.contains(char::is_control),
        "Use a single line for the description."
    );
    let version = a["version"].as_str();
    let dir = directory(app, project)?;

    let _writes = WRITES.lock();
    let source_name = previous.unwrap_or(name);
    let (source, target) = (file(&dir, source_name), file(&dir, name));
    let old = read(&source)?;
    // A case-only rename finds itself on a case-insensitive volume.
    let same = source_name == name
        || matches!((fs::metadata(&source), fs::metadata(&target)),
            (Ok(a), Ok(b)) if a.dev() == b.dev() && a.ino() == b.ino());
    let current = read(&target)?;
    // A repeated rename finds the header only in its own result.
    let header = old.as_deref().or(current.as_deref()).unwrap_or_default();
    let text = render(&String::from_utf8_lossy(header), description, body);
    ensure!(text.len() <= LIMIT, "A prompt is at most 64 KiB.");
    let result = prompt(name, project, text.as_bytes())?;
    if current.as_deref() == Some(text.as_bytes()) && (source_name == name || old.is_none()) {
        return Ok(result);
    }
    ensure!(
        same || current.is_none(),
        "A prompt with this name already exists."
    );
    match &old {
        Some(old) => {
            if previous.is_none() {
                ensure!(version.is_some(), "A prompt with this name already exists.");
            }
            ensure!(
                version.is_none_or(|v| v == digest(old)),
                "The prompt changed on disk. Reload it."
            );
        }
        None => ensure!(
            previous.is_none() && version.is_none(),
            "The prompt no longer exists."
        ),
    }
    fs::create_dir_all(&dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    temp.write_all(text.as_bytes())?;
    temp.as_file().sync_all()?;
    if old.is_none() {
        temp.persist_noclobber(&target)?;
    } else if source_name == name {
        temp.persist(&target)?;
    } else if same {
        temp.persist(&source)?;
        fs::rename(&source, &target)?;
    } else {
        temp.persist_noclobber(&target)?;
        fs::remove_file(&source)?;
    }
    Ok(result)
}

fn delete(app: &App, a: &Value) -> Result<Value> {
    let name = checked(required(a, "name")?)?;
    let dir = directory(app, scope(a)?)?;
    let _writes = WRITES.lock();
    let path = file(&dir, name);
    if let Some(old) = read(&path)? {
        ensure!(
            a["version"].as_str().is_none_or(|v| v == digest(&old)),
            "The prompt changed on disk. Reload it."
        );
        fs::remove_file(path)?;
    }
    Ok(json!({}))
}
