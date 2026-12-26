use anyhow::Result;
use helix_memory::{Memory, init};
use rusqlite::Connection;
use serde_json::json;

#[test]
fn masking_screen_pixels_keeps_the_receipt_and_restores_every_image() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.sqlite3");
    let db = Connection::open(&path)?;
    init(&db)?;
    let m = Memory::new(&db, dir.path(), "project", "thread", "task");
    let png = include_bytes!("../../../docs/images/helix-icon.png");
    let image = json!({"type":"input_image","image_url":format!("data:image/png;base64,{}", STANDARD.encode(png))});
    let frame = |key| m.archive_bytes(key, png, "Screen capture", true);
    let first = frame("screen")?;
    let second = frame("code-1")?;
    let third = frame("code-2")?;
    let code = m.archive_bytes("code", b"done", "code", false)?;
    let receipt = json!({"ok":true,"clicked":true,"source_id":first,"mime_type":"image/png",
                         "scale_x":2,"rect":{"x":23,"y":17,"width":128,"height":128}});
    let output = json!({"ok":true,"exit_code":0,"source_id":code,"preview":"done",
                        "frames":[{"source_id":second,"mime_type":"image/png"},
                                  {"source_id":third,"mime_type":"image/png"}]});
    let owner = m.exchange(
        "step",
        &[
            json!({"type":"function_call","name":"screen","call_id":"a","arguments":"{}"}),
            json!({"type":"function_call","name":"workspace","call_id":"b","arguments":"{}"}),
        ],
        &[
            json!({"type":"function_call_output","call_id":"a","output":[
            {"type":"input_text","text":receipt.to_string()}, image]}),
            json!({"type":"function_call_output","call_id":"b","output":[
            {"type":"input_text","text":output.to_string()}, image, image]}),
        ],
    )?;
    let original = m.input()?;
    let plan = m.command(json!({"op":"plan"}))?;
    let entries = plan["outputs"].as_array().unwrap();
    assert_eq!(
        entries.len(),
        2,
        "Both successful calls have archived screenshots"
    );
    let a = entries.iter().find(|x| x["call_id"] == "a").unwrap();
    let b = entries.iter().find(|x| x["call_id"] == "b").unwrap();
    assert_eq!(a["image_source_ids"], json!([first]));
    assert_eq!(b["image_source_ids"], json!([second, third]));
    let hidden = json!([a["id"], b["id"]]);
    let estimate = m.command(json!({"op":"plan","hide":[b["id"]]}))?;
    assert_eq!(estimate["preview"]["estimated_saved_tokens"], 2000);
    assert_eq!(
        m.input()?,
        original,
        "Planning must leave every image visible"
    );
    m.command(json!({"op":"edit","hide":[a["id"]]}))?;
    let one = m.input()?;
    assert_eq!(one[3], original[3]);
    assert_eq!(one[2]["call_id"], "a");
    let masked: serde_json::Value = serde_json::from_str(one[2]["output"].as_str().unwrap())?;
    for (k, v) in receipt.as_object().unwrap() {
        assert_eq!(masked[k], *v);
    }
    m.command(json!({"op":"edit","hide":hidden}))?;
    drop(db);
    let db = Connection::open(path)?;
    init(&db)?;
    let m = Memory::new(&db, dir.path(), "project", "thread", "followup");
    let compact = m.input()?;
    assert!(!serde_json::to_string(&compact)?.contains("base64"));
    let saved = serde_json::to_vec(&original)?.len() - serde_json::to_vec(&compact)?.len();
    assert_eq!(plan["preview"]["saved_bytes"], saved);
    let projection: i64 = db.query_row(
        "SELECT coalesce(length(compact),0)+length(slots) FROM memory_views WHERE owner=?",
        [owner],
        |row| row.get(0),
    )?;
    assert!(projection < png.len() as i64);
    assert_eq!(
        m.command(json!({"op":"image","id":second}))?["image_base64"],
        STANDARD.encode(png)
    );
    m.command(json!({"op":"undo"}))?;
    assert_eq!(m.input()?, one);
    m.command(json!({"op":"edit","show":[a["id"]]}))?;
    assert_eq!(m.input()?, original);
    m.command(json!({"op":"restore","revision":2}))?;
    assert_eq!(m.input()?, compact);
    m.command(json!({"op":"restore","revision":0}))?;
    assert_eq!(m.input()?, original);
    Ok(())
}

