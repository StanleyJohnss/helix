use std::{fs, os::unix::fs::symlink};

use anyhow::Result;
use helix_memory::{Fit, Memory, Oversize, collect, init};
use rusqlite::Connection;
use serde_json::json;
use tempfile::{TempDir, tempdir};

fn setup() -> Result<(TempDir, Connection)> {
    let root = tempdir()?;
    let db = Connection::open(root.path().join("service.sqlite"))?;
    init(&db)?;
    Ok((root, db))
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
fn selected_evidence_keeps_its_position_until_edited_or_revoked() -> Result<()> {
    let (dir, db) = setup()?;
    let other = Memory::new(&db, dir.path(), "project", "other", "review");
    let source = other.user("receipt", "Confirmed total 365.")?;
    let m = Memory::new(&db, dir.path(), "project", "chat", "lead");
    m.user("goal", "Check the receipt.")?;
    m.command(json!({"op":"edit","note":"Keep the receipt.","evidence":[{"id":source}]}))?;
    let first = m.input()?;
    assert!(json!(first).to_string().contains("Confirmed total 365."));
    let call = json!({"type":"function_call","call_id":"c","name":"workspace","arguments":"{}"});
    let result = json!({"type":"function_call_output","call_id":"c","output":"Checked."});
    m.exchange(
        "step",
        std::slice::from_ref(&call),
        std::slice::from_ref(&result),
    )?;
    drop(db);

    let db = Connection::open(dir.path().join("service.sqlite"))?;
    init(&db)?;
    let memory = || Memory::new(&db, dir.path(), "project", "chat", "lead");
    let mut expected = first;
    expected.extend([call, result]);
    let reads = helix_memory::Excerpts::default();
    assert!(
        memory()
            .with_excerpts(&reads)
            .input_after(|| panic!("Early intake"))?
            .is_none()
    );
    let reads = reads.read(|| false)?;
    assert_eq!(memory().with_excerpts(&reads).input()?, expected);
    let m = memory();
    assert_eq!(m.input_at_revision(1)?, expected);

    helix_memory::reassign_thread(&db, "project", "elsewhere", "other")?;
    let input = json!(m.input()?).to_string();
    assert!(!input.contains("Confirmed total 365."));
    assert!(input.contains("unavailable") && input.contains("Keep the receipt."));
    m.command(json!({"op":"edit","evidence":[],"note":"Receipt removed."}))?;
    let corrected = m.input()?;
    m.user("next", "Continue.")?;
    assert!(m.input()?.starts_with(&corrected));
    Ok(())
}

#[test]
fn legacy_snapshot_keeps_the_upgrade_boundary_after_reopening() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "project", "chat", "lead");
    m.user("goal", "Verify the report.")?;
    m.write_note("", "Old note")?;
    m.user("detail", "Check row 3.")?;
    let old = m.input_with_anchors(false)?;
    db.execute_batch(
        "ALTER TABLE memory_revisions DROP COLUMN note_anchors;
         ALTER TABLE memory_revisions DROP COLUMN snapshot_after;",
    )?;
    init(&db)?;
    assert_eq!(m.input()?, old);
    m.user("next", "Check row 5.")?;
    init(&db)?;
    assert!(m.input()?.starts_with(&old));
    assert!(!m.input_with_anchors(false)?.starts_with(&old));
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
fn making_room_only_adds_to_what_is_hidden_and_can_be_undone() -> Result<()> {
    let (dir, db) = setup()?;
    let m = Memory::new(&db, dir.path(), "project", "thread", "task");
    let size = |items: &[serde_json::Value]| items.len() as u64 * 10;
    let try_fit = |base, size_now, limit, target| {
        let request = Oversize {
            base,
            size: size_now,
            limit,
            target,
        };
        m.fit(&request, size)
    };
    m.user("goal", "Keep this rule.")?;
    assert_eq!(try_fit(0, 10, 5, 5)?, Fit::Exhausted);
    let mut steps = Vec::new();
    for step in ["one", "two", "three", "four"] {
        let call =
            json!({"type":"function_call","name":"workspace","call_id":step,"arguments":"{}"});
        let text = format!("{step} ").repeat(200);
        let result = json!({"type":"function_call_output","call_id":step,"output":text});
        steps.push(m.exchange(step, &[call], &[result])?);
    }
    m.user("steer", "And this one.")?;
    // Astra has hidden one result of the newest step and written a note.
    let plan = m.command(json!({"op":"plan"}))?;
    let hidden = &plan["outputs"][0]["id"];
    m.command(json!({"op":"edit","hide":[hidden],"note":"Remember"}))?;
    let before = m.input()?;
    assert_eq!(before.len(), 11);

    // Two messages, a note and 50 for tools leave room for two steps.
    assert_eq!(try_fit(0, 160, 120, 120)?, Fit::Stale);
    assert_eq!(try_fit(1, 160, 70, 60)?, Fit::Protected(80));
    let found = try_fit(1, 160, 130, 120)?;
    assert_eq!(
        found,
        Fit::Compacted {
            revision: 2,
            previous: 1
        }
    );
    let after = m.input()?;
    assert_eq!(after[0], before[0]);
    // The result stays hidden in the step that stays.
    assert_eq!(after[1..6], before[5..10]);
    let note = after[6]["content"].as_str().unwrap();
    assert!(note.contains("Remember"));
    m.user("later", "New")?;
    m.command(json!({"op":"restore","revision":1}))?;
    let restored = m.input()?;
    assert_eq!(restored[..11], before);
    assert_eq!(restored[11]["content"], "New");

    // The newest step may use the limit when it is over the target.
    assert_eq!(m.revision()?, 3);
    let found = try_fit(3, 170, 110, 10)?;
    assert!(matches!(found, Fit::Compacted { .. }));
    assert!(m.input()?.contains(&before[7]));
    assert_eq!(
        try_fit(4, 110, 95, 10)?,
        Fit::Compacted {
            revision: 5,
            previous: 4
        }
    );
    assert_eq!(try_fit(5, 90, 90, 10)?, Fit::Exhausted);
    Ok(())
}

