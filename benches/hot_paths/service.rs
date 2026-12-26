//! Direct service operations. See scripts/bench.sh and docs/load.md.
use super::{Shadow, merge::merge_lines};
use crate::{history, store};
use anyhow::Result;
use helix_memory::Memory;
use rusqlite::Connection;
use serde_json::json;
use std::{fs, hint::black_box};
use tempfile::{TempDir, tempdir};

#[path = "harness.rs"]
mod harness;
use harness::{measure, with_setup};

#[test]
#[ignore = "run with scripts/bench.sh"]
fn capture() -> Result<()> {
    let project = tempdir()?;
    let body = "const SAMPLE: u32 = 1;\n".repeat(40);
    for module in 0..16 {
        let dir = project.path().join(format!("module{module}"));
        fs::create_dir(&dir)?;
        for file in 0..64 {
            fs::write(
                dir.join(format!("{file}.rs")),
                format!("// {module}/{file}\n{body}"),
            )?;
        }
    }
    let empty = || -> Result<_> {
        let dir = tempdir()?;
        let git = Shadow::open(dir.path())?;
        Ok((dir, git))
    };
    let (_dir, git) = empty()?;
    let tree = git.capture(project.path())?.tree;
    assert_eq!(git.entries(&tree)?.len(), 1024);
    git.keep("baseline", &tree)?;
    let capture = |shadow: &Shadow| {
        let image = shadow.capture(black_box(project.path()))?;
        assert_eq!(image.tree, tree);
        Ok(image)
    };
    with_setup("capture.first.1024_files", 1, empty, |(_, shadow)| {
        capture(shadow)
    })?;
    measure("capture.unchanged.1024_files", 1, || capture(&git))
}

#[test]
#[ignore = "run with scripts/bench.sh"]
fn merge() -> Result<()> {
    // Each side edits 32 lines. Adjacent replacements exercise the fallback
    // for independent line edits grouped into a single hunk by diff3.
    let file = |owner: bool, agent: Option<usize>| {
        (0..2048)
            .map(|i| {
                let value = if owner && i % 64 == 1 {
                    "owner"
                } else if agent == Some(i % 64) {
                    "agent"
                } else {
                    "base"
                };
                format!("key_{i:04} = {value}\n")
            })
            .collect::<String>()
            .into_bytes()
    };
    let base = file(false, None);
    let ours = file(true, None);
    for (name, offset) in [("separate", 32), ("adjacent", 2), ("conflict", 1)] {
        let theirs = file(false, Some(offset));
        let combine = || merge_lines(black_box(&base), black_box(&ours), black_box(&theirs));
        assert_eq!(combine(), (offset != 1).then(|| file(true, Some(offset))));
        measure(&format!("merge.{name}.2048_lines"), 8, || Ok(combine()))?;
    }
    Ok(())
}

#[test]
#[ignore = "run with scripts/bench.sh"]
fn snapshots() -> Result<()> {
    let dir = tempdir()?;
    let mut db = Connection::open_in_memory()?;
    store::init(&mut db, dir.path())?.commit(&db, dir.path())?;
    db.execute_batch(
        "INSERT INTO threads(id,title,updated) VALUES('chat','History',1);
         WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<1000)
         INSERT INTO runs(id,thread,root_run,cwd,account,mode,grants,status,started,ended,budget,instructions)
         SELECT 'r'||i,'chat','r'||i,'.','fixture','local','[]','completed',1,2,10,'' FROM n;
         WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<100000)
         INSERT INTO events(id,run,kind,at,revision,text,data)
         SELECT i,'r'||(1+(i-1)/100),'assistant',i,1,'Sample event '||i,'{}' FROM n;
         UPDATE events SET text='Edited' WHERE id=99960;
         UPDATE event_edits SET cursor=2;",
    )?;
    let snapshot = |mut after| history::snapshot(&db, Some("chat"), &mut after, 1, true);
    let page = snapshot(None)?;
    assert!(page.earlier);
    assert_eq!(page.events.len(), 500);
    let delta = snapshot(Some(99_992))?;
    assert_eq!(delta.events.len(), 9);
    assert_eq!(delta.events[0]["text"], "Edited");
    measure("history.window.500_events", 4, || snapshot(black_box(None)))?;
    measure("history.delta.8_new_1_edited", 128, || {
        snapshot(black_box(Some(99_992)))
    })
}

fn archive_store() -> Result<(TempDir, Connection)> {
    let db = Connection::open_in_memory()?;
    helix_memory::init(&db)?;
    Ok((tempdir()?, db))
}

#[test]
#[ignore = "run with scripts/bench.sh"]
fn archive() -> Result<()> {
    let source = tempdir()?;
    let log = source.path().join("job.log");
    let mut bytes = b"job=3 status=ok\n".repeat(65_536);
    let marker = "retry_delay=17";
    let at = bytes.len() - marker.len() - 1;
    bytes[at..at + marker.len()].copy_from_slice(marker.as_bytes());
    assert_eq!(bytes.len(), 1 << 20);
    fs::write(&log, bytes)?;
    // A fresh store prevents an idempotent source lookup from replacing the copy.
    let save = |memory: &Memory| memory.archive_file("job", black_box(&log), "bash", false);
    with_setup("archive.copy_sync.1_mib", 1, archive_store, |(root, db)| {
        save(&Memory::new(db, root.path(), "project", "chat", "run"))
    })?;
    let (root, db) = archive_store()?;
    let memory = Memory::new(&db, root.path(), "project", "chat", "run");
    let id = save(&memory)?;
    let args = json!({"op":"recall","id":id,"query":marker});
    let recall = || {
        memory
            .prepare_read(black_box(&args))?
            .execute(|| false)?
            .finish(&memory)
    };
    assert_eq!(recall()?["match_offset"], at);
    measure("archive.recall_tail.1_mib", 4, recall)
}

#[test]
#[ignore = "run with scripts/bench.sh"]
fn replay() -> Result<()> {
    let (root, db) = archive_store()?;
    let memory = Memory::new(&db, root.path(), "project", "chat", "run");
    memory.user("goal", "Read the build log.")?;
    let preview = "sample log line\n".repeat(256);
    let result = json!({"ok":true,"exit_code":0,"preview":preview}).to_string();
    for step in 0..128 {
        let id = format!("step-{step}");
        memory.exchange(
            &id,
            &[json!({"type":"function_call","name":"workspace","call_id":id,"arguments":"{}"})],
            &[json!({"type":"function_call_output","call_id":id,"output":result})],
        )?;
    }
    let input = || black_box(&memory).input();
    assert_eq!(input()?.len(), 257);
    measure("replay.full.128_exchanges", 8, input)?;
    let plan = memory.command(json!({"op":"plan"}))?;
    let hidden: Vec<_> = plan["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| &o["id"])
        .collect();
    assert_eq!(hidden.len(), 16);
    memory.command(json!({"op":"edit","hide":hidden}))?;
    let edited = input()?;
    assert_eq!(edited.len(), 257);
    assert!(
        edited[256]["output"]
            .as_str()
            .unwrap()
            .contains("Helix omitted")
    );
    measure("replay.16_hidden.128_exchanges", 8, input)
}