#[test]
fn keeping_recent_screen_groups_hides_only_visible_images_from_this_run_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Connection::open_in_memory()?;
    init(&db)?;
    let run = |id| Memory::new(&db, dir.path(), "project", "thread", id);
    let m = run("current");
    let image = json!({"type":"input_image","image_url":"data:image/png;base64,AA=="});
    let frame = json!({"ok":true,"source_id":"frame","mime_type":"image/png","scale_x":2});
    let single = |m: &Memory, id: &str| {
        m.exchange(
            id,
            &[json!({"type":"function_call","name":"screen","call_id":id})],
            &[json!({"type":"function_call_output","call_id":id,"output":[
                {"type":"input_text","text":frame.to_string()},image]})],
        )
    };
    single(&run("prior"), "earlier")?;
    // Exceed the 16-row plan page and put two groups in the same exchange.
    for i in 0..16 {
        single(&m, &format!("step{i}"))?;
    }
    let code = json!({"ok":true,"preview":"Saved","exit_code":0,"frames":[frame,frame]});
    let pair = json!([{"type":"input_text","text":code.to_string()},image,image]);
    let text = json!("text".repeat(100));
    let calls =
        ["a", "b", "c"].map(|id| json!({"type":"function_call","name":"workspace","call_id":id}));
    let results = [("a", &pair), ("b", &text), ("c", &pair)]
        .map(|(id, output)| json!({"type":"function_call_output","call_id":id,"output":output}));
    m.exchange("mixed", &calls, &results)?;
    let hidden_owner = single(&m, "hidden-turn")?;
    single(&m, "hidden-output")?;
    let hidden_id = m.command(json!({"op":"plan"}))?["outputs"][0]["id"].clone();
    let log = m.archive_bytes("log", b"Evidence", "code", false)?;
    m.command(json!({"op":"edit","hide":[hidden_owner,hidden_id],"note":"Keep this","evidence":[{"id":log}]}))?;
    let before = m.input()?;
    let edit = json!({"op":"edit","base":1,"keep_screen_groups":1});
    for key in ["hide", "show", "note", "evidence"] {
        let mut invalid = edit.clone();
        invalid[key] = if key == "note" { json!("") } else { json!([]) };
        assert!(m.command(invalid).is_err());
    }
    for n in [json!(-1), json!(1.5), json!(false)] {
        assert!(
            m.command(json!({"op":"edit","keep_screen_groups":n}))
                .is_err()
        );
    }
    let changed = m.command(edit.clone())?;
    assert_eq!(changed["hidden_screen_groups"], 17);
    assert_eq!(changed["hidden_screen_images"], 18);
    assert!(m.command(edit).is_err(), "Stale revision must be refused");
    let after = m.input()?;
    let output = |id: &str| {
        &after
            .iter()
            .find(|v| v["call_id"] == id && v["type"] == "function_call_output")
            .unwrap()["output"]
    };
    assert_eq!(output("earlier"), &before[1]["output"]);
    assert_eq!(output("b"), &text);
    assert_eq!(output("c"), &pair);
    let mut masked: serde_json::Value = serde_json::from_str(output("a").as_str().unwrap())?;
    masked.as_object_mut().unwrap().remove("images_omitted");
    assert_eq!(masked, code);
    // Anchored notes stay at the edit boundary. Selected sources follow separately.
    let note = &after[after.len() - 2];
    assert_eq!(note, &before[before.len() - 2]);
    assert!(note["content"].as_str().unwrap().contains("Keep this"));
    assert!(
        after.last().unwrap()["content"]
            .as_str()
            .unwrap()
            .contains("Evidence")
    );
    let noop = m.command(json!({"op":"edit","keep_screen_groups":1}))?;
    assert_eq!(noop["changed"], false);
    m.command(json!({"op":"undo"}))?;
    assert_eq!(&m.input()?[..before.len() - 1], &before[..before.len() - 1]);
    let all = m.command(json!({"op":"edit","keep_screen_groups":0}))?;
    assert_eq!(all["hidden_screen_images"], 20);
    single(&m, "later")?;
    assert!(
        m.input()?
            .iter()
            .any(|v| v["call_id"] == "later" && v["output"].is_array())
    );
    Ok(())
}

