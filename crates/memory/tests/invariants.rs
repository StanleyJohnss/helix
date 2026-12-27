use std::{fs, os::unix::fs::symlink};

use anyhow::Result;
use helix_memory::{FileSlot, Memory, collect, delete_project, delete_thread, init};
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
fn excerpt_stops_at_eof_without_inventing_a_final_line() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "p", "t", "run");
    let id = m.archive_bytes("source", b"a\r\nlast", "log", false)?;
    let excerpt = m.command(json!({"op":"read","id":id,"start":2,"end":1000}))?;
    assert_eq!(excerpt["text"], "last");
    assert_eq!(excerpt["end"], 2);
    assert!(excerpt["next"].is_null());
    assert!(m.command(json!({"op":"read","id":id,"start":3})).is_err());
    Ok(())
}

#[test]
fn recall_preserves_exact_utf8_across_chunks_and_verifies_the_whole_source() -> Result<()> {
    let (dir, db) = setup()?;
    let memory = Memory::new(&db, dir.path(), "project", "thread", "run");
    let needle = "🧭[x]";
    // Split the second match inside its first character, in a single long line.
    let prefix = format!("{needle}{}", "x".repeat(65_534 - needle.len()));
    let original = format!("{prefix}{needle}αβγδ{}", "y".repeat(65_536));
    let id = memory.archive_bytes("log", original.as_bytes(), "log", false)?;
    let args = json!({"op":"recall","id":id,"query":needle,"offset":1,"limit":12});
    let excerpt = memory.command(args.clone())?;
    assert_eq!(excerpt["source"]["id"], id);
    assert_eq!(excerpt["offset"], prefix.len() - 2);
    assert_eq!(excerpt["match_offset"], prefix.len());
    assert_eq!(excerpt["text"], format!("xx{needle}α"));
    let next = memory.command(json!({
        "op":"recall","source_id":id,"offset":excerpt["next"],"limit":6
    }))?;
    assert_eq!(next["text"], "βγδ");

    let path = dir.path().join("evidence").join(&id);
    fs::write(path, format!("{}!", &original[..original.len() - 1]))?;
    assert!(memory.command(args).is_err());
    Ok(())
}

#[test]
fn detached_command_checks_cancellation_during_the_read() -> Result<()> {
    let (dir, db) = setup()?;
    let memory = Memory::new(&db, dir.path(), "project", "thread", "run");
    let command = "line π\n".repeat(256 * 1024);
    let source = memory.archive_bytes("command", command.as_bytes(), "command", false)?;
    let plan = memory.prepare_command(&source)?;
    let read = std::thread::spawn(move || plan.execute(|| false))
        .join()
        .unwrap()?;
    assert!(read.finish(&memory)?["text"] == command);

    let polls = std::cell::Cell::new(0);
    let interrupted = memory.prepare_command(&source)?.execute(|| {
        polls.set(polls.get() + 1);
        polls.get() >= 4
    });
    assert_eq!(interrupted.err().unwrap().to_string(), "Cancelled");
    Ok(())
}

#[test]
fn null_optional_fields_preserve_the_current_selection() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "p", "t", "run");
    let id = m.user("goal", "Check the result.")?;
    m.command(json!({"op":"edit","note":"Hypothesis","evidence":[{"id":id}]}))?;
    m.command(
        json!({"op":"edit","base":null,"hide":null,"show":null,"note":null,"evidence":null}),
    )?;
    m.command(json!({"op":"compact","keep":null}))?;
    let state = m.command(json!({"op":"index"}))?;
    assert_eq!(state["note"], "Hypothesis");
    assert_eq!(state["evidence"][0]["id"], id);
    let log = m.command(json!({"op":"history","revision":null}))?;
    assert_eq!(log["revisions"].as_array().unwrap().len(), 3);
    assert!(m.command(json!({"op":"restore","revision":null})).is_err());
    Ok(())
}

#[test]
fn archived_replay_backfill_preserves_unrecognized_items() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "project", "chat", "run");
    let owner = m.user("goal", "Keep the original.")?;
    // An older store may have no projection for this item.
    db.execute("DELETE FROM memory_views WHERE owner=?", [&owner])?;
    db.execute(
        "UPDATE memory_blocks SET items=json_array('Keep the original.') WHERE id=?",
        [owner],
    )?;
    init(&db)?;
    assert_eq!(m.input()?, vec![json!("Keep the original.")]);
    Ok(())
}

