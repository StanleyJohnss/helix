use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{digest, identifier};

const MAX_FILE: u64 = 256 * 1024;
const MAX_EXECUTABLE: u64 = 256 * 1024 * 1024;
const MAX_ENTRIES: usize = 64;

pub struct Directory {
    pub root: PathBuf,
    pub cwd: PathBuf,
    base: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(rename = "mcpServers")]
    servers: BTreeMap<String, Server>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    pub command: PathBuf,
    pub sha256: String,
    pub description: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub projects: Vec<PathBuf>,
    pub tools: BTreeSet<String>,
    pub timeout_secs: Option<u64>,
}

impl Server {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.command.is_absolute()
                && self.sha256.len() == 64
                && self.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                && (1..=1024).contains(&self.description.trim().chars().count())
                && (1..=MAX_ENTRIES).contains(&self.tools.len())
                && self.tools.iter().all(|s| identifier(s).is_ok())
                && (1..=120).contains(&self.timeout_secs.unwrap_or(30)),
            "Invalid MCP server configuration"
        );
        Ok(())
    }

    pub fn version(&self) -> Result<String> {
        Ok(digest(&serde_json::to_vec(self)?))
    }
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
        let base = root.join("extensions");
        ensure!(
            root.is_dir() && cwd.is_dir() && !root.starts_with(&cwd) && !cwd.starts_with(&base),
            "Extensions require an isolated project directory"
        );
        check_directory(&base)?;
        Ok(Self { root, cwd, base })
    }

    pub fn catalog(&self) -> Result<Value> {
        let mut skills = vec![];
        let mut servers = vec![];
        let mut issues = vec![];
        let dir = self.base.join("skills");
        if check_directory(&dir)? {
            let entries = fs::read_dir(&dir)?.filter(|entry| {
                !entry
                    .as_ref()
                    .is_ok_and(|e| e.file_name().as_encoded_bytes().starts_with(b"."))
            });
            for (index, entry) in entries.enumerate() {
                if index == MAX_ENTRIES {
                    issues.push("Skill list exceeds the local limit".to_owned());
                    break;
                }
                let name = entry?.file_name().to_string_lossy().into_owned();
                match self.load(&name) {
                    Ok(Some((metadata, _))) => skills.push(metadata),
                    Ok(None) => (),
                    // A broken header cannot prove which project may see its name.
                    Err(_) => issues.push("Check skill files and permissions".to_owned()),
                }
            }
        }
        skills.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        match self.servers() {
            Ok(config) => {
                for (name, server) in config {
                    if identifier(&name).is_err() || server.validate().is_err() {
                        issues.push("Check mcp.json server settings".to_owned());
                        continue;
                    }
                    servers.push(json!({
                        "name":name, "description":server.description,
                        "version":server.version()?, "source":"user/mcp.json",
                        "scope":"current project, read-only"
                    }));
                }
            }
            Err(_) => issues.push("Check mcp.json format and permissions".to_owned()),
        }
        Ok(json!({"skills":skills, "servers":servers, "issues":issues}))
    }

    fn servers(&self) -> Result<BTreeMap<String, Server>> {
        let path = self.base.join("mcp.json");
        if !path.try_exists()? {
            return Ok(BTreeMap::new());
        }
        let mut config: Config = serde_json::from_str(&read(&path)?)
            .map_err(|_| anyhow!("Invalid mcp.json configuration"))?;
        ensure!(config.servers.len() <= MAX_ENTRIES, "Too many MCP servers");
        // Only compare trusted absolute paths. Never follow an alias from another project.
        config.servers.retain(|_, s| s.projects.contains(&self.cwd));
        Ok(config.servers)
    }

    pub fn server(&self, name: &str) -> Result<Server> {
        identifier(name)?;
        let server = self
            .servers()?
            .remove(name)
            .context("MCP server is not configured for this project")?;
        server.validate()?;
        let path = server
            .command
            .canonicalize()
            .context("MCP executable is unavailable")?;
        ensure!(
            !path.starts_with(&self.cwd) && !path.starts_with(&self.root) && path == server.command,
            "Use a canonical MCP executable outside project and Helix storage"
        );
        let file = open(&path, true)?;
        ensure!(
            file.metadata()?.mode() & 0o111 != 0,
            "MCP file is not executable"
        );
        let mut hash = Sha256::new();
        let size = std::io::copy(&mut file.take(MAX_EXECUTABLE + 1), &mut hash)?;
        ensure!(
            size <= MAX_EXECUTABLE
                && format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&server.sha256),
            "MCP executable changed. Verify the installation before using it."
        );
        Ok(server)
    }

    fn load(&self, name: &str) -> Result<Option<(Value, String)>> {
        ensure!(valid_skill_name(name), "Invalid skill name");
        let parent = self.base.join("skills");
        let dir = parent.join(name);
        ensure!(
            check_directory(&parent)? && check_directory(&dir)?,
            "Skill is unavailable"
        );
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
            .map_err(|_| anyhow!("Invalid skill metadata"))?;
        ensure!(
            skill.name == name && (1..=1024).contains(&skill.description.trim().chars().count()),
            "Skill name or description does not match the directory"
        );
        let project = skill.metadata.get("helix-project");
        if project.is_some_and(|p| Path::new(p) != self.cwd) {
            return Ok(None);
        }
        let metadata = json!({
            "name":name, "description":skill.description, "source":"user/skills",
            "scope":if project.is_some() { "current project" } else { "all projects" },
            "version":digest(text.as_bytes()),
            "release":skill.metadata.get("version").map(|s| s.chars().take(128).collect::<String>())
        });
        Ok(Some((metadata, text)))
    }

    pub fn skill(&self, name: &str, version: &str, path: Option<&str>) -> Result<Value> {
        let (mut result, text) = self
            .load(name)?
            .context("Skill is unavailable in this project")?;
        ensure!(
            result["version"] == version,
            "Skill changed. Reload the catalog."
        );
        let path = path.unwrap_or("SKILL.md");
        let content = if path == "SKILL.md" {
            text
        } else {
            let mut dir = self.base.join("skills").join(name);
            let parts: Vec<_> = path.split('/').collect();
            ensure!(
                (2..=8).contains(&parts.len())
                    && matches!(parts[0], "assets" | "references" | "scripts")
                    && parts
                        .iter()
                        .all(|s| !s.starts_with('.') && identifier(s).is_ok()),
                "Invalid skill resource path"
            );
            for component in &parts[..parts.len() - 1] {
                dir.push(component);
                ensure!(check_directory(&dir)?, "Missing skill resource directory");
            }
            read(&dir.join(parts[parts.len() - 1]))?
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
    let metadata = match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        other => other?,
    };
    ensure!(
        metadata.is_dir()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.mode() & 0o022 == 0,
        "Use private extension directories without symlinks"
    );
    Ok(true)
}

fn open(path: &Path, executable: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.nlink() == 1
            && metadata.mode() & 0o022 == 0
            && (metadata.uid() == unsafe { libc::geteuid() } || executable && metadata.uid() == 0),
        "Extension file must be private, regular and unlinked from other paths"
    );
    Ok(file)
}

fn read(path: &Path) -> Result<String> {
    let mut text = String::new();
    open(path, false)?
        .take(MAX_FILE + 1)
        .read_to_string(&mut text)?;
    ensure!(
        text.len() as u64 <= MAX_FILE && !text.contains('\0'),
        "Invalid extension text file"
    );
    Ok(text)
}