#[test]
fn masking_one_result_in_an_old_exchange_preserves_its_siblings_and_original() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("service.sqlite");
    let db = Connection::open(&path)?;
    init(&db)?;
    let m = Memory::new(&db, dir.path(), "project", "thread", "task");
    m.user("goal", "Only inspect the worktree.")?;
    let log = "first line\n".repeat(200);
    let source = m.archive_bytes("original", log.as_bytes(), "bash", false)?;
    let calls = [
        json!({"type":"reasoning","encrypted_content":"opaque"}),
        json!({"type":"function_call","name":"workspace","call_id":"a","arguments":"{}"}),
        json!({"type":"function_call","name":"workspace","call_id":"b","arguments":"{}"}),
        json!({"type":"function_call","name":"ask","call_id":"c","arguments":"{}"}),
    ];
    let results = [
        json!({"type":"function_call_output","call_id":"b","output":"other data".repeat(100)}),
        json!({"type":"function_call_output","call_id":"a","output":json!({"ok":true,"exit_code":0,"preview":log,"source_id":source,"hook":"lint warning"}).to_string()}),
        json!({"type":"function_call_output","call_id":"c","output":"pending".repeat(50)}),
    ];
    let exchange = m.exchange("step", &calls, &results)?;
    let original = m.input()?;
    // A database created before per-result selection has no exchange projections.
    db.execute("DELETE FROM memory_views WHERE owner=?", [&exchange])?;
    init(&db)?;
    let plan = m.command(json!({"op":"plan"}))?;
    let outputs = plan["outputs"].as_array().unwrap();
    assert_eq!(outputs.len(), 2);
    let id = &outputs.iter().find(|o| o["source_id"] == source).unwrap()["id"];
    let peer = Memory::new(&db, dir.path(), "project", "peer", "another");
    assert!(peer.command(json!({"op":"edit","hide":[id]})).is_err());
    let preview = m.command(json!({"op":"plan","hide":[id],"steps":3}))?;
    assert_eq!(m.input()?, original);
    m.command(json!({"op":"edit","base":0,"hide":[id]}))?;
    drop(db);
    let db = Connection::open(path)?;
    init(&db)?;
    let m = Memory::new(&db, dir.path(), "project", "thread", "followup");
    let masked = m.input()?;
    assert_eq!(&masked[..6], &original[..6]);
    assert_eq!(masked[6]["call_id"], "a");
    assert_eq!(masked[6]["type"], "function_call_output");
    assert!(
        masked[6]["output"]
            .as_str()
            .unwrap()
            .contains(source.as_str())
    );
    assert!(!masked[6]["output"].as_str().unwrap().contains("first line"));
    let hook = |items: &[serde_json::Value]| json!(items).to_string().contains("lint warning");
    assert!(hook(&original) && !hook(&masked));
    assert_eq!(masked[7], original[7]);
    let saved = serde_json::to_vec(&original)?.len() - serde_json::to_vec(&masked)?.len();
    assert_eq!(preview["preview"]["saved_bytes"], saved);
    let stats = m.stats()?;
    assert_eq!(
        stats["history_bytes_before_edits"].as_u64().unwrap()
            - stats["history_bytes"].as_u64().unwrap(),
        saved as u64
    );
    assert_eq!(
        m.command(json!({"op":"read","id":source,"end":1}))?["text"],
        "first line\n"
    );
    m.command(json!({"op":"edit","base":1,"show":[id]}))?;
    assert_eq!(m.input()?, original);
    m.command(json!({"op":"compact","keep":[exchange]}))?;
    assert_eq!(m.input()?, original);
    // A stale output handle cannot bring back unrelated results or claim
    // success while its entire exchange is still out of the input.
    m.command(json!({"op":"compact"}))?;
    assert!(m.command(json!({"op":"edit","show":[id]})).is_err());
    m.command(json!({"op":"edit","show":[exchange,id]}))?;
    assert_eq!(m.input()?, original);
    Ok(())
}

#[test]
fn masking_text_beside_an_image_keeps_one_original_and_replays_the_image() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Connection::open_in_memory()?;
    init(&db)?;
    let m = Memory::new(&db, dir.path(), "project", "thread", "task");
    let image = json!({"type":"function_call_output","call_id":"screenshot",
        "output":[{"type":"input_image","image_url":format!("data:image/png;base64,{}", "a".repeat(300_000))}]});
    let owner = m.exchange("mixed", &[
        json!({"type":"function_call","name":"screen","call_id":"screenshot","arguments":"{}"}),
        json!({"type":"function_call","name":"workspace","call_id":"log","arguments":"{}"}),
    ], &[
        image.clone(),
        json!({"type":"function_call_output","call_id":"log","output":"visible line".repeat(200)}),
    ])?;
    let bytes: i64 = db.query_row(
        "SELECT coalesce(length(compact),0)+length(slots) FROM memory_views WHERE owner=?",
        [owner],
        |row| row.get(0),
    )?;
    assert!(bytes < 300_000, "A text mask duplicated the screenshot");
    let plan = m.command(json!({"op":"plan"}))?;
    assert_eq!(plan["outputs"].as_array().unwrap().len(), 1);
    m.command(json!({"op":"edit","hide":[plan["outputs"][0]["id"]]}))?;
    let input = m.input()?;
    assert_eq!(input[2], image);
    assert!(
        !input[3]["output"]
            .as_str()
            .unwrap()
            .contains("visible line")
    );
    Ok(())
}

