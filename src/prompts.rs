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

fn checked(name: &str) -> Result<&str> {
    ensure!(
        valid(name),
        "Use 1 to 64 letters, digits, - or _, starting with a letter or digit."
    );
    Ok(name)
}

fn file(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.md"))
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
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
fn parse(text: &str) -> (String, &str) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next().filter(|line| line.trim_end() == "---") else {
        return (String::new(), text);
    };
    let mut end = first.len();
    let mut description = String::new();
    for line in lines {
        end += line.len();
        if line.trim_end() == "---" {
            return (description, &text[end..]);
        }
        if let Some(value) = line.strip_prefix("description:") {
            description = unquote(value.trim());
        }
    }
    (String::new(), text)
}

fn unquote(value: &str) -> String {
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

fn render(description: &str, body: &str) -> String {
    if description.starts_with(['"', '\'']) {
        format!("---\ndescription: {}\n---\n{body}", json!(description))
    } else if !description.is_empty() {
        format!("---\ndescription: {description}\n---\n{body}")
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
    let text = render(description, body);
    ensure!(text.len() <= LIMIT, "A prompt is at most 64 KiB.");
    let result = prompt(name, project, text.as_bytes())?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::setup;

    async fn call(app: &App, cmd: &str, args: Value) -> Result<Value> {
        commands::handle(app, cmd, &args, &uuid()).await
    }

    #[test]
    fn placeholders_are_distinct_and_in_order() {
        assert_eq!(
            arguments("{{pr}} {{ spaced }} {{a b}} {{}} {{{focus}}} {{pr}} {{x"),
            ["pr", "spaced", "focus"]
        );
    }

    #[tokio::test]
    async fn prompts_save_rename_conflict_and_delete() -> Result<()> {
        let (_tmp, app, _run) = setup().await?;
        let args = json!({"name":"review","description":"Review a pull request",
            "body":"Review {{pr}} with attention to {{focus}}. {{pr}}"});
        let saved = call(&app, "prompt.save", args.clone()).await?;
        assert_eq!(saved["arguments"], json!(["pr", "focus"]));
        assert!(saved["project"].is_null());
        assert_eq!(call(&app, "prompt.save", args).await?, saved);
        let listed = call(&app, "prompt.list", json!({})).await?;
        assert_eq!(listed["prompts"], json!([saved]));
        assert_eq!(listed["issues"], json!([]));
        assert_eq!(
            fs::read_to_string(app.home.join("prompts/review.md"))?,
            "---\ndescription: Review a pull request\n---\nReview {{pr}} with attention to {{focus}}. {{pr}}"
        );

        // A new name never overwrites, with or without a rename.
        for args in [
            json!({"name":"review","body":"Other"}),
            json!({"name":"review","body":"Other","version":"stale"}),
        ] {
            assert!(call(&app, "prompt.save", args).await.is_err());
        }
        call(&app, "prompt.save", json!({"name":"other","body":"Keep"})).await?;
        let taken = json!({"name":"other","previous":"review","body":"Other"});
        assert!(call(&app, "prompt.save", taken).await.is_err());

        let rename =
            json!({"name":"inspect","previous":"review","body":"New","version":saved["version"]});
        let renamed = call(&app, "prompt.save", rename.clone()).await?;
        assert_eq!(call(&app, "prompt.save", rename).await?, renamed);
        assert!(!app.home.join("prompts/review.md").exists());
        let recase =
            json!({"name":"Inspect","previous":"inspect","body":"New","description":"\"quoted\""});
        let recased = call(&app, "prompt.save", recase).await?;
        assert_eq!(recased["description"], "\"quoted\"");
        let listed = call(&app, "prompt.list", json!({})).await?;
        assert_eq!(listed["prompts"][0], recased);

        fs::write(app.home.join("prompts/other.md"), "Changed outside")?;
        let stale = json!({"name":"other","version":saved["version"]});
        assert!(call(&app, "prompt.delete", stale).await.is_err());
        let delete = json!({"name":"other"});
        assert_eq!(
            call(&app, "prompt.delete", delete.clone()).await?,
            json!({})
        );
        assert_eq!(call(&app, "prompt.delete", delete).await?, json!({}));

        for name in ["", ".hidden", "a/b", "../x", "-a", "a b", &"a".repeat(65)] {
            let args = json!({"name":name,"body":"x"});
            assert!(call(&app, "prompt.save", args).await.is_err(), "{name}");
        }
        let large = json!({"name":"large","body":"x".repeat(LIMIT + 1)});
        assert!(call(&app, "prompt.save", large).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn project_prompts_override_and_skills_are_listed() -> Result<()> {
        let (_tmp, app, run) = setup().await?;
        let project = &run.project;
        let path = folder(&app, Some(project))?.unwrap();
        for (dir, name) in [(&app.home, "shared"), (&path.join(".helix"), "local")] {
            let skill = dir.join("skills").join(name);
            fs::create_dir_all(&skill)?;
            fs::write(
                skill.join("SKILL.md"),
                format!("---\nname: {name}\ndescription: Does {name} work\n---\nSteps."),
            )?;
        }
        call(&app, "prompt.save", json!({"name":"review","body":"Mine"})).await?;
        let args = json!({"name":"review","body":"Theirs","project":project});
        let local = call(&app, "prompt.save", args).await?;
        assert_eq!(local["project"], json!(project));
        assert!(path.join(".helix/prompts/review.md").is_file());

        let inside = call(&app, "prompt.list", json!({"project":project})).await?;
        assert_eq!(inside["prompts"], json!([local]));
        assert_eq!(
            inside["skills"],
            json!([
                {"name":"local","description":"Does local work","source":"project/.helix/skills"},
                {"name":"shared","description":"Does shared work","source":"~/.helix/skills"},
            ])
        );
        assert_eq!(inside["issues"], json!([]));
        let outside = call(&app, "prompt.list", json!({})).await?;
        assert_eq!(outside["prompts"][0]["body"], "Mine");
        assert_eq!(outside["skills"].as_array().unwrap().len(), 1);
        let every = call(&app, "prompt.list", json!({"all":true})).await?;
        assert_eq!(every["prompts"].as_array().unwrap().len(), 2);
        let unknown = json!({"project":uuid()});
        assert!(call(&app, "prompt.list", unknown).await.is_err());
        Ok(())
    }
}
