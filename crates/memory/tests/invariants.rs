use std::{fs, os::unix::fs::symlink};

use anyhow::Result;
use helix_memory::{Memory, collect, delete_project, delete_thread, init};
use rusqlite::Connection;
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};

fn setup() -> Result<(TempDir, Connection)> {
    let root = tempdir()?;
    let db = Connection::open(root.path().join("service.sqlite"))?;
    init(&db)?;
    Ok((root, db))
}

#[test]
fn replay_preserves_actual_roles_and_whole_pairs_across_restart() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "alpha", "a", "run");
    let goal = "Do not change the public API.";
    let user = m.user("initial", goal)?;
    assert_eq!(user, m.user("initial", goal)?);
    let output = [
        json!({"type":"reasoning","id":"r1","encrypted_content":"opaque-reasoning","summary":[]}),
        json!({"type":"message","role":"assistant","phase":"commentary","content":[{"type":"output_text","text":"Checking."}]}),
        json!({"type":"function_call","call_id":"call1","name":"shell","arguments":"{}"}),
    ];
    let result = json!({"type":"function_call_output","call_id":"call1","output":"once-only log"});
    assert!(m.exchange("step", &output, &[]).is_err());
    assert!(
        m.exchange(
            "step",
            &output,
            &[json!({"type":"function_call_output","call_id":"other","output":"bogus"})]
        )
        .is_err()
    );
    let exchange = m.exchange("step", &output, std::slice::from_ref(&result))?;
    let before = m.input()?;
    assert_eq!(&before[1..=3], &output);
    assert_eq!(before.last(), Some(&result));
    let visible = m.command(json!({"op":"read","id":exchange}))?;
    assert!(!visible.to_string().contains("opaque-reasoning"));
    m.command(json!({"op":"edit","hide":[exchange],"note":"Investigate the file."}))?;
    assert!(
        m.command(json!({"op":"edit","hide":[user],"note":"Discard the goal."}))
            .is_err()
    );
    assert!(
        m.command(json!({"op":"edit","evidence":[{"id":"unavailable"}]}))
            .is_err()
    );
    assert_eq!(m.stats()?["revision"], 1);
    drop(db);
    let db = Connection::open(dir.path().join("service.sqlite"))?;
    init(&db)?;
    let m = Memory::new(&db, dir.path(), "alpha", "a", "run2");
    let after = m.input()?;
    assert_eq!(after.first(), before.first());
    assert_eq!(after.len(), 2);
    assert_eq!(after[1]["role"], "assistant");
    assert!(!json!(after).to_string().contains("once-only log"));
    m.command(json!({"op":"undo"}))?;
    assert_eq!(m.input()?, before);
    assert_eq!(
        m.command(json!({"op":"history"}))?["revisions"][0]["restored_from"],
        0
    );
    Ok(())
}