#[test]
fn cache_payback_cannot_assume_a_warm_prefix_past_the_window_reserve() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Connection::open_in_memory()?;
    init(&db)?;
    let m = Memory::new(&db, dir.path(), "project", "thread", "task");
    m.exchange(
        "step",
        &[json!({"type":"function_call","name":"workspace","call_id":"a","arguments":"{}"})],
        &[json!({"type":"function_call_output","call_id":"a","output":"archive me".repeat(400)})],
    )?;
    m.user("followup", &"Keep this.".repeat(100))?;
    let args = json!({"steps":100});
    let last = helix_memory::request_budget(Some(10_100), Some(9000), Some(8000), None, 1000);
    let plan = m.plan(&args, &last, Some(100))?;
    assert_eq!(plan["estimated_requests_to_reserve"], 1);
    assert!(plan["preview"]["break_even_requests"].as_u64().unwrap() > 1);
    assert!(plan["preview"]["pays_off_in_steps"].is_null());
    assert_eq!(plan["preview"]["pays_off_before_reserve"], false);
    let near = helix_memory::request_budget(Some(10_000), Some(9000), None, None, 1000);
    assert_eq!(
        m.plan(&args, &near, None)?["estimated_requests_to_reserve"],
        0
    );
    Ok(())
}

#[test]
fn a_background_launch_is_a_control_receipt_not_a_completed_output() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Connection::open_in_memory()?;
    init(&db)?;
    let m = Memory::new(&db, dir.path(), "project", "thread", "task");
    let receipt = json!({"job":"ae46001e-20e0-458e-9c19-d3acced67d50","status":"queued"});
    m.exchange(
        "launch",
        &[json!({"type":"function_call","name":"workspace","call_id":"a","arguments":"{}"})],
        &[json!({"type":"function_call_output","call_id":"a","output":receipt.to_string()})],
    )?;
    // The approval prompt is also an outstanding decision, not disposable output.
    let pending = json!({"job":"ae46001e-20e0-458e-9c19-d3acced67d51","status":"awaiting_approval","executed":false});
    m.exchange(
        "approval",
        &[json!({"type":"function_call","name":"workspace","call_id":"b","arguments":"{}"})],
        &[json!({"type":"function_call_output","call_id":"b","output":pending.to_string()})],
    )?;
    assert_eq!(m.command(json!({"op":"plan"}))?["outputs"], json!([]));
    Ok(())
}

#[test]
fn automatic_lookup_never_follows_a_job_pointer_into_another_chat() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Connection::open_in_memory()?;
    init(&db)?;
    let log = format!("{}\nretry_delay=17\n{}", "a".repeat(5000), "b".repeat(5000));
    let path = dir.path().join("job.log");
    std::fs::write(&path, &log)?;
    let peer = Memory::new(&db, dir.path(), "project", "peer", "other");
    let shared = peer.archive_file("output", &path, "bash", true)?;
    let chat = Memory::new(&db, dir.path(), "project", "chat", "run");
    let job = |source: &str| -> Result<_> {
        Ok(json!({"kind":"job","source":"job:finished","data":{
            "job":"finished","status":"success","source_id":source,"bytes":log.len(),
            "preview":chat.preview(source)?
        }}))
    };
    chat.signal("other", &job(&shared)?)?;
    chat.user("question", "What was retry_delay?")?;
    assert!(chat.prepare_auto_recall(&chat.input()?)?.is_none());
    let local = chat.archive_file("output", &path, "bash", true)?;
    chat.signal("local", &job(&local)?)?;
    let plan = chat.prepare_auto_recall(&chat.input()?)?.unwrap();
    let hits = plan.execute(|| false)?.finish(&chat)?;
    assert_eq!(hits[0]["source_id"], local);
    assert!(hits[0]["text"].as_str().unwrap().contains("retry_delay=17"));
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
