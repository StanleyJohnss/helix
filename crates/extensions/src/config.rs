use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{digest, identifier};

pub struct Directory {
    pub cwd: PathBuf,
    base: PathBuf,
}

#[derive(Deserialize)]
struct Config {
    #[serde(rename = "mcpServers")]
    servers: BTreeMap<String, Value>,
}

// The old sha256 and tools properties are accepted and ignored. An update to an
// installed server must not require editing every project that uses it.
#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Server {
    #[serde(rename = "type", alias = "transport")]
    kind: Option<String>,
    pub command: Option<String>,
    pub url: Option<String>,
    pub description: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    pub cwd: Option<String>,
    // Read at sign-in. A malformed value must not take the server away.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oauth: Option<Value>,
    projects: Option<Vec<PathBuf>>,
    pub timeout_secs: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub persistent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    idle_timeout_secs: Option<u64>,
    disabled: bool,
    enabled: Option<bool>,
    #[serde(skip_deserializing)]
    source: String,
}

impl Server {
    pub fn idle_timeout_secs(&self) -> u64 {
        self.idle_timeout_secs.unwrap_or(1800)
    }

    /// The owner's header wins over a sign-in.
    pub fn own_authorization(&self) -> bool {
        self.headers
            .keys()
            .any(|name| name.eq_ignore_ascii_case("authorization"))
    }

    pub fn project_defined(&self) -> bool {
        self.source.starts_with("project/")
    }

    fn transport(&self) -> Result<&'static str> {
        let transport = match (&self.command, &self.url, self.kind.as_deref()) {
            (Some(command), None, None | Some("stdio")) if !command.trim().is_empty() => "stdio",
            (None, Some(url), None | Some("http" | "streamable-http" | "streamable_http"))
                if !url.trim().is_empty() =>
            {
                "http"
            }
            _ => anyhow::bail!("Specify an MCP stdio command or HTTP URL"),
        };
        Ok(transport)
    }

    fn active(&self, cwd: &Path) -> bool {
        !self.disabled
            && self.enabled != Some(false)
            && self.projects.as_ref().is_none_or(|paths| {
                paths
                    .iter()
                    .any(|p| p == cwd || p.canonicalize().is_ok_and(|path| path == cwd))
            })
    }

    // Only the fields that `expand` is applied at launch.
    fn interpolates(&self) -> bool {
        let has = |s: &str| s.contains("${");
        self.command.as_deref().is_some_and(has)
            || self.url.as_deref().is_some_and(has)
            || self.cwd.as_deref().is_some_and(has)
            || self.args.iter().any(|s| has(s))
            || self.env.values().any(|s| has(s))
            || self.headers.values().any(|s| has(s))
    }

    pub fn version(&self) -> Result<String> {
        // Fingerprint the selected configuration before variable substitution.
        Ok(digest(&serde_json::to_vec(self)?))
    }
}