#[test]
fn a_chat_split_by_a_rewind_can_still_edit_its_memory() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Connection::open(dir.path().join("service.sqlite"))?;
    init(&db)?;
    let open = |thread, run| Memory::new(&db, dir.path(), "project", thread, run);
    let turn = |memory: &Memory, key: &str| -> Result<String> {
        let id = format!("call-{key}");
        let call = json!({"type":"function_call","name":"workspace","call_id":id,"arguments":"{}"});
        let output = json!({"type":"function_call_output","call_id":id,"output":"x".repeat(500)});
        memory.exchange(key, &[call], &[output])
    };
    let first = turn(&open("chat", "a"), "one")?;
    let later = open("chat", "b");
    let second = turn(&later, "two")?;
    later.command(json!({"op":"edit","hide":[first]}))?;
    later.command(json!({"op":"edit","hide":[second]}))?;

    // Rewind moves the later turn and its revisions, but not what they hide.
    for table in ["memory_blocks", "memory_revisions"] {
        db.execute(
            &format!("UPDATE {table} SET thread='before' WHERE run='b'"),
            [],
        )?;
    }
    let branch = open("before", "b");
    branch.command(json!({"op":"edit","note":"Go on"}))?;
    branch.command(json!({"op":"edit","show":[second]}))?;
    branch.command(json!({"op":"undo"}))?;
    branch.command(json!({"op":"restore","revision":1}))?;
    assert!(
        branch
            .command(json!({"op":"edit","hide":["other"]}))
            .is_err()
    );

    // Undoing the rewind brings the turn back to a chat that still hides both.
    branch.command(json!({"op":"edit","hide":[second]}))?;
    let state = branch.command(json!({"op":"history","revision":7}))?["state"].clone();
    let hidden = state["hidden"].as_array().unwrap();
    assert!(hidden.contains(&json!(first)) && hidden.contains(&json!(second)));
    Ok(())
}