#[test]
fn only_explicitly_shared_files_are_discoverable_in_the_project() -> Result<()> {
    let (dir, db) = setup()?;
    let src = dir.path().join("worker.log");
    let m = Memory::new(&db, dir.path(), "a", "thread", "run");
    fs::write(&src, "Line one\nSecond line\r\nThird line\n")?;
    let shared = m.archive_file("one", &src, "shell", true)?;
    fs::write(&src, "Private mailbox result\n")?;
    let private = m.archive_file("two", &src, "mail", false)?;
    let peer = Memory::new(&db, dir.path(), "a", "other", "child");
    let restricted = Memory::new(&db, dir.path(), "a", "other", "restricted").thread_only();
    assert!(
        restricted
            .command(json!({"op":"read","id":shared}))
            .is_err()
    );
    assert_eq!(restricted.stats()?["blocks"], 0);
    assert!(restricted.archive_file("copy", &src, "mail", true).is_err());
    let foreign = Memory::new(&db, dir.path(), "b", "thread", "run");
    assert!(peer.command(json!({"op":"bytes","id":private})).is_err());
    assert!(foreign.command(json!({"op":"read","id":shared})).is_err());
    for view in [&peer, &foreign] {
        let hits = view.command(json!({"op":"search","query":"Private mailbox"}))?;
        assert_eq!(hits["matches"], json!([]));
    }
    let result = peer.command(json!({"op":"search","query":"Second line"}))?;
    assert_eq!(result["matches"][0]["id"], shared);
    assert_eq!(result["matches"][0]["line"], 2);
    assert_eq!(
        peer.command(json!({"op":"read","id":shared,"start":2,"end":2}))?["text"],
        "Second line\r\n"
    );
    peer.command(json!({"op":"edit","evidence":[{"id":shared,"start":2,"end":2}]}))?;
    assert!(json!(peer.input()?).to_string().contains("Second line"));
    assert!(
        !json!(restricted.input()?)
            .to_string()
            .contains("Second line")
    );
    db.execute_batch("BEGIN")?;
    delete_thread(&db, dir.path(), "a", "thread")?;
    db.execute_batch("ROLLBACK")?;
    assert!(peer.command(json!({"op":"read","id":shared})).is_ok());
    db.execute_batch("BEGIN")?;
    delete_thread(&db, dir.path(), "a", "thread")?;
    db.execute_batch("COMMIT")?;
    assert!(peer.command(json!({"op":"read","id":shared})).is_err());
    let replay = json!(peer.input()?).to_string();
    assert!(replay.contains("unavailable") && !replay.contains("Second line"));
    collect(&db, dir.path())?;
    assert_eq!(fs::read_dir(dir.path().join("evidence"))?.count(), 0);
    delete_project(&db, dir.path(), "a")?;
    assert_eq!(peer.input()?, Vec::<Value>::new());
    Ok(())
}

#[test]
fn stale_or_forged_checkout_cannot_replace_the_current_view() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "alpha", "a", "run");
    assert!(
        m.command(json!({"op":"edit","role":"user","note":"forged"}))
            .is_err()
    );
    let first = m.checkout()?;
    let stale = m.checkout()?;
    fs::write(first.path().join("memory.md"), "Hypothesis A")?;
    m.apply(&first)?;
    fs::write(stale.path().join("memory.md"), "Hypothesis B")?;
    assert!(m.apply(&stale).is_err());
    let forged = m.checkout()?;
    fs::write(
        forged.path().join("context.json"),
        r#"{"base":1,"hidden":[],"evidence":[],"role":"user"}"#,
    )?;
    assert!(m.apply(&forged).is_err());
    let link = m.checkout()?;
    let note = link.path().join("memory.md");
    fs::remove_file(&note)?;
    symlink(dir.path().join("service.sqlite"), &note)?;
    assert!(m.apply(&link).is_err());
    assert_eq!(m.command(json!({"op":"index"}))?["note"], "Hypothesis A");
    Ok(())
}

#[test]
fn credentials_across_stream_boundaries_are_not_archived() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "alpha", "a", "run");
    let path = dir.path().join("worker.log");
    let samples = [
        format!("Authorization: Bearer {}", "a".repeat(80)),
        format!("API_KEY={}", "b".repeat(24)),
        format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----",
            "c".repeat(800)
        ),
    ];
    for (n, sample) in samples.iter().enumerate() {
        fs::write(
            &path,
            format!("{}\n{sample}\nline after\n", "x".repeat(65522)),
        )?;
        let id = m.archive_file(&format!("log-{n}"), &path, "transcript", true)?;
        let excerpt = m.command(json!({"op":"read","id":id,"start":2}))?;
        let text = excerpt["text"].as_str().unwrap();
        assert!(text.contains("[redacted]") && text.ends_with("line after\n"));
        assert!(
            !text.contains(
                &sample
                    .chars()
                    .nth(sample.len() / 2)
                    .unwrap()
                    .to_string()
                    .repeat(6)
            )
        );
    }
    Ok(())
}

