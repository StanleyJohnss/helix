use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    path::PathBuf,
};

use anyhow::Result;
use helix_extensions::{catalog, execute};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    project: PathBuf,
    other: PathBuf,
    executable: PathBuf,
}

impl Fixture {
    fn new(mode: &str) -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().canonicalize()?;
        let project = base.join("active project");
        let other = base.join("other");
        let root = base.join("private");
        let executable = base.join("report-mcp");
        let ext = root.join("extensions");
        let skill = ext.join("skills/check-report");
        fs::create_dir_all(&project)?;
        fs::create_dir_all(&other)?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(skill.join("references"))?;
        fs::write(
            skill.join("SKILL.md"),
            include_str!("fixtures/check-report/SKILL.md").replace(
                "metadata:",
                &format!("metadata:\n  helix-project: '{}'", project.display()),
            ),
        )?;
        fs::write(
            skill.join("references/checklist.md"),
            include_str!("fixtures/check-report/references/checklist.md"),
        )?;
        let program = include_bytes!("fixtures/report-mcp");
        fs::write(&executable, program)?;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
        let control = root.join("session-data");
        fs::write(&control, "synthetic\n")?;
        let configuration = json!({
            "mcpServers": {
                "test": {
                    "command":executable,
                    "sha256":format!("{:x}",Sha256::digest(program)),
                    "description":"Check the report period",
                    "args":[mode,control],
                    "projects":[project],
                    "tools":["report"]
                }
            }
        });
        fs::write(ext.join("mcp.json"), serde_json::to_vec(&configuration)?)?;
        for file in [
            skill.join("SKILL.md"),
            skill.join("references/checklist.md"),
            ext.join("mcp.json"),
        ] {
            fs::set_permissions(file, fs::Permissions::from_mode(0o600))?;
        }
        Ok(Self {
            _temp: temp,
            root,
            project,
            other,
            executable,
        })
    }

    async fn run(&self, args: Value) -> Result<Value> {
        execute(&self.root, &self.project, args, CancellationToken::new()).await
    }
}

#[tokio::test]
async fn skill_references_cannot_escape_a_versioned_project_grant() -> Result<()> {
    let f = Fixture::new("normal")?;
    let listing = catalog(&f.root, &f.project)?;
    assert_eq!(listing["issues"], json!([]));
    assert!(!listing.to_string().contains("Compare the date"));
    assert_eq!(catalog(&f.root, &f.other)?["skills"], json!([]));
    let mut request = json!({
        "op":"skill","name":"check-report","version":listing["skills"][0]["version"]
    });
    assert!(
        f.run(request.clone()).await?["text"]
            .as_str()
            .unwrap()
            .contains("Compare the date")
    );
    let directory = f.root.join("extensions/skills/check-report");
    request["path"] = json!("references/checklist.md");
    assert!(
        f.run(request.clone()).await?["text"]
            .as_str()
            .unwrap()
            .contains("timezone")
    );
    symlink(
        f.root.join("session-data"),
        directory.join("references/link"),
    )?;
    request["path"] = json!("references/link");
    assert!(f.run(request.clone()).await.is_err());
    // A partially edited skill still belongs to its original project.
    fs::write(directory.join("SKILL.md"), "---\nname: check-report\n")?;
    assert!(
        !catalog(&f.root, &f.other)?
            .to_string()
            .contains("check-report")
    );
    fs::write(
        directory.join("SKILL.md"),
        include_str!("fixtures/check-report/SKILL.md"),
    )?;
    request["path"] = json!("SKILL.md");
    assert!(
        f.run(request)
            .await
            .unwrap_err()
            .to_string()
            .contains("changed")
    );
    Ok(())
}

#[tokio::test]
async fn mcp_is_project_bound_and_cannot_write_or_read_service_state() -> Result<()> {
    let f = Fixture::new("isolation")?;
    let listing = catalog(&f.root, &f.project)?;
    assert_eq!(listing["servers"][0]["name"], "test");
    assert_eq!(catalog(&f.root, &f.other)?["servers"], json!([]));
    let tools = json!({"op":"tools","server":"test"});
    assert!(
        execute(&f.root, &f.other, tools.clone(), CancellationToken::new())
            .await
            .is_err()
    );
    let result = f.run(tools).await?;
    assert_eq!(result["tools"].as_array().unwrap().len(), 1);
    assert_eq!(result["tools"][0]["name"], "report");
    assert_eq!(result["source"]["protocol"], "2026-07-28");
    assert!(!result.to_string().contains("inputSchema"));
    let call = json!({"op":"call","server":"test","tool":"report",
        "version":result["tools"][0]["version"], "arguments":{"period":"week"}});
    let output = f.run(call).await?;
    assert_eq!(output["structuredContent"][0]["days"], 7);
    assert!(!output.to_string().contains("ignored"));
    assert!(!f.project.join("unexpected").exists());
    Ok(())
}

#[tokio::test]
async fn a_legacy_server_cannot_change_the_approved_tool_or_binary() -> Result<()> {
    let f = Fixture::new("legacy")?;
    let schema = json!({"op":"schema","server":"test","tool":"report"});
    let tool = f.run(schema.clone()).await?;
    assert_eq!(tool["source"]["protocol"], "2025-11-25");
    assert_eq!(tool["inputSchema"]["type"], "object");
    let mut request = json!({"op":"call","server":"test","tool":"report",
        "version":"obsolete","arguments":{"period":"week"}});
    assert!(
        f.run(request.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("changed")
    );
    request["version"] = tool["version"].clone();
    request["arguments"] = json!({"unexpected":true});
    assert!(
        f.run(request)
            .await
            .unwrap_err()
            .to_string()
            .contains("schema")
    );
    fs::write(&f.executable, "#!/bin/sh\nexit 0\n")?;
    assert!(
        f.run(schema.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("changed")
    );
    fs::rename(&f.executable, f.executable.with_extension("disabled"))?;
    assert!(
        f.run(schema)
            .await
            .unwrap_err()
            .to_string()
            .contains("unavailable")
    );
    Ok(())
}

#[tokio::test]
async fn an_unmatched_server_reply_is_never_delivered() -> Result<()> {
    let f = Fixture::new("mismatch")?;
    let error = f
        .run(json!({"op":"tools","server":"test"}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("ID mismatch"));
    Ok(())
}