#[test]
fn archived_replay_rejects_a_stale_slot_without_losing_the_original() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "project", "chat", "run");
    let call = |id| json!({"type":"function_call","name":"workspace","call_id":id});
    let result =
        |id| json!({"type":"function_call_output","call_id":id,"output":"Line\n".repeat(200)});
    let owner = m.exchange("step", &[call("a"), call("b")], &[result("a"), result("b")])?;
    let before = m.input()?;
    let plan = m.command(json!({"op":"plan"}))?;
    let id = plan["outputs"][0]["id"].as_str().unwrap();
    m.command(json!({"op":"edit","hide":[id]}))?;
    db.execute(
        "UPDATE memory_views SET slots=json_set(slots,?,99) WHERE owner=?",
        [format!(r#"$."{id}".position"#), owner],
    )?;
    assert!(m.input().is_err());
    assert_eq!(m.input_at_revision(0)?, before);
    Ok(())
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
fn project_conversations_are_searchable_without_replaying_or_editing_other_chats() -> Result<()> {
    let (dir, db) = setup()?;
    let first = Memory::new(&db, dir.path(), "project", "first", "lead");
    let other = Memory::new(&db, dir.path(), "project", "other", "review");
    let foreign = Memory::new(&db, dir.path(), "elsewhere", "other", "review");
    let prompt = first.user("goal", "Check item 942.")?;
    let reply = first.exchange(
        "reply",
        &[json!({"role":"assistant","content":"Item 942 costs $8."})],
        &[],
    )?;
    first.command(json!({"op":"edit","note":"Private note.","hide":[reply]}))?;
    let pattern = json!({"op":"search","query":"(?i)item [0-9]+","regex":true});
    let hits = other.command(pattern.clone())?;
    assert_eq!(hits["matches"][0]["id"], reply);
    assert_eq!(hits["matches"][1]["id"], prompt);
    assert_eq!(hits["matches"][1]["thread"], "first");
    assert!(other.input()?.is_empty());
    assert!(other.command(json!({"op":"edit","hide":[reply]})).is_err());
    assert_eq!(other.command(json!({"op":"index"}))?["note"], "");
    assert_eq!(foreign.command(pattern.clone())?["matches"], json!([]));
    let pending = other.prepare_read(&pattern)?.execute(|| false)?;
    helix_memory::reassign_thread(&db, "project", "elsewhere", "first")?;
    init(&db)?;
    assert!(pending.finish(&other).is_err());
    assert_eq!(foreign.command(pattern)?["matches"], json!([]));
    Ok(())
}

#[test]
fn literal_search_finds_a_match_split_across_verification_chunks() -> Result<()> {
    let (dir, db) = setup()?;
    let chat = Memory::new(&db, dir.path(), "project", "thread", "run");
    let log = format!("{}\nneedle", "x".repeat(65_533));
    let id = chat.archive_bytes("log", log.as_bytes(), "build", false)?;
    chat.user("other", "NEEDLE")?;
    let result = chat.command(json!({"op":"search","query":"needle"}))?;
    assert_eq!(result["matches"].as_array().unwrap().len(), 1);
    assert_eq!(result["matches"][0]["id"], id);
    assert_eq!(result["matches"][0]["line"], 2);
    Ok(())
}

#[test]
fn regex_is_opt_in_and_invalid_patterns_report_an_error() -> Result<()> {
    let (dir, db) = setup()?;
    let chat = Memory::new(&db, dir.path(), "chat:a", "a", "task");
    chat.user("goal", "Version 2.03")?;
    let mut search = json!({"op":"search","query":"^Version [0-9]+[.][0-9]+$","regex":null});
    assert_eq!(chat.command(search.clone())?["matches"], json!([]));
    search["regex"] = json!(true);
    assert_eq!(chat.command(search.clone())?["matches"][0]["line"], 1);
    search["query"] = json!("[");
    assert!(chat.command(search).is_err());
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
    db.execute_batch("BEGIN")?;
    delete_thread(&db, dir.path(), "a", "thread")?;
    db.execute_batch("ROLLBACK")?;
    assert!(peer.command(json!({"op":"read","id":shared})).is_ok());
    let pending = peer
        .prepare_read(&json!({"op":"search","query":"Second line"}))?
        .execute(|| false)?;
    db.execute_batch("BEGIN")?;
    delete_thread(&db, dir.path(), "a", "thread")?;
    db.execute_batch("COMMIT")?;
    assert!(pending.finish(&peer).is_err());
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
fn a_parent_can_reopen_descendant_files_without_replaying_child_context() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (dir, db) = setup()?;
    let history = |thread, run| Memory::new(&db, dir.path(), "chat:standalone", thread, run);
    let child = history("agent", "agent");
    let nested = history("nested", "nested");
    let private = child.user("goal", "Internal instructions")?;
    child.command(json!({"op":"edit","note":"Child note"}))?;
    let log = child.archive_bytes("stderr", b"Parser issue\n", "MCP stderr", false)?;
    let gif = "R0lGODlhAQABAIAAAP///wAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==";
    let picture = nested.archive_bytes("screen", &STANDARD.decode(gif)?, "Screen capture", true)?;
    let parent =
        history("standalone", "lead").with_descendants(vec!["agent".into(), "nested".into()]);
    assert_eq!(
        parent.command(json!({"op":"read","id":log}))?["text"],
        "Parser issue\n"
    );
    let image = parent.command(json!({"op":"image","source_id":picture}))?;
    assert_eq!(image["mime_type"], "image/gif");
    assert_eq!(image["image_base64"], gif);
    assert_eq!(
        parent
            .prepare_source(&picture, 1)?
            .execute(|| false)?
            .finish(&parent)?,
        image
    );
    assert_eq!(
        parent.command(json!({"op":"bytes","id":picture}))?["base64"],
        gif
    );
    assert_eq!(
        parent.command(json!({"op":"search","query":"Parser"}))?["matches"][0]["id"],
        log
    );
    assert_eq!(
        parent.command(json!({"op":"index"}))?["blocks"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(parent.stats()?["blocks"], 2);
    assert!(parent.command(json!({"op":"read","id":private})).is_err());
    assert!(parent.input()?.is_empty());
    parent.command(json!({"op":"edit","evidence":[{"id":log}]}))?;
    assert!(
        parent.input()?[0]["content"]
            .as_str()
            .unwrap()
            .contains("Parser issue")
    );

    let peer = history("sibling", "sibling");
    assert!(
        peer.command(json!({"op":"bytes","id":log,"descendants":["agent"]}))
            .is_err()
    );
    let other = Memory::new(&db, dir.path(), "other", "standalone", "lead")
        .with_descendants(vec!["agent".into()]);
    assert!(other.command(json!({"op":"read","id":log})).is_err());
    let pending = parent.prepare_source(&picture, 1)?.execute(|| false)?;
    assert!(pending.finish(&history("standalone", "lead")).is_err());
    Ok(())
}

#[test]
fn detached_selection_rechecks_revision_and_access() -> Result<()> {
    let (dir, db) = setup()?;
    let history = || Memory::new(&db, dir.path(), "p", "chat", "run");
    let parent = || history().with_descendants(vec!["agent".into()]);
    let child = Memory::new(&db, dir.path(), "p", "agent", "agent");
    let id = child.archive_bytes("log", b"first\nsecond", "log", false)?;
    let edit = |line| json!({"op":"edit","evidence":[{"id":id,"start":line,"end":line}]});
    parent().command(edit(1))?;
    let reads = helix_memory::Excerpts::default();
    let defer = || -> Result<bool> { panic!("consumed mail before reading current selection") };
    assert!(parent().with_excerpts(&reads).input_after(defer)?.is_none());
    let reads = reads.read(|| false)?;
    parent().command(edit(2))?;
    assert!(parent().with_excerpts(&reads).input_after(defer)?.is_none());
    let reads = reads.read(|| false)?;
    assert_eq!(parent().with_excerpts(&reads).input()?, parent().input()?);

    let reads = helix_memory::Excerpts::default();
    assert!(parent().with_excerpts(&reads).command(edit(1)).is_err());
    assert!(reads.pending());
    let reads = reads.read(|| false)?;
    assert!(history().with_excerpts(&reads).command(edit(1)).is_err());
    assert_eq!(history().revision()?, 2);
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
fn transcript_and_upload_keep_code_across_stream_boundaries() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "alpha", "a", "run");
    let path = dir.path().join("worker.log");
    // The marker crosses 64 KiB. It is a string in a parser, not a PEM file.
    let code = "marker='-----BEGIN PRIVATE KEY-----'\r\ntoken=lexer.next()\npassword: String\nsecret=input.trim()\nreturn π";
    let log = format!("{}\n{code}", "x".repeat(65514));
    fs::write(&path, &log)?;
    let linked = dir.path().join("linked.log");
    fs::hard_link(&path, dir.path().join("alternate.log"))?;
    symlink(&path, &linked)?;
    let transcript = m.archive_file("log", &linked, "transcript", true)?;
    let upload = m.archive_bytes("file:0", log.as_bytes(), "example.rs", false)?;
    for id in [transcript, upload] {
        let excerpt = m.command(json!({"op":"read","id":id,"start":2}))?;
        assert_eq!(excerpt["text"], code);
        assert_eq!(excerpt["source"]["bytes"], log.len());
        assert!(m.preview(&id)?.ends_with(code));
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
fn code_in_messages_and_notes_survives_replay_verbatim() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "a", "thread", "run");
    let code = "let token = lexer.next();\nlet password: String = read_line();\n";
    let user = m.user("goal", code)?;
    let reply = json!({"role":"assistant","content":[{"type":"output_text","text":code}]});
    let source = m.exchange("reply", std::slice::from_ref(&reply), &[])?;
    m.command(json!({"op":"edit","note":code}))?;
    let input = m.input()?;
    assert_eq!(input[0]["content"], code);
    assert_eq!(input[1], reply);
    assert_eq!(m.command(json!({"op":"index"}))?["note"], code);
    assert_eq!(m.preview(&user)?, code);
    assert_eq!(m.preview(&source)?, code);
    Ok(())
}

#[test]
fn rollback_does_not_leave_an_unowned_attachment_after_recovery() -> Result<()> {
    let (dir, db) = setup()?;
    let memory = Memory::new(&db, dir.path(), "project", "chat", "run");
    let spool = dir.path().join("spool");
    fs::write(&spool, b"snapshot\n")?;
    let slot = memory.reserve_file()?;
    // Another conversation can be deleted while a transcript is copying.
    collect(&db, dir.path())?;
    let staged = slot.copy(&spool)?;
    collect(&db, dir.path())?;
    assert_eq!(staged.preview()?, "snapshot\n");
    db.execute_batch("BEGIN")?;
    let id = staged.finish(&memory, "attach", "demo.txt", false)?;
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
    let plan = m.command(json!({"op":"plan","hide":[job]}))?;
    let jobs = m.command(json!({"op":"plan"}))?;
    assert_eq!(jobs["outputs"][0]["source_id"], source);
    assert_eq!(jobs["outputs"][0]["id"], job);
    assert_eq!(jobs["outputs"][0]["call_id"], "job-a");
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
    let saved = full_size - m.stats()?["history_bytes"].as_u64().unwrap();
    assert_eq!(plan["preview"]["saved_bytes"], saved);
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
    let goal = format!("Attachment old.txt (source {document}):\nKeep my original instructions.");
    let item = json!({"role":"user","content":[
        {"type":"input_text","text":goal},
        {"type":"input_text","text":format!("Image {name}, source {picture}")},
        {"type":"input_image","image_url":format!("data:image/png;base64,{image}")},
        {"type":"input_text","text":format!("Attachment old.txt (source {document}):\n{text}")},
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
fn native_media_keeps_private_sources_and_restores_each_part_after_restart() -> Result<()> {
    use helix_memory::media;
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "p", "chat", "run");
    let wav = b"RIFF\x24\0\0\0WAVE";
    let mp4 = b"\0\0\0\x10ftypisom\0\0\0\0";
    let audio = m.archive_bytes("upload:first:0", wav, "a.wav", true)?;
    let video = m.archive_bytes("upload:first:1", mp4, "v.mp4", true)?;
    assert!(m.prepare_video(&video).is_err());
    let item = json!({"role":"user","content":[
        {"type":"input_text","text":"Compare both recordings."},
        {"type":"input_text","text":format!("Audio a.wav, source {audio}")},
        media::part(media::mime(wav).unwrap(), wav, &audio)?,
        {"type":"input_text","text":format!("Video v.mp4, source {video}")},
        media::part(media::mime(mp4).unwrap(), mp4, &video)?
    ]});
    let user = m.user_item("first", &item)?;
    assert!(!m.preview(&user)?.contains("base64"));
    assert!(m.prepare_video(&audio).is_err());
    let child = Memory::new(&db, dir.path(), "p", "child", "child")
        .with_family(vec![], vec![("chat".into(), "run".into())]);
    assert!(child.prepare_video(&video).is_err());
    m.command(json!({"op":"compact"}))?;
    drop(db);
    let db = Connection::open(dir.path().join("service.sqlite"))?;
    init(&db)?;
    let m = Memory::new(&db, dir.path(), "p", "chat", "next");
    let compact = m.input()?;
    assert_eq!(compact[0]["content"][0], item["content"][0]);
    assert_eq!(compact[0]["content"][2]["type"], "input_text");
    assert_eq!(compact[0]["content"][4]["type"], "input_text");
    m.command(json!({"op":"edit","show":[video]}))?;
    let partial = m.input()?;
    assert_eq!(partial[0]["content"][2]["type"], "input_text");
    assert_eq!(partial[0]["content"][4]["video_id"], video);
    let path = m.prepare_video(&video)?.video_path(|| false)?;
    assert_eq!(fs::read(&path)?, mp4);
    m.command(json!({"op":"edit","show":[audio]}))?;
    assert_eq!(m.input()?, vec![item]);
    fs::write(path, b"changed")?;
    assert!(m.prepare_video(&video)?.video_path(|| false).is_err());
    Ok(())
}

#[test]
fn video_results_match_their_calls_and_stay_out_of_shared_text() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "p", "chat", "run");
    let source = m.archive_bytes("upload:first:0", b"video snapshot", "v.mp4", true)?;
    let user = json!({"role":"user","content":[
        {"type":"input_text","text":"Locate the event."},
        {"type":"input_text","text":format!("Video v.mp4, source {source}")},
        {"type":"input_video_reference","execution":"client","video_id":source}
    ]});
    m.user_item("first", &user)?;
    let calls = [
        json!({"type":"video_metadata_call","execution":"client","call_id":"meta","video_id":source}),
        json!({"type":"video_read_call","execution":"client","call_id":"clip","video_id":source,"compression":0.05}),
        json!({"type":"function_call","name":"memory","call_id":"other","arguments":"{}"}),
    ];
    let results = [
        json!({"type":"video_metadata_call_output","execution":"client","call_id":"meta","output":{"duration_seconds":2}}),
        json!({"type":"video_read_call_output","execution":"client","call_id":"clip","output":{
            "frames":[{"timestamp_seconds":0,"image_url":"data:image/jpeg;base64,AA=="}],
            "audio":{"start_seconds":0,"audio_url":"data:audio/wav;base64,AA=="}
        }}),
        json!({"type":"function_call_output","call_id":"other","output":"OK"}),
    ];
    let mut wrong = results.clone();
    wrong[1]["type"] = json!("video_metadata_call_output");
    assert!(m.exchange("step", &calls, &wrong).is_err());
    let exchange = m.exchange("step", &calls, &results)?;
    let peer = Memory::new(&db, dir.path(), "p", "peer", "other");
    let text = peer.preview(&exchange)?;
    assert!(text.contains("video_read_call") && !text.contains("base64"));
    m.command(json!({"op":"edit","hide":[source]}))?;
    assert_eq!(&m.input()?[1..], &[calls[2].clone(), results[2].clone()]);
    m.command(json!({"op":"edit","show":[source]}))?;
    assert_eq!(&m.input()?[1..], [calls, results].concat());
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
    // Simulate an upload saved by a version that used the former attachment label.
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
    let detached = Memory::new(&db, dir.path(), "chat:chat", "chat", "second");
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

#[test]
fn notes_by_hand_keep_a_newer_selection_but_never_replace_newer_notes() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "p", "t", "run");
    let id = m.exchange(
        "turn",
        &[json!({"role":"assistant","content":"Earlier reply"})],
        &[],
    )?;
    m.command(json!({"op":"edit","note":"first"}))?;
    m.command(json!({"op":"edit","hide":[id]}))?;
    // Version 2 only hid a turn, so notes written from version 1 still apply.
    assert_eq!(m.write_note("first", "mine")?["revision"], 3);
    let kept = m.command(json!({"op":"history","revision":3}))?;
    assert_eq!(kept["state"]["hidden"], json!([id]));
    assert_eq!(m.write_note("first", "mine")?["changed"], false);

    m.command(json!({"op":"edit","note":"model"}))?;
    let refused = m.write_note("mine", "mine again")?;
    assert_eq!(refused, json!({"conflict":"model","revision":4}));
    assert_eq!(m.note(4)?.0, "model");
    assert!(m.undo_note(4).is_err());
    assert!(m.write_note("model", &"x".repeat(64 * 1024 + 1)).is_err());
    Ok(())
}

#[test]
fn a_streamed_copy_that_fails_or_never_commits_leaves_no_file() -> Result<()> {
    struct Full(usize);
    impl std::io::Read for Full {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if self.0 == 0 {
                return Err(std::io::ErrorKind::StorageFull.into());
            }
            self.0 -= 1;
            buffer.fill(1);
            Ok(buffer.len())
        }
    }
    let (dir, db) = setup()?;
    let files = |name: &str| -> Result<usize> {
        let folders = fs::read_dir(dir.path())?.filter_map(|entry| entry.ok());
        let folder = folders
            .map(|entry| entry.path())
            .find(|path| path.to_string_lossy().contains(name));
        Ok(folder.map_or(Ok(0), |path| {
            std::io::Result::Ok(fs::read_dir(path)?.count())
        })?)
    };
    let slot = || FileSlot::unowned(&db, dir.path());
    assert!(slot()?.stream(Full(3), &|| false).is_err());
    assert!(slot()?.stream(&b"body"[..], &|| true).is_err());
    assert_eq!((files("evidence")?, files(".staging")?), (0, 0));

    // A transaction that rolls back after holding a copy is settled by recovery.
    let copy = slot()?.stream(&b"body"[..], &|| false)?;
    db.execute_batch("BEGIN")?;
    copy.hold(&db)?;
    db.execute_batch("ROLLBACK")?;
    collect(&db, dir.path())?;
    assert_eq!((files("evidence")?, files(".staging")?), (0, 0));

    // A committed hold survives recovery and stays unreadable until adopted.
    let copy = slot()?.stream(&b"body"[..], &|| false)?;
    db.execute_batch("BEGIN")?;
    let held = copy.hold(&db)?;
    db.execute_batch("COMMIT")?;
    collect(&db, dir.path())?;
    assert_eq!(held.read(dir.path(), u64::MAX)?, b"body");
    let memory = Memory::new(&db, dir.path(), "p", "t", "run");
    assert!(memory.command(json!({"op":"read","id":held.id})).is_err());
    assert_eq!(memory.adopt(&held, "upload", "note.txt")?, held.id);
    assert_eq!(memory.adopt(&held, "upload", "note.txt")?, held.id);
    collect(&db, dir.path())?;
    let read = memory.command(json!({"op":"read","id":held.id}))?;
    assert_eq!(read["text"], "body");
    Ok(())
}

#[test]
fn appended_notes_keep_their_prefix_and_survive_hidden_boundaries() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "p", "t", "run");
    m.user("goal", "Keep the units.")?;
    m.command(json!({"op":"edit","note":"α = 10 µs"}))?;
    let start = m.input()?;
    let id = m.exchange(
        "step",
        &[json!({"type":"function_call","name":"workspace","call_id":"c","arguments":"{}"})],
        &[json!({"type":"function_call_output","call_id":"c","output":"ok"})],
    )?;
    let files = m.checkout()?;
    fs::write(files.path().join("memory.md"), "α = 10 µs\nβ = 5 ms")?;
    m.apply(&files)?;
    m.user("correct", "Check both again.")?;
    let visible = m.input()?;
    assert_eq!(visible[..2], start);
    assert_eq!(visible[2]["call_id"], "c");
    assert_eq!(visible[3]["call_id"], "c");
    assert!(visible[4]["content"].as_str().unwrap().contains("β = 5 ms"));
    assert_eq!(json!(visible).to_string().matches('α').count(), 1);
    m.command(json!({"op":"edit","hide":[id]}))?;
    let hidden = m.input()?;
    assert_eq!(hidden[..2], start);
    assert_eq!(hidden[2..], visible[4..]);
    m.command(json!({"op":"edit","show":[id]}))?;
    assert_eq!(m.input()?, visible);
    m.write_note("α = 10 µs\nβ = 5 ms", "Corrected both")?;
    assert!(!json!(m.input()?).to_string().contains('α'));
    m.undo_note(5)?;
    assert_eq!(m.input()?, visible);
    Ok(())
}