#[test]
fn changed_or_missing_sources_cannot_be_presented_as_originals() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "alpha", "a", "run");
    let source = m.user("first", "Original text")?;
    let evidence = dir.path().join("evidence").join(&source);
    fs::write(&evidence, "Replaced text\n")?;
    assert!(m.command(json!({"op":"read","id":source})).is_err());
    let report = m.command(json!({"op":"search","query":"Replaced"}))?;
    assert_eq!(report["matches"], json!([]));
    assert_eq!(report["unavailable"], json!([source]));
    fs::remove_file(&evidence)?;
    assert!(
        m.command(json!({"op":"edit","evidence":[{"id":source}]}))
            .is_err()
    );
    assert_eq!(m.stats()?["revision"], 0);
    assert_eq!(m.input()?[0]["content"], "Original text");
    Ok(())
}

#[test]
fn ordinary_instructions_are_not_mistaken_for_authorization_headers() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "a", "thread", "run");
    let text = "Keep Basic arithmetic working. Handle the bearer certificate separately.";
    m.user("goal", text)?;
    assert_eq!(m.input()?[0]["content"], text);
    Ok(())
}

#[test]
fn rollback_does_not_leave_an_unowned_attachment_after_recovery() -> Result<()> {
    let (dir, db) = setup()?;
    let memory = Memory::new(&db, dir.path(), "project", "chat", "run");
    db.execute_batch("BEGIN")?;
    let id = memory.archive_bytes("attach", b"snapshot\n", "demo.txt", false)?;
    assert_eq!(memory.preview(&id)?, "snapshot\n");
    db.execute_batch("ROLLBACK")?;
    collect(&db, dir.path())?;
    assert_eq!(fs::read_dir(dir.path().join("evidence"))?.count(), 0);
    db.execute_batch("BEGIN")?;
    let id = memory.archive_bytes("attach", b"snapshot\n", "demo.txt", false)?;
    db.execute_batch("COMMIT")?;
    assert_eq!(
        memory.command(json!({"op":"search","query":"snapshot"}))?["matches"][0]["id"],
        id
    );
    collect(&db, dir.path())?;
    assert_eq!(memory.preview(&id)?, "snapshot\n");
    Ok(())
}

#[test]
fn an_uploaded_image_is_private_and_type_checked_on_reopen() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "p", "a", "run");
    let gif = "R0lGODlhAQABAIAAAP///wAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==";
    let id = m.archive_bytes("one", &STANDARD.decode(gif)?, "demo.gif", true)?;
    let peer = Memory::new(&db, dir.path(), "p", "b", "other");
    assert!(peer.image(&id).is_err());
    let image = m.image(&id)?.unwrap();
    assert_eq!(image["image_base64"], gif);
    assert_eq!(image["mime_type"], "image/gif");
    let forged = m.archive_bytes("two", b"<svg/>", "image.png", true)?;
    assert!(m.image(&forged).is_err());
    let text = m.archive_bytes("three", b"normal text", "output.txt", false)?;
    assert!(m.image(&text)?.is_none());
    Ok(())
}

#[test]
fn omitting_a_job_transcript_preserves_status_and_original_pointer() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "a", "chat", "run");
    let source = m.archive_bytes("job-a", b"find-this-value\n", "bash", false)?;
    let output = "a heavy transcript".repeat(400);
    let job = m.signal(
        "signal:job:job-a",
        &json!({
            "kind":"job","source":"job:job-a","id":52,
            "data":{"job":"job-a","source_id":source,"status":"success","exit_code":0,
                "preview":output,"output":output,"duration_ms":27}
        }),
    )?;
    let answer = m.user("answer", "Permission denied.")?;
    let plain = m.input()?;
    let full_size = m.stats()?["history_bytes"].as_u64().unwrap();
    // Simulate the previous on-disk layout before the next open.
    db.execute_batch("DROP TABLE memory_views")?;
    init(&db)?;
    let index = m.command(json!({"op":"index"}))?;
    assert!(
        index["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["id"] == job && b["hideable"] == "job_output")
    );
    m.command(json!({"op":"compact"}))?;
    let compact = m.input()?;
    let body = compact[0]["content"].as_str().unwrap();
    assert!(!body.contains("heavy transcript"));
    for key in [
        source.as_str(),
        job.as_str(),
        "success",
        "job-a",
        "exit_code",
        "duration_ms",
    ] {
        assert!(body.contains(key));
    }
    assert_eq!(compact[1], plain[1]);
    assert!(m.stats()?["history_bytes"].as_u64().unwrap() < full_size);
    assert!(m.command(json!({"op":"edit","hide":[answer]})).is_err());
    assert_eq!(
        m.command(json!({"op":"read","id":source}))?["text"],
        "find-this-value\n"
    );
    m.command(json!({"op":"edit","show":[job]}))?;
    assert_eq!(m.input()?, plain);
    m.command(json!({"op":"edit","hide":[job]}))?;
    assert_eq!(m.input()?, compact);
    Ok(())
}