#[test]
fn archived_images_replay_exactly_across_restart_and_selection() -> Result<()> {
    use helix_memory::{Excerpts, RecordSync, media};
    let (dir, mut db) = setup()?;
    let tx = db.transaction()?;
    let m = Memory::new(&tx, dir.path(), "project", "chat", "run").defer_record_sync();
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(512 * 1024, 77);
    let upload = m.archive_bytes("upload:question:0", &bytes, "view.png", true)?;
    let part = media::part("image/png", &bytes, &upload)?;
    let question = json!({"role":"user","content":[
        {"type":"input_text","text":"Compare."},
        {"type":"input_text","text":format!("[Screen 1] Image view.png, source {upload}")},
        part
    ]});
    m.user_item("question", &question)?;
    let capture = m.archive_bytes("screen", &bytes, "Screen capture", true)?;
    let frame = json!({"ok":true,"source_id":capture,"mime_type":"image/png"});
    let calls = [
        json!({"type":"function_call","call_id":"s","name":"screen"}),
        json!({"type":"function_call","call_id":"c","name":"workspace"}),
    ];
    let results = [
        json!({"type":"function_call_output","call_id":"s","output":[{"type":"input_text","text":frame.to_string()},part]}),
        json!({"type":"function_call_output","call_id":"c","output":[{"type":"input_text","text":json!({"ok":true,"frames":[frame,frame]}).to_string()},part,part]}),
    ];
    m.exchange("step", &calls, &results)?;
    let stored: i64 = tx.query_row("SELECT sum(length(items)) FROM memory_blocks", [], |r| {
        r.get(0)
    })?;
    assert!(stored < 4096, "Stored {stored} bytes of replay JSON");
    let expected = [vec![question], calls.to_vec(), results.to_vec()].concat();
    assert!(m.input()? == expected);
    assert!(m.stats()?["history_bytes"].as_u64().unwrap() > 2_000_000);
    tx.commit()?;
    drop(db);
    let db = Connection::open(dir.path().join("service.sqlite"))?;
    init(&db)?;
    RecordSync::recover(&db, dir.path())?;
    let m = Memory::new(&db, dir.path(), "project", "chat", "run");
    let reads = Excerpts::default();
    assert!(
        Memory::new(&db, dir.path(), "project", "chat", "next")
            .with_excerpts(&reads)
            .input_after(|| panic!("Early inbox mutation"))?
            .is_none()
    );
    let reads = reads.read(|| false)?;
    // Repeated appearances share the verified bytes loaded off the writer.
    let path = dir.path().join("evidence").join(&capture);
    fs::write(&path, vec![78; bytes.len()])?;
    assert!(
        Memory::new(&db, dir.path(), "project", "chat", "next")
            .with_excerpts(&reads)
            .input()?
            == expected
    );
    fs::write(&path, &bytes)?;
    m.command(json!({"op":"edit","keep_screen_groups":1}))?;
    let hidden = m.input()?;
    assert!(hidden[3]["output"].is_string());
    assert!(hidden[4] == results[1]);
    m.command(json!({"op":"undo"}))?;
    assert!(m.input()? == expected);
    fs::write(&path, vec![78; bytes.len()])?;
    let missing = m.input()?;
    assert!(
        missing[3]["output"][1]["text"]
            .as_str()
            .unwrap()
            .contains(&capture)
    );
    assert!(missing[0] == expected[0]);
    fs::write(&path, &bytes)?;
    assert!(m.input()? == expected);
    // Replay an older inline row in a mixed store. No file is needed for it.
    db.execute(
        "UPDATE memory_blocks SET items=? WHERE event_key='question'",
        [serde_json::to_string(&expected[..1])?],
    )?;
    m.user_item("question", &expected[0])?;
    fs::remove_file(dir.path().join("evidence").join(&upload))?;
    assert!(m.input()? == expected);
    Ok(())
}
