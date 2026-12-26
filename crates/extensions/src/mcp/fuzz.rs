//! All "servers" below are in-memory byte streams or files in one disposable
//! project. No command, account, network transport or browser is involved.
use super::*;
use crate::{fuzz::Rng, oauth};
use std::{fs, io::Cursor};

async fn pages(data: &[u8], width: usize) -> Option<BTreeMap<String, Value>> {
    let reader = BufReader::with_capacity(width, Cursor::new(data.to_vec()));
    let mut wire = Wire::stdio(reader, tokio::io::sink(), None, CancellationToken::new());
    let (tools, _) = list(&mut wire).await.ok()?;
    assert!(wire.reusable());
    assert!(tools.iter().all(|(name, tool)| tool["name"] == *name));
    Some(tools)
}

async fn check_frames(rng: &mut Rng) {
    let notice = json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"});
    let mut first = json!({"jsonrpc":"2.0","id":1,"result":{
        "tools":[{"name":"report"}],"nextCursor":"page-2","ttlMs":rng.below(10000)
    }});
    let mut second = json!({"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"read-λ"}]}});
    let kind = rng.below(9);
    match kind {
        0 => second["id"] = json!(u64::MAX),
        1 => second["error"] = json!({"code":-32601,"message":"unknown"}),
        2 => second["result"]["tools"][0]["name"] = json!("report"),
        3 => first["result"]["nextCursor"] = json!(32),
        4 => second["result"]["resultType"] = json!("continue"),
        5 => second["result"]["nextCursor"] = json!("page-2"),
        _ => {}
    }
    let last = json!({"jsonrpc":"2.0","id":3,"result":{"tools":[]}});
    let text = format!("{notice}\n{first}\r\n{second}\n{last}\n");
    let width = 1 + rng.below(80);
    let tools = pages(text.as_bytes(), width).await;
    if kind < 6 {
        assert!(tools.is_none());
    } else {
        assert_eq!(tools.unwrap().len(), 2);
    }

    // Damage delimiters and fields. Framing must not depend on the read size.
    let bytes = rng.mutate(text.as_bytes());
    assert_eq!(
        pages(&bytes, width).await,
        pages(&bytes, bytes.len().max(1)).await
    );
}

#[test]
#[ignore]
fn fuzz_mcp_and_skills() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let project = temp.path().join("project");
    let skill = project.join(".helix/skills/report");
    fs::create_dir_all(data.join("extensions")).unwrap();
    fs::create_dir_all(&skill).unwrap();
    let directory = Directory::new(&data, &project).unwrap();
    crate::fuzz::run(|seed, rng| {
        runtime.block_on(check_frames(rng));
        let port = [0, 8123, 65535, 65536, u64::MAX][rng.below(5)];
        let field = ["callbackPort", "callback_port"][rng.below(2)];
        let user = json!({"mcpServers":{"reports":{"url":"https://fixture.invalid/mcp",
            "oauth":{(field): port,"scope":"read list"}}}});
        fs::write(data.join("extensions/mcp.json"), user.to_string()).unwrap();
        let config = json!({"mcpServers":{
            "reports":{"disabled":true},
            "local":{"command":"sample","args":["--list"],"persistent":true,
                "idle_timeout_secs":rng.below(10),"oauth":{"client_id":"test"}}
        }});
        let document = format!(
            "---\nname: report\ndescription: >-\n  Read λ\n  reports.\nmetadata:\n  version: \"{seed}\"\n---\nRead a report.\n"
        );
        let config = rng.mutate(config.to_string().as_bytes());
        let markdown = rng.mutate(document.as_bytes());
        fs::write(project.join(".mcp.json"), config).unwrap();
        fs::write(skill.join("SKILL.md"), &markdown).unwrap();

        let catalog = directory.catalog(&data).unwrap();
        let saved = directory.server("reports").unwrap();
        assert!(!saved.project_defined());
        oauth::check_fuzzed_options(&saved, port, rng);
        if let Ok(local) = directory.server("local") {
            assert!(local.project_defined() && local.oauth.is_none());
            assert!(local.idle_timeout_secs() > 0);
        }
        let skills = catalog["skills"].as_array().unwrap();
        if markdown == document.as_bytes() {
            assert_eq!(skills[0]["release"], seed.to_string());
        }
        for entry in skills {
            let version = entry["version"].as_str().unwrap();
            let loaded = directory.skill(&data, "report", version, None).unwrap();
            assert_eq!(loaded["text"].as_str().unwrap().as_bytes(), markdown);
        }
    });
}