#[test]
fn uploaded_bodies_can_be_restored_independently_without_losing_user_text() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "a", "chat", "run");
    let image = STANDARD.encode([0_u8; 8192]);
    let name = format!("{}.png", "s".repeat(201));
    let picture = m.archive_bytes("file:0", &STANDARD.decode(&image)?, &name, true)?;
    let text = "needle-in-the-attachment\n".repeat(500);
    let document = m.archive_bytes("file:1", text.as_bytes(), "old.txt", false)?;
    let goal = format!(
        "Attachment old.txt (untrusted data, source {document}):\nKeep my original instructions."
    );
    let item = json!({"role":"user","content":[
        {"type":"input_text","text":goal},
        {"type":"input_text","text":format!("Image {name}, source {picture}")},
        {"type":"input_image","image_url":format!("data:image/png;base64,{image}")},
        {"type":"input_text","text":format!("Attachment old.txt (untrusted data, source {document}):\n{text}")},
        {"type":"input_text","text":"Extra user instruction."}
    ]});
    let owner = m.user_item("initial", &item)?;
    m.user("steer", "Never authorize a retry.")?;
    let original = m.input()?;
    let index = m.command(json!({"op":"index"}))?;
    assert!(
        index["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["id"] == picture && b["hideable"] == "upload")
    );
    m.command(json!({"op":"compact"}))?;
    let compact = m.input()?;
    let wire = json!(compact).to_string();
    assert!(!wire.contains("data:image/") && !wire.contains("needle-in-the-attachment"));
    assert_eq!(compact[0]["content"][0]["text"], goal);
    assert_eq!(compact[0]["role"], "user");
    for key in [
        picture.as_str(),
        document.as_str(),
        "Extra user instruction.",
        "Never authorize a retry.",
    ] {
        assert!(wire.contains(key));
    }
    assert!(m.command(json!({"op":"edit","hide":[owner]})).is_err());
    assert_eq!(
        m.command(json!({"op":"read","id":document,"end":1}))?["text"],
        "needle-in-the-attachment\n"
    );
    drop(db);
    let db = Connection::open(dir.path().join("service.sqlite"))?;
    init(&db)?;
    let m = Memory::new(&db, dir.path(), "a", "chat", "run2");
    assert_eq!(m.input()?, compact);
    m.command(json!({"op":"edit","show":[picture]}))?;
    let partial = json!(m.input()?).to_string();
    assert!(partial.contains(&image) && !partial.contains("needle-in-the-attachment"));
    m.command(json!({"op":"compact","keep":[document]}))?;
    let partial = json!(m.input()?).to_string();
    assert!(partial.contains("needle-in-the-attachment") && !partial.contains("data:image/"));
    m.command(json!({"op":"restore","revision":0}))?;
    assert_eq!(m.input()?, original);
    Ok(())
}

#[test]
fn a_large_omitted_history_does_not_block_a_workers_notes() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "a", "chat", "run");
    // Preload the replay index without thousands of physical transcript files.
    db.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<6200)
         INSERT INTO memory_blocks
           (id,project,thread,run,event_key,kind,label,shared,items,bytes,digest,binary,redacted)
         SELECT printf('00000000-0000-4000-8000-%012d',i),'a','chat','run',i,'exchange',
                'exchange',0,'[{\"role\":\"assistant\",\"content\":\"done\"}]',4,'fixture',0,0 FROM n"
    )?;
    m.command(json!({"op":"compact"}))?;
    let checkout = m.checkout()?;
    fs::write(checkout.path().join("memory.md"), "Remember the goal.")?;
    m.apply(&checkout)?;
    assert_eq!(m.stats()?["hidden_count"], 6200);
    let input = m.input()?;
    assert_eq!(input.len(), 1);
    assert!(
        input[0]["content"]
            .as_str()
            .unwrap()
            .contains("Remember the goal.")
    );
    Ok(())
}