/// Enabled HTTP servers in the user's mcp.json, whichever projects they serve.
pub fn user_http_servers(root: &Path) -> Result<BTreeMap<String, Server>> {
    let path = root.join("extensions/mcp.json");
    if matches!(path.try_exists(), Ok(false)) {
        return Ok(BTreeMap::new());
    }
    let config: Config = read(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .context("Cannot read mcp.json. Check the mcpServers object.")?;
    Ok(config
        .servers
        .into_iter()
        .filter_map(|(name, item)| Some((name, serde_json::from_value::<Server>(item).ok()?)))
        .filter(|(name, server)| {
            !name.trim().is_empty()
                && !server.disabled
                && server.enabled != Some(false)
                && matches!(server.transport(), Ok("http"))
        })
        .collect())
}

/// Expand configuration only at launch, never while listing server metadata.
pub async fn expand(input: &str) -> Result<String> {
    let mut value = String::new();
    let mut rest = input;
    while let Some((head, suffix)) = rest.split_once("${") {
        value.push_str(head);
        let Some((tag, tail)) = suffix.split_once('}') else {
            value.push_str("${");
            rest = suffix;
            break;
        };
        let (name, default) = tag
            .split_once(":-")
            .map_or((tag, None), |(name, fallback)| (name, Some(fallback)));
        if !name.is_empty() && name.bytes().all(|c| c == b'_' || c.is_ascii_alphanumeric()) {
            let var = helix_worker::user_env(name).await;
            let value_ref = var
                .as_ref()
                .and_then(|v| v.to_str())
                .filter(|s| !s.is_empty() || default.is_none());
            value.push_str(
                value_ref
                    .or(default)
                    .with_context(|| format!("MCP environment variable {name} is missing"))?,
            );
        } else {
            value.push_str(&format!("${{{tag}}}"));
        }
        rest = tail;
    }
    value.push_str(rest);
    Ok(value)
}

#[derive(Deserialize)]
struct Skill {
    name: String,
    description: String,
    #[serde(default)]
    metadata: BTreeMap<String, String>,
}

impl Directory {
    pub fn new(root: &Path, cwd: &Path) -> Result<Self> {
        let root = root.canonicalize()?;
        let cwd = helix_worker::project_root(cwd, &root)?;
        Ok(Self {
            cwd,
            base: root.join("extensions"),
        })
    }

    /// Skills that need no project, such as for a chat without one.
    pub fn unbound(root: &Path, home: &Path) -> Result<Self> {
        Ok(Self {
            cwd: home.to_owned(),
            base: root.canonicalize()?.join("extensions"),
        })
    }

    pub fn skills(&self, home: &Path) -> Result<(Vec<Value>, Vec<String>)> {
        let mut skills = vec![];
        let mut issues = vec![];
        for (name, (source, dir)) in self.skill_paths(home)? {
            match self.load(&name, source, &dir) {
                Ok(Some((metadata, _))) => skills.push(metadata),
                Ok(None) => (),
                Err(error) => issues.push(format!("{source}/{name}/SKILL.md: {error:#}")),
            }
        }
        Ok((skills, issues))
    }

    pub fn catalog(&self, home: &Path) -> Result<Value> {
        let (skills, mut issues) = self.skills(home)?;
        let mut servers = Vec::new();
        for (name, server) in self.servers(&mut issues) {
            let mut entry = json!({
                "name":name, "description":server.description,
                "version":server.version()?, "source":server.source,
                "transport":server.transport()?, "persistent":server.persistent
            });
            if server.persistent {
                entry["idle_timeout_secs"] = json!(server.idle_timeout_secs());
            }
            servers.push(entry);
        }
        Ok(json!({"skills":skills, "servers":servers, "issues":issues}))
    }

    fn servers(&self, issues: &mut Vec<String>) -> BTreeMap<String, Server> {
        let mut servers = BTreeMap::new();
        let mut user_names = std::collections::BTreeSet::new();
        // User names are reserved. The last project entry wins among project files.
        for (source, path) in [
            ("user/mcp.json", self.base.join("mcp.json")),
            ("project/.mcp.json", self.cwd.join(".mcp.json")),
            ("project/.helix/mcp.json", self.cwd.join(".helix/mcp.json")),
        ] {
            if matches!(path.try_exists(), Ok(false)) {
                continue;
            }
            let Some(config) = read(&path)
                .ok()
                .and_then(|s| serde_json::from_str::<Config>(&s).ok())
            else {
                issues.push(format!(
                    "Cannot read {source}. Check the mcpServers object."
                ));
                continue;
            };
            let project = source.starts_with("project/");
            for (name, item) in config.servers {
                if project && user_names.contains(&name) {
                    issues.push(format!(
                        "{name} in {source} is ignored: a project cannot replace a server from user/mcp.json."
                    ));
                    continue;
                }
                if !project {
                    user_names.insert(name.clone());
                }
                servers.remove(&name);
                let Ok(mut server) = serde_json::from_value::<Server>(item) else {
                    issues.push(format!("Check settings for {name} in {source}."));
                    continue;
                };
                if !server.active(&self.cwd) {
                    continue;
                }
                if server.idle_timeout_secs == Some(0) {
                    issues.push(format!(
                        "Set a positive idle_timeout_secs for {name} in {source}."
                    ));
                    continue;
                }
                if name.trim().is_empty() || server.transport().is_err() {
                    issues.push(format!("Check the command or URL for {name} in {source}."));
                    continue;
                }
                if project && server.interpolates() {
                    issues.push(format!(
                        "{name} in {source} is ignored: ${{VAR}} is allowed only in user/mcp.json."
                    ));
                    continue;
                }
                if project {
                    server.oauth = None;
                }
                server.source = source.to_owned();
                servers.insert(name, server);
            }
        }
        servers
    }

    pub fn server(&self, name: &str) -> Result<Server> {
        let mut issues = Vec::new();
        self.servers(&mut issues).remove(name).with_context(|| {
            issues
                .first()
                .cloned()
                .unwrap_or_else(|| "MCP server is not configured for this project".into())
        })
    }

    // Resolve the same override for catalog entries, instructions and resources.
    fn skill_paths(&self, home: &Path) -> Result<BTreeMap<String, (&'static str, PathBuf)>> {
        let mut paths = BTreeMap::new();
        for (source, parent) in [
            ("user/skills", self.base.join("skills")),
            ("~/.helix/skills", home.join("skills")),
            ("project/.helix/skills", self.cwd.join(".helix/skills")),
        ] {
            if !check_directory(&parent)? {
                continue;
            }
            for entry in fs::read_dir(parent)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.starts_with('.') {
                    paths.insert(name, (source, entry.path()));
                }
            }
        }
        Ok(paths)
    }

    fn load(&self, name: &str, source: &str, dir: &Path) -> Result<Option<(Value, String)>> {
        ensure!(valid_skill_name(name), "Invalid skill name");
        ensure!(check_directory(dir)?, "Skill is unavailable");
        let text = read(&dir.join("SKILL.md"))?;
        let normalized = text.replace("\r\n", "\n");
        let header = normalized
            .strip_prefix("---\n")
            .and_then(|t| t.split_once("\n---\n"))
            .map(|(header, _)| header)
            .filter(|header| header.len() <= 16 * 1024)
            .context("Missing or oversized skill header")?;
        let options = serde_saphyr::options! {
            budget: serde_saphyr::budget! {
                max_aliases: 0, max_anchors: 0, max_depth: 8, max_nodes: 256,
                max_total_scalar_bytes: 16 * 1024, max_documents: 1,
            },
        };
        let skill: Skill = serde_saphyr::from_str_with_options(header, options)
            .map_err(|error| anyhow!("Invalid skill metadata: {error}"))?;
        ensure!(
            skill.name == name && (1..=1024).contains(&skill.description.trim().chars().count()),
            "Skill name or description does not match the directory"
        );
        let project = skill.metadata.get("helix-project");
        if project.is_some_and(|p| Path::new(p) != self.cwd) {
            return Ok(None);
        }
        let local = source == "project/.helix/skills";
        // The same SKILL.md in two directories can refer to different resources.
        let version = if source != "user/skills" {
            digest(&serde_json::to_vec(&(dir, &text))?)
        } else {
            digest(text.as_bytes())
        };
        let metadata = json!({
            "name":name, "description":skill.description, "source":source,
            "scope":if local || project.is_some() { "current project" } else { "all projects" },
            "version":version,
            "release":skill.metadata.get("version").map(|s| s.chars().take(128).collect::<String>())
        });
        Ok(Some((metadata, text)))
    }

    pub fn skill(
        &self,
        home: &Path,
        name: &str,
        version: &str,
        path: Option<&str>,
    ) -> Result<Value> {
        let (source, mut dir) = self
            .skill_paths(home)?
            .remove(name)
            .context("Skill is unavailable")?;
        let (mut result, text) = self
            .load(name, source, &dir)?
            .context("Skill is unavailable in this project")?;
        ensure!(
            result["version"] == version,
            "Skill changed. Reload the catalog."
        );
        let path = path.unwrap_or("SKILL.md");
        let content = if path == "SKILL.md" {
            text
        } else {
            let parts: Vec<_> = path.split('/').collect();
            ensure!(
                (2..=8).contains(&parts.len())
                    && matches!(parts[0], "assets" | "references" | "scripts")
                    && parts
                        .iter()
                        .all(|s| !s.starts_with('.') && identifier(s).is_ok()),
                "Invalid skill resource path"
            );
            let root = dir.clone();
            for component in &parts[..parts.len() - 1] {
                dir.push(component);
                ensure!(check_directory(&dir)?, "Missing skill resource directory");
            }
            // A symlink inside the skill must not lead outside its directory.
            let file = helix_worker::resolve_within(&root, &dir.join(parts[parts.len() - 1]))
                .map_err(|_| anyhow!("Skill resource is outside the skill directory"))?;
            read(&file)?
        };
        result["path"] = json!(path);
        result["file_version"] = json!(digest(content.as_bytes()));
        result["text"] = Value::String(content);
        Ok(result)
    }
}

fn valid_skill_name(name: &str) -> bool {
    (1..=64).contains(&name.chars().count())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name
            .chars()
            .all(|c| c == '-' || c.is_numeric() || c.is_lowercase())
}

fn check_directory(path: &Path) -> Result<bool> {
    match path.metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        result => Ok(result?.is_dir()),
    }
}

fn read(path: &Path) -> Result<String> {
    ensure!(path.metadata()?.is_file(), "Expected an extension file");
    Ok(fs::read_to_string(path)?)
}