#[test]
fn interrupted_message_sync_recovers_only_committed_pending_copies() -> Result<()> {
    let (dir, db) = setup()?;
    db.execute_batch("BEGIN")?;
    let memory = Memory::new(&db, dir.path(), "project", "thread", "run").defer_record_sync();
    let source = memory.user("first", "Original text")?;
    db.execute_batch("COMMIT")?;
    let path = dir.path().join("evidence").join(&source);
    assert!(!path.exists());
    assert_eq!(memory.preview(&source)?, "Original text");
    let result = memory.command(json!({"op":"search","query":"Original"}))?;
    assert_eq!(result["matches"][0]["id"], source);
    assert!(!path.exists());
    db.execute_batch("BEGIN")?;
    memory.signal("discarded", &json!({"value":"discarded"}))?;
    db.execute_batch("ROLLBACK")?;
    fs::write(&path, "Orig")?;
    drop(db);
    let db = Connection::open(dir.path().join("service.sqlite"))?;
    helix_memory::RecordSync::recover(&db, dir.path())?;
    assert_eq!(fs::read_to_string(&path)?, "Original text");
    assert!(!helix_memory::RecordSync::pending(&db)?);
    fs::remove_file(&path)?;
    helix_memory::RecordSync::recover(&db, dir.path())?;
    assert!(!path.exists());
    Ok(())
}

