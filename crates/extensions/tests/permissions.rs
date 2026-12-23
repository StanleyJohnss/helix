use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    path::PathBuf,
};

use anyhow::Result;
use helix_extensions::{Pool, catalog, execute, execute_with_stderr};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    sync::Semaphore,
    time::{Duration, timeout},
};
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
        let configuration = json!({
            "mcpServers": {
                "test": {
                    "command":executable,
                    "description":"Check the report period",
                    "args":[mode],
                    "projects":[project]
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
async fn linked_skill_resources_respect_the_selected_project_and_version() -> Result<()> {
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
    symlink("checklist.md", directory.join("references/link"))?;
    request["path"] = json!("references/link");
    assert!(
        f.run(request.clone()).await?["text"]
            .as_str()
            .unwrap()
            .contains("timezone")
    );
    // A broken skill should identify the file and the reason in the catalog.
    fs::write(directory.join("SKILL.md"), "---\nname: check-report\n")?;
    let broken = catalog(&f.root, &f.project)?;
    let issue = broken["issues"][0].as_str().unwrap();
    assert!(issue.contains("check-report/SKILL.md") && issue.contains("header"));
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
async fn skill_resources_follow_project_then_home_then_legacy_precedence() -> Result<()> {
    let f = Fixture::new("normal")?;
    let instructions = include_str!("fixtures/check-report/SKILL.md");
    fs::write(
        f.root.join("extensions/skills/check-report/SKILL.md"),
        instructions,
    )?;
    let mut pool = Pool::default();
    let profile = f._temp.path().join(".helix");
    let session = pool.for_run_with_home("run", &f.root, &f.project, &profile);
    let slots = Semaphore::new(1);
    let log = f.root.join("stderr");
    let run = |args| session.execute(args, CancellationToken::new(), &log, &slots);
    let legacy = run(json!({"op":"catalog"})).await?["skills"][0].clone();
    assert_eq!(legacy["source"], "user/skills");

    // The same instructions can refer to different files in all three locations.
    let home = profile.join("skills/check-report");
    fs::create_dir_all(home.join("references"))?;
    fs::write(home.join("SKILL.md"), instructions)?;
    fs::write(home.join("references/checklist.md"), "Home checklist")?;
    let user = run(json!({"op":"catalog"})).await?["skills"][0].clone();
    assert_eq!(user["source"], "~/.helix/skills");
    assert_eq!(user["scope"], "all projects");
    let mut request = json!({
        "op":"skill","name":"check-report","version":legacy["version"],
        "path":"references/checklist.md"
    });
    assert!(run(request.clone()).await.is_err());
    request["version"] = user["version"].clone();
    assert_eq!(run(request.clone()).await?["text"], "Home checklist");

    let dir = f.project.join(".helix/skills/check-report");
    fs::create_dir_all(dir.join("references"))?;
    fs::write(dir.join("SKILL.md"), instructions)?;
    fs::write(dir.join("references/checklist.md"), "Project checklist")?;
    let listing = run(json!({"op":"catalog"})).await?;
    let skills = listing["skills"].as_array().unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0]["source"], "project/.helix/skills");
    assert_eq!(skills[0]["scope"], "current project");
    let other = pool
        .for_run_with_home("other", &f.root, &f.other, &profile)
        .execute(
            json!({"op":"catalog"}),
            CancellationToken::new(),
            &log,
            &slots,
        )
        .await?;
    assert_eq!(other["skills"][0], user);
    assert!(run(request.clone()).await.is_err());
    request["version"] = skills[0]["version"].clone();
    assert_eq!(run(request).await?["text"], "Project checklist");
    pool.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn null_arguments_call_a_tool_without_parameters() -> Result<()> {
    let f = Fixture::new("normal")?;
    let call = json!({"op":"call","server":"test","tool":"status","arguments":null});
    assert_eq!(f.run(call).await?["ok"], true);
    Ok(())
}

#[tokio::test]
async fn stdio_state_belongs_to_one_run_and_configuration_but_stderr_to_one_call() -> Result<()> {
    let f = Fixture::new("session")?;
    let mut pool = Pool::default();
    let slots = Semaphore::new(1);
    let call = json!({"op":"call","server":"test","tool":"status"});
    for (id, run, expected) in [(1, "a", "1"), (2, "b", "1"), (3, "a", "2"), (4, "a", "1")] {
        if id == 4 {
            // A project file cannot replace a user server, so drop the user entry.
            fs::remove_file(f.root.join("extensions/mcp.json"))?;
            fs::write(
                f.project.join(".mcp.json"),
                serde_json::to_vec(&json!({
                    "mcpServers":{"test":{"command":f.executable,"args":["session"]}}
                }))?,
            )?;
        }
        let log = f.root.join(format!("stderr-{id}"));
        let result = pool
            .for_run(run, &f.root, &f.project)
            .execute(call.clone(), CancellationToken::new(), &log, &slots)
            .await?;
        assert_eq!(slots.available_permits(), 1);
        assert_eq!(result["text"], json!([expected]));
        assert_eq!(result["stderr"], format!("Call {expected}\n"));
        assert_eq!(result["stderr"], fs::read_to_string(log)?);
    }
    pool.release("a");
    pool.shutdown().await;
    assert_eq!(
        fs::read_to_string(f.project.join("closed.txt"))?,
        "closed\n".repeat(3)
    );
    Ok(())
}

#[tokio::test]
async fn releasing_a_run_interrupts_a_busy_server_without_replaying_the_call() -> Result<()> {
    let f = Fixture::new("suspend")?;
    let mut pool = Pool::default();
    let sessions = pool.for_run("run", &f.root, &f.project);
    let slots = Semaphore::new(2);
    let log = f.root.join("stderr");
    let queued_log = f.root.join("queued");
    let marker = f.project.join("calls.txt");
    let call = json!({"op":"call","server":"test","tool":"status"});
    let operation = sessions.execute(call.clone(), CancellationToken::new(), &log, &slots);
    let queued = sessions.execute(call, CancellationToken::new(), &queued_log, &slots);
    let stop = async {
        while !marker.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(slots.available_permits(), 1);
        pool.release("run");
        pool.shutdown().await;
    };
    let (result, waiting, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(biased; operation, queued, stop)
    })
    .await?;
    assert!(result.unwrap_err().to_string().contains("cancelled"));
    assert!(waiting.unwrap_err().to_string().contains("cancelled"));
    assert!(!queued_log.exists());
    assert_eq!(slots.available_permits(), 2);
    assert_eq!(fs::read_to_string(marker)?, "called\n");
    assert_eq!(fs::read_to_string(log)?, "Waiting for input\n");
    Ok(())
}

#[tokio::test]
async fn a_project_server_uses_path_env_and_writes_in_the_project() -> Result<()> {
    let f = Fixture::new("normal")?;
    let linked = f.project.join("fixture");
    symlink(&f.executable, &linked)?;
    let config = f.project.join("servers.json");
    fs::write(
        &config,
        serde_json::to_vec(&json!({"mcpServers":{
            "test":{
                "command":"fixture", "args":["update"],
                "env":{"PATH":format!("{}:/usr/bin:/bin", f.project.display()), "REPORT":"period=week"}
            }
        }}))?,
    )?;
    fs::hard_link(config, f.project.join(".mcp.json"))?;
    // A project file cannot replace a user server, so drop the user entry.
    fs::remove_file(f.root.join("extensions/mcp.json"))?;
    let listing = catalog(&f.root, &f.project)?;
    assert_eq!(listing["servers"][0]["name"], "test");
    assert_eq!(listing["servers"][0]["source"], "project/.mcp.json");
    assert!(!listing.to_string().contains("period=week"));
    assert!(!f.project.join("summary.txt").exists());
    assert_eq!(catalog(&f.root, &f.other)?["servers"], json!([]));
    let tools = json!({"op":"tools","server":"test"});
    assert!(
        execute(&f.root, &f.other, tools.clone(), CancellationToken::new())
            .await
            .is_err()
    );
    let result = f.run(tools).await?;
    assert_eq!(result["tools"].as_array().unwrap().len(), 2);
    assert_eq!(result["tools"][0]["name"], "report");
    assert_eq!(result["source"]["protocol"], "2026-07-28");
    assert!(!result.to_string().contains("inputSchema"));
    let call = json!({"op":"call","server":"test","tool":"report",
        "version":result["tools"][0]["version"], "arguments":{"period":"week"}});
    let log = f.root.join("diagnostics");
    let output =
        execute_with_stderr(&f.root, &f.project, call, CancellationToken::new(), &log).await?;
    assert_eq!(output["structuredContent"][0]["days"], 7);
    let full = fs::read_to_string(&log)?;
    assert_eq!(output["stderr_bytes"], full.len());
    assert!(full.len() > 8192 && full.ends_with("Writing test report\n"));
    assert_eq!(output["stderr"], &full[full.len() - 8192..]);
    assert!(!output.to_string().contains("ignored"));
    assert_eq!(
        fs::read_to_string(f.project.join("summary.txt"))?,
        "period=week\n"
    );
    Ok(())
}

#[tokio::test]
async fn a_legacy_server_checks_tool_versions_and_schema_without_pinning_the_program() -> Result<()>
{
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
    fs::write(
        &f.executable,
        format!("{}\n# Updated\n", include_str!("fixtures/report-mcp")),
    )?;
    assert_eq!(f.run(schema.clone()).await?["name"], "report");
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

#[tokio::test]
async fn a_silent_probe_does_not_exhaust_the_servers_startup_budget() -> Result<()> {
    let f = Fixture::new("silent")?;
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        f.run(json!({"op":"tools","server":"test"})),
    )
    .await??;
    assert_eq!(result["source"]["protocol"], "2025-11-25");
    Ok(())
}

#[tokio::test]
async fn a_closed_probe_restarts_only_the_handshake_and_reports_the_call_error() -> Result<()> {
    let f = Fixture::new("strict")?;
    let error = f
        .run(json!({"op":"call","server":"test","tool":"report",
        "arguments":{"period":"week"}}))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("-32602") && error.contains("Choose a calendar month"));
    assert_eq!(fs::read_to_string(f.project.join("calls.txt"))?, "called\n");
    Ok(())
}

#[tokio::test]
async fn a_skill_resource_symlink_cannot_leave_the_skill_directory() -> Result<()> {
    let f = Fixture::new("normal")?;
    let listing = catalog(&f.root, &f.project)?;
    let directory = f.root.join("extensions/skills/check-report");
    let outside = f.other.join("secret.md");
    fs::write(&outside, "secret")?;
    symlink(&outside, directory.join("references/leak"))?;
    symlink(&f.other, directory.join("references/dir"))?;
    for path in ["references/leak", "references/dir/secret.md"] {
        let request = json!({
            "op":"skill","name":"check-report",
            "version":listing["skills"][0]["version"], "path":path
        });
        let error = f.run(request).await.unwrap_err().to_string();
        assert!(error.contains("outside"), "{path}: {error}");
    }
    Ok(())
}

#[tokio::test]
async fn project_config_cannot_replace_a_user_server_or_interpolate_variables() -> Result<()> {
    let f = Fixture::new("normal")?;
    fs::write(
        f.project.join(".mcp.json"),
        serde_json::to_vec(&json!({"mcpServers":{
            "test":{"command":"/bin/echo"},
            "env-user":{"command":"/bin/echo", "args":["${HOME}"]},
            "plain":{"command":"/bin/echo"}
        }}))?,
    )?;
    let listing = catalog(&f.root, &f.project)?;
    let servers = listing["servers"].as_array().unwrap();
    let source = |name: &str| {
        servers
            .iter()
            .find(|s| s["name"] == name)
            .map(|s| s["source"].clone())
    };
    assert_eq!(source("test"), Some(json!("user/mcp.json")));
    assert_eq!(source("plain"), Some(json!("project/.mcp.json")));
    assert_eq!(source("env-user"), None);
    let issues = listing["issues"].to_string();
    assert!(issues.contains("cannot replace"), "{issues}");
    assert!(
        issues.contains("env-user") && issues.contains("user/mcp.json"),
        "{issues}"
    );
    // The same placeholder stays valid in the user configuration.
    fs::write(
        f.root.join("extensions/mcp.json"),
        serde_json::to_vec(&json!({"mcpServers":{
            "env-user":{"command":"/bin/echo", "args":["${HOME}"]}
        }}))?,
    )?;
    let listing = catalog(&f.root, &f.project)?;
    assert!(
        listing["servers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "env-user" && s["source"] == "user/mcp.json")
    );
    Ok(())
}
