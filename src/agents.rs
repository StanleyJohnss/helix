//! Agent types: Markdown files with extra instructions for a subagent. The
//! owner keeps them in `~/.helix/agents`, a trusted project in
//! `.helix/agents`. Without such files no request changes.
use crate::*;
use icu_normalizer::ComposingNormalizerBorrowed;
use std::{collections::BTreeMap, fs, io::ErrorKind};

const LISTED: usize = 32;

pub struct Kind {
    pub name: String,
    description: String,
    pub effort: Option<String>,
    source: &'static str,
    body: String,
}

impl Kind {
    /// Added to the project's rules, which the subagent also gets.
    pub fn instructions(&self, inherited: &str) -> String {
        let own = format!("## {}/{}.md\n\n{}", self.source, self.name, self.body);
        if inherited.is_empty() {
            own
        } else {
            format!("{inherited}\n\n{own}")
        }
    }
}

/// The file name as it is typed. Finder and TextEdit store `й` and `é` as a
/// letter and a separate mark.
fn stem(path: &Path) -> Option<String> {
    let name = path.file_stem()?.to_str()?;
    Some(
        ComposingNormalizerBorrowed::new_nfc()
            .normalize(name)
            .into_owned(),
    )
}

fn load(path: &Path, source: &'static str) -> Result<Kind> {
    let name = stem(path).context("Invalid name")?;
    prompts::checked(&name)?;
    let bytes = prompts::read(path)?.context("The file is unavailable")?;
    let text = std::str::from_utf8(&bytes).context("Expected UTF-8 text")?;
    let (header, body) = prompts::split(text);
    let lines: Vec<_> = header.unwrap_or_default().lines().collect();
    let description = prompts::described(&lines).map(|d| d.1).unwrap_or_default();
    ensure!(!description.is_empty(), "Add a description to the header");
    ensure!(!body.trim().is_empty(), "Add instructions below the header");
    let effort = lines
        .iter()
        .find_map(|line| line.strip_prefix("effort:"))
        .map(|value| prompts::unquote(value.trim()))
        .filter(|value| !value.is_empty());
    Ok(Kind {
        name,
        description,
        effort,
        source,
        body: body.trim().to_owned(),
    })
}

fn scan(
    dir: &Path,
    source: &'static str,
    kinds: &mut BTreeMap<String, Kind>,
    issues: &mut Vec<String>,
) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound) => return,
        Err(e) => return issues.push(format!("{source}: {e}")),
    };
    let mut paths: Vec<_> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| {
            path.extension().is_some_and(|e| e == "md")
                && !path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with('.'))
        })
        .collect();
    paths.sort();
    if paths.len() > LISTED {
        issues.push(format!("{source}: only the first {LISTED} files are used"));
        paths.truncate(LISTED);
    }
    for path in paths {
        match load(&path, source) {
            Ok(kind) => {
                kinds.insert(kind.name.clone(), kind);
            }
            Err(e) => {
                // A broken project file must not start the owner's type instead.
                if let Some(name) = stem(&path) {
                    kinds.remove(&name);
                }
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                issues.push(format!("{source}/{name}: {e:#}"));
            }
        }
    }
}

type Catalog = (BTreeMap<String, Kind>, Vec<String>);

pub fn project(db: &Connection, r: &Run) -> Result<Option<String>> {
    find(
        db,
        "SELECT coalesce(w.cwd,p.path) FROM projects p
         LEFT JOIN chat_worktrees w ON w.thread=?2 AND w.project=p.id WHERE p.id=?1",
        [&r.project, &r.thread],
    )
}

async fn catalog(app: &App, r: &Run) -> Result<Catalog> {
    let path = project(&app.db.lock(), r)?;
    let (app, id) = (app.clone(), r.project.clone());
    Ok(tokio::task::spawn_blocking(move || all(&app, &id, path.as_deref())).await?)
}

/// Types by name. A trusted project's file replaces the owner's of that name.
fn all(app: &Service, id: &str, path: Option<&str>) -> Catalog {
    let (mut kinds, mut issues) = (BTreeMap::new(), vec![]);
    scan(
        &app.home.join("agents"),
        "~/.helix/agents",
        &mut kinds,
        &mut issues,
    );
    if let Some(path) = path
        && copies::trusted(app, id)
    {
        let dir = Path::new(path).join(".helix/agents");
        scan(&dir, ".helix/agents", &mut kinds, &mut issues);
    }
    (kinds, issues)
}

/// Adds the `type` argument to the `agent` tool, only when there are types.
pub fn offer(app: &Service, r: &Run, path: Option<&str>, tools: &mut [Value]) {
    let Some(tool) = tools.iter_mut().find(|tool| tool["name"] == "agent") else {
        return;
    };
    let (kinds, _) = all(app, &r.project, path);
    if !kinds.is_empty() {
        let names: Vec<_> = kinds.keys().collect();
        tool["parameters"]["properties"]["type"] = json!({"type":"string","enum":names,
            "description":"Optional role set up by the owner. See help agent."});
    }
}

/// For `help agent`. Nothing is added without files.
pub async fn help(app: &App, r: &Run, help: &mut Value) -> Result<()> {
    let (kinds, issues) = catalog(app, r).await?;
    if !kinds.is_empty() {
        help["type"] = json!(
            "Optional. Adds the owner's instructions for that role to the subagent. Give the assignment in task as usual."
        );
        help["types"] = kinds
            .values()
            .map(|k| {
                json!({"name":k.name,"description":clip(&k.description, 300),
                       "effort":k.effort,"source":k.source})
            })
            .collect();
    }
    if !issues.is_empty() {
        help["type_issues"] = json!(issues);
    }
    Ok(())
}

/// The type a new subagent asked for, with an effort its model supports.
pub async fn chosen(app: &App, r: &Run, args: &Value) -> Result<Option<Kind>> {
    let Some(value) = args.get("type").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let name = value.as_str().context("Expected type as text")?;
    let (mut kinds, issues) = catalog(app, r).await?;
    let Some(mut kind) = kinds.remove(name) else {
        let known = kinds.into_keys().collect::<Vec<_>>().join(", ");
        bail!(
            "Unknown agent type {name}. Available: {}.{}",
            if known.is_empty() { "none" } else { &known },
            issues.iter().map(|i| format!(" {i}.")).collect::<String>()
        );
    };
    if r.mode == "persistent" {
        // Persistent has no fixed effort, and a subagent keeps its mode.
        kind.effort = None;
    } else if kind.effort.is_some() {
        let ask = json!({"account":r.account,"model":r.model,"effort":kind.effort});
        commands::validate_accounts(app, &ask).map_err(|e| {
            let effort = kind.effort.as_deref().unwrap_or_default();
            anyhow::anyhow!("{}/{name}.md asks for effort {effort}. {e}", kind.source)
        })?;
    }
    Ok(Some(kind))
}

#[cfg(test)]
mod tests;