#[test]
fn old_revisions_and_incomplete_anchors_replay_one_complete_note() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "p", "t", "run");
    m.user("start", "Check the units.")?;
    m.write_note("", "µs")?;
    db.execute("ALTER TABLE memory_revisions DROP COLUMN note_anchors", [])?;
    init(&db)?;
    m.user("next", "Check the second file.")?;
    assert_eq!(m.input()?, m.input_with_anchors(false)?);
    assert_eq!(m.input_at_revision(0)?.len(), 2);
    m.write_note("µs", "µs and ms")?;
    m.user("later", "Show both.")?;
    let previous = m.input_at_revision(1)?;
    assert_eq!(previous.len(), 4);
    assert!(previous[3]["content"].as_str().unwrap().contains("µs"));
    assert_eq!(m.input()?[3]["content"], "Show both.");
    // A boundary may be in the other chat after a rewind.
    db.execute(
        "UPDATE memory_blocks SET thread='split' WHERE event_key='next'",
        [],
    )?;
    let fallback = m.input()?;
    assert_eq!(fallback, m.input_with_anchors(false)?);
    assert_eq!(json!(fallback).to_string().matches("µs and ms").count(), 1);
    Ok(())
}

#[test]
fn broken_pending_copy_does_not_block_recovery_of_other_records() -> Result<()> {
    let (dir, db) = setup()?;
    db.execute_batch("BEGIN")?;
    let memory = Memory::new(&db, dir.path(), "project", "thread", "run").defer_record_sync();
    memory.user("first", "First")?;
    memory.user("second", "Second")?;
    db.execute_batch("COMMIT")?;
    let first: String = db.query_row("SELECT id FROM memory_pending_sync", [], |r| r.get(0))?;
    let broken = dir.path().join("evidence").join(&first);
    fs::create_dir_all(&broken)?;
    assert!(helix_memory::RecordSync::recover(&db, dir.path()).is_err());
    let pending: Vec<String> = db
        .prepare("SELECT id FROM memory_pending_sync")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    assert_eq!(pending, [first]);
    Ok(())
}
