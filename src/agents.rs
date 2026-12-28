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
    pub fork: bool,
    pub budget: Option<i64>,
    pub speed: Option<String>,
    pub model: Option<String>,
    pub context_window: Option<u64>,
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
    let field = |key: &str| {
        lines
            .iter()
            .find_map(|line| line.strip_prefix(key))
            .map(|value| prompts::unquote(value.trim()))
            .filter(|value| !value.is_empty())
    };
    let fork = match field("workspace:").as_deref() {
        None => false,
        Some("fork") => true,
        _ => bail!("Use workspace: fork or omit workspace"),
    };
    let budget = field("budget:")
        .map(|n| {
            n.parse::<i64>()
                .ok()
                .filter(|n| *n > 0)
                .context("Use a positive integer budget")
        })
        .transpose()?;
    Ok(Kind {
        name,
        description,
        effort: field("effort:"),
        fork,
        budget,
        speed: field("speed:"),
        model: field("model:"),
        context_window: None,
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
            "Optional. A role can require a fork, cap the budget and select the model, speed and effort. Give the assignment in task as usual."
        );
        help["types"] = kinds
            .values()
            .map(|k| {
                json!({"name":k.name,"description":clip(&k.description, 300),
                       "workspace":k.fork.then_some("fork"),"budget":k.budget,"effort":k.effort,
                       "speed":k.speed,"model":k.model,"source":k.source})
            })
            .collect();
    }
    if !issues.is_empty() {
        help["type_issues"] = json!(issues);
    }
    Ok(())
}

/// Resolve the role only at launch. The tool accepts a type, never a model override.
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
    }
    if kind.effort.is_some() || kind.model.is_some() || kind.speed.is_some() {
        let speed = kind
            .speed
            .as_ref()
            .or(r.speed.as_ref())
            .filter(|id| *id != "standard");
        let ask = json!({"account":r.account, "mode":r.mode,
            "model":kind.model.as_ref().or(r.model.as_ref()),
            "effort":kind.effort.as_ref().or(r.effort.as_ref()),"speed":speed});
        let (_, model) = commands::validate_accounts(app, &ask)
            .map_err(|e| anyhow::anyhow!("{}/{name}.md: {e}", kind.source))?;
        kind.context_window = model["context_window"].as_u64();
    }
    Ok(Some(kind))
}

#[cfg(test)]
mod tests;