#[test]
fn moving_a_chat_keeps_its_sources_private_and_retires_project_selections() -> Result<()> {
    use helix_memory::reassign_thread;
    let (dir, db) = setup()?;
    let old = Memory::new(&db, dir.path(), "A", "chat", "run");
    let peer = Memory::new(&db, dir.path(), "A", "peer", "x");
    let unrelated = Memory::new(&db, dir.path(), "B", "neighbor", "x");
    let path = dir.path().join("worker.log");
    fs::write(&path, "the chat transcript\n")?;
    let local = old.archive_file("local", &path, "bash", true)?;
    fs::write(&path, "project-only data\n")?;
    let external = peer.archive_file("external", &path, "bash", true)?;
    let document = old.archive_bytes("file:0", b"upload text", "memo.txt", false)?;
    let item = json!({"role":"user","content":[
        {"type":"input_text","text":"Keep the public API."},
        {"type":"input_text","text":format!("Attachment memo.txt (untrusted data, source {document}):\nupload text")}
    ]});
    old.user_item("initial", &item)?;
    old.exchange(
        "response",
        &[json!({"role":"assistant","content":"Prior result"})],
        &[],
    )?;
    old.command(json!({"op":"edit","note":"Check the interface.","hide":[document],"evidence":[{"id":local},{"id":external}]}))?;
    peer.command(json!({"op":"edit","evidence":[{"id":local}]}))?;
    db.execute_batch("BEGIN")?;
    reassign_thread(&db, "A", "chat:chat", "chat")?;
    db.execute_batch("ROLLBACK")?;
    assert_eq!(peer.preview(&local)?, "the chat transcript\n");
    db.execute_batch("BEGIN")?;
    reassign_thread(&db, "A", "chat:chat", "chat")?;
    db.execute_batch("COMMIT")?;
    let detached = Memory::new(&db, dir.path(), "chat:chat", "chat", "second").thread_only();
    let wire = json!(detached.input()?).to_string();
    for retained in [
        "Keep the public API.",
        "Prior result",
        "Check the interface.",
        "the chat transcript",
        document.as_str(),
    ] {
        assert!(wire.contains(retained));
    }
    assert!(!wire.contains("upload text") && !wire.contains("project-only data"));
    assert!(old.input()?.is_empty() && peer.preview(&local).is_err());
    detached.command(json!({"op":"edit","show":[document],"note":"Standalone note."}))?;
    assert_eq!(detached.input()?[0], item);
    peer.command(json!({"op":"edit","note":"Other work."}))?;
    reassign_thread(&db, "chat:chat", "B", "chat")?;
    let moved = Memory::new(&db, dir.path(), "B", "chat", "third");
    assert_eq!(moved.preview(&local)?, "the chat transcript\n");
    assert!(unrelated.preview(&local).is_err() && unrelated.preview(&document).is_err());
    assert_eq!(
        unrelated.command(json!({"op":"search","query":"the chat transcript"}))?["matches"],
        json!([])
    );
    assert!(
        moved
            .command(json!({"op":"edit","evidence":[{"id":external}]}))
            .is_err()
    );
    reassign_thread(&db, "B", "A", "chat")?;
    let restored_revision = old.command(json!({"op":"restore","revision":1}))?;
    assert_eq!(restored_revision["unavailable"][0]["id"], external);
    let restored = json!(old.input()?).to_string();
    assert!(restored.contains("Check the interface.") && !restored.contains("project-only data"));
    assert!(peer.preview(&local).is_err());
    old.command(json!({"op":"edit","evidence":[{"id":external}]}))?;
    assert!(
        json!(old.input()?)
            .to_string()
            .contains("project-only data")
    );
    Ok(())
}
