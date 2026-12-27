use anyhow::Result;
use helix_calendar::{
    Blocked, Found, Watched, command, current, delete_project, init, next_due, observe, reconcile,
    run_now, trouble, wake_plan, watched,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::cell::Cell;

/// 2026-12-21T08:00:00Z
const NOW: i64 = 1_797_840_000;
const DAY: i64 = 86_400;

fn database() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("PRAGMA foreign_keys = ON;")?;
    init(&db)?;
    Ok(db)
}

fn mail(limit: u32) -> Value {
    json!({
        "project":"field", "account":"one", "title":"Invoices", "prompt":"File new invoices.",
        "zone":"UTC", "gmail":"test@example.invalid", "wake":true,
        "trigger":{"type":"mail","query":" from:billing ","daily_limit":limit}
    })
}

fn only(db: &Connection) -> Result<Watched> {
    let mut list = watched(db)?;
    assert_eq!(list.len(), 1);
    Ok(list.remove(0))
}

fn found(cursor: i64, ids: &[&str]) -> Found {
    Found {
        cursor: json!(cursor),
        count: ids.len() as i64,
        items: ids.iter().map(|id| json!({"id":id})).collect(),
        files: vec![],
    }
}

/// One check and the reconciliation the service runs in the same transaction.
/// Returns the jobs that would start.
fn step(db: &Connection, ids: &[&str], state: &str, now: i64) -> Result<Vec<Value>> {
    let mut jobs = vec![];
    let seen = only(db)?;
    let next = seen.cursor.as_ref().and_then(Value::as_i64).unwrap_or(0) + 1;
    assert!(observe(db, &seen, &found(next, ids), now)?);
    reconcile(
        db,
        now,
        |_, _| Ok(state.into()),
        |_, job| {
            jobs.push(job.clone());
            Ok(Some(format!("run-{now}")))
        },
    )?;
    Ok(jobs)
}

#[test]
fn a_trigger_starts_a_run_with_its_arrivals_and_never_by_the_clock() -> Result<()> {
    let db = database()?;
    let task = command(&db, "create", mail(20), NOW)?;
    assert_eq!(
        task["trigger"],
        json!({"type":"mail","query":"from:billing","daily_limit":20,
        "used_today":0,"watching":false,"waiting":0})
    );
    assert!(task["next_due"].is_null() && task["wake"] == false);
    assert!(next_due(&db)?.is_none() && wake_plan(&db, NOW)?.is_none());

    assert!(step(&db, &[], "completed", NOW)?.is_empty());
    assert_eq!(
        command(&db, "get", task.clone(), NOW)?["trigger"]["watching"],
        true
    );
    let jobs = step(&db, &["a", "b"], "completed", NOW + 60)?;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0]["prompt"], "File new invoices.");
    assert_eq!(jobs[0]["manual"], false);
    assert_eq!(
        jobs[0]["arrived"],
        json!({"type":"mail","query":"from:billing","count":2,
        "items":[{"id":"a"},{"id":"b"}]})
    );
    let run = format!("run-{}", NOW + 60);
    assert!(current(&db, &run, NOW + 61)?);
    // The task keeps watching after its run instead of finishing.
    assert!(step(&db, &[], "completed", NOW + 120)?.is_empty());
    let after = command(&db, "get", task.clone(), NOW + 120)?;
    assert_eq!(after["status"], "active");
    assert_eq!(after["trigger"]["used_today"], 1);
    let history = command(&db, "history", task, NOW + 120)?;
    assert_eq!(history.as_array().unwrap().len(), 1);
    assert_eq!(history[0]["trigger"], "mail");
    assert_eq!(history[0]["count"], 2);
    Ok(())
}

#[test]
fn a_crash_between_detection_and_run_neither_loses_nor_repeats_mail() -> Result<()> {
    let db = database()?;
    let task = command(&db, "create", mail(20), NOW)?;
    step(&db, &[], "completed", NOW)?;

    // The process dies before the shared transaction commits.
    db.execute_batch("BEGIN")?;
    assert_eq!(step(&db, &["a"], "completed", NOW + 60)?.len(), 1);
    db.execute_batch("ROLLBACK")?;
    assert_eq!(only(&db)?.cursor, Some(json!(1)));
    assert_eq!(
        command(&db, "get", task.clone(), NOW)?["trigger"]["used_today"],
        0
    );

    // The run cannot start yet. The arrival is stored with the new cursor.
    let seen = only(&db)?;
    observe(&db, &seen, &found(2, &["a"]), NOW + 120)?;
    reconcile(
        &db,
        NOW + 120,
        |_, _| unreachable!(),
        |_, _| Err(Blocked("No plan.").into()),
    )?;
    let waiting = command(&db, "get", task.clone(), NOW + 120)?;
    assert_eq!(waiting["blocked"], "No plan.");
    assert_eq!(waiting["trigger"]["waiting"], 1);
    assert_eq!(waiting["trigger"]["used_today"], 0);

    // The same check delivered twice is rejected by its old cursor.
    assert!(!observe(&db, &seen, &found(2, &["a"]), NOW + 121)?);
    let starts = Cell::new(0);
    for at in [NOW + 180, NOW + 181] {
        reconcile(
            &db,
            at,
            |_, _| Ok("running".into()),
            |_, job| {
                starts.set(starts.get() + 1);
                assert_eq!(job["arrived"]["items"], json!([{"id":"a"}]));
                Ok(Some("run".into()))
            },
        )?;
    }
    assert_eq!(starts.get(), 1);
    Ok(())
}

#[test]
fn arrivals_during_a_run_share_one_follow_up() -> Result<()> {
    let db = database()?;
    let task = command(&db, "create", mail(20), NOW)?;
    step(&db, &[], "completed", NOW)?;
    assert_eq!(step(&db, &["a"], "completed", NOW + 60)?.len(), 1);
    assert!(step(&db, &["b"], "running", NOW + 120)?.is_empty());
    assert!(step(&db, &["c"], "running", NOW + 180)?.is_empty());
    // New mail does not revoke the run in progress.
    assert!(current(&db, &format!("run-{}", NOW + 60), NOW + 181)?);
    let jobs = step(&db, &[], "completed", NOW + 240)?;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0]["arrived"]["items"], json!([{"id":"b"},{"id":"c"}]));
    assert_eq!(jobs[0]["first_due"], NOW + 120);
    assert!(step(&db, &[], "completed", NOW + 300)?.is_empty());
    assert_eq!(
        command(&db, "history", task, NOW)?
            .as_array()
            .unwrap()
            .len(),
        2
    );
    Ok(())
}

#[test]
fn the_daily_limit_holds_arrivals_until_the_next_day_in_the_tasks_zone() -> Result<()> {
    let db = database()?;
    let mut request = mail(2);
    request["zone"] = json!("Asia/Tokyo");
    let task = command(&db, "create", request, NOW)?;
    step(&db, &[], "completed", NOW)?;
    assert_eq!(step(&db, &["a"], "completed", NOW + 60)?.len(), 1);
    assert_eq!(step(&db, &["b"], "completed", NOW + 120)?.len(), 1);
    assert!(step(&db, &["c"], "completed", NOW + 180)?.is_empty());
    let held = command(&db, "get", task.clone(), NOW + 180)?;
    assert!(
        held["blocked"]
            .as_str()
            .unwrap()
            .contains("Daily run limit")
    );
    assert_eq!(held["trigger"]["used_today"], 2);
    // Midnight in Tokyo is 15:00 UTC, seven hours after NOW.
    assert!(step(&db, &["d"], "completed", NOW + 7 * 3600 - 1)?.is_empty());
    let jobs = step(&db, &[], "completed", NOW + 7 * 3600)?;
    assert_eq!(jobs[0]["arrived"]["count"], 2);
    assert_eq!(
        command(&db, "get", task, NOW + 7 * 3600)?["trigger"]["used_today"],
        1
    );
    Ok(())
}

#[test]
fn a_time_from_before_midnight_does_not_reopen_the_previous_day() -> Result<()> {
    let db = database()?;
    let task = command(&db, "create", mail(1), NOW)?;
    let midnight = NOW + 16 * 3600;
    step(&db, &[], "completed", NOW)?;
    assert_eq!(step(&db, &["a"], "completed", midnight + 1)?.len(), 1);
    // A check that read the clock earlier commits late.
    assert!(step(&db, &["b"], "completed", midnight - 5)?.is_empty());
    assert!(step(&db, &[], "completed", midnight + 2)?.is_empty());
    let view = command(&db, "get", task, midnight - 1)?;
    assert_eq!(view["trigger"]["used_today"], 1);
    // A clock corrected by weeks must not block the task until then.
    assert_eq!(step(&db, &[], "completed", NOW - 30 * DAY)?.len(), 1);
    Ok(())
}

#[test]
fn pausing_or_changing_the_search_starts_over_and_rejects_a_check_in_flight() -> Result<()> {
    let db = database()?;
    let task = command(&db, "create", mail(20), NOW)?;
    step(&db, &[], "completed", NOW)?;
    let seen = only(&db)?;
    let paused = command(&db, "pause", task, NOW + 1)?;
    assert!(watched(&db)?.is_empty());
    assert!(!observe(&db, &seen, &found(2, &["late"]), NOW + 2)?);
    let resumed = command(&db, "resume", paused, NOW + 3)?;
    assert_eq!(resumed["status"], "active");
    assert_eq!(resumed["trigger"]["watching"], false);
    assert!(!observe(&db, &seen, &found(2, &["late"]), NOW + 4)?);
    step(&db, &[], "completed", NOW + 5)?;

    // An unrelated edit keeps the position. A new search does not.
    let mut edit = resumed.clone();
    edit["title"] = json!("Bills");
    let renamed = command(&db, "update", edit, NOW + DAY)?;
    assert_eq!(renamed["trigger"]["watching"], true);
    let mut edit = renamed.clone();
    edit["trigger"] = json!({"type":"mail","query":"is:starred"});
    let changed = command(&db, "update", edit, NOW + DAY)?;
    assert_eq!(changed["trigger"]["watching"], false);
    assert_eq!(changed["trigger"]["query"], "is:starred");
    Ok(())
}

#[test]
fn a_schedule_can_switch_between_a_time_and_a_trigger() -> Result<()> {
    let db = database()?;
    let mut request = mail(20);
    request.as_object_mut().unwrap().remove("trigger");
    for (key, value) in [
        ("date", "2026-12-21"),
        ("time", "09:00"),
        ("repeat", "daily"),
    ] {
        request[key] = json!(value);
    }
    let task = command(&db, "create", request, NOW)?;
    assert!(task.get("trigger").is_none() && next_due(&db)?.is_some());
    let mut edit = task.clone();
    edit["trigger"] = json!({"type":"folder","path":"/inbox"});
    let folder = command(&db, "update", edit, NOW)?;
    assert!(next_due(&db)?.is_none());
    assert_eq!(folder["trigger"]["daily_limit"], 20);
    let mut edit = folder;
    edit["trigger"] = Value::Null;
    assert!(command(&db, "update", edit.clone(), NOW).is_err());
    edit["date"] = json!("2026-12-21");
    edit["time"] = json!("09:00");
    edit["repeat"] = json!("daily");
    let back = command(&db, "update", edit, NOW)?;
    assert!(back.get("trigger").is_none() && watched(&db)?.is_empty());
    assert_eq!(back["next_due"], NOW + 3600);
    Ok(())
}

#[test]
fn a_manual_run_takes_what_was_waiting_and_leaves_the_daily_count() -> Result<()> {
    let db = database()?;
    let task = command(&db, "create", mail(1), NOW)?;
    step(&db, &[], "completed", NOW)?;
    step(&db, &["a"], "completed", NOW + 60)?;
    step(&db, &["b"], "completed", NOW + 120)?;
    run_now(&db, &task, NOW + 180, |_, job| {
        assert_eq!(job["manual"], true);
        assert_eq!(job["arrived"]["items"], json!([{"id":"b"}]));
        Ok(Some("manual".into()))
    })?;
    let after = command(&db, "get", task.clone(), NOW + 180)?;
    assert_eq!(after["trigger"]["waiting"], 0);
    assert_eq!(after["trigger"]["used_today"], 1);
    step(&db, &[], "completed", NOW + 240)?;
    run_now(&db, &task, NOW + 300, |_, job| {
        assert!(job.get("arrived").is_none());
        Ok(Some("empty".into()))
    })?;
    Ok(())
}

#[test]
fn the_list_for_a_run_is_bounded_and_the_rest_is_counted() -> Result<()> {
    let db = database()?;
    command(&db, "create", mail(20), NOW)?;
    step(&db, &[], "completed", NOW)?;
    let ids: Vec<String> = (0..200).map(|n| format!("m{n}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let jobs = step(&db, &ids, "completed", NOW + 60)?;
    assert_eq!(jobs[0]["arrived"]["count"], 200);
    assert_eq!(jobs[0]["arrived"]["items"].as_array().unwrap().len(), 50);
    let long = "x".repeat(6000);
    let jobs = step(&db, &[&long, &long, &long, &long], "completed", NOW + 120)?;
    assert_eq!(jobs[0]["arrived"]["items"].as_array().unwrap().len(), 2);
    Ok(())
}

#[test]
fn problems_are_visible_and_a_bad_trigger_is_rejected() -> Result<()> {
    let db = database()?;
    let mut unbound = mail(20);
    unbound["gmail"] = Value::Null;
    assert!(command(&db, "create", unbound, NOW).is_err());
    for trigger in [
        json!({"type":"mail","query":"  "}),
        json!({"type":"mail","query":"a","daily_limit":0}),
        json!({"type":"folder","path":"relative"}),
        json!({"type":"moon"}),
    ] {
        let mut request = mail(20);
        request["trigger"] = trigger;
        assert!(command(&db, "create", request, NOW).is_err());
    }
    let task = command(&db, "create", mail(20), NOW)?;
    trouble(&db, &only(&db)?, Some("Reconnect."))?;
    assert_eq!(
        command(&db, "get", task.clone(), NOW)?["blocked"],
        "Reconnect."
    );
    step(&db, &[], "completed", NOW)?;
    assert!(command(&db, "get", task, NOW)?["blocked"].is_null());
    delete_project(&db, "field")?;
    let left: i64 = db.query_row("SELECT count(*) FROM calendar_triggers", [], |r| r.get(0))?;
    assert_eq!(left, 0);
    Ok(())
}

/// Without its trigger row a task is exactly what an older Helix reads.
#[test]
fn an_older_helix_lists_a_trigger_but_never_starts_it() -> Result<()> {
    let db = database()?;
    let task = command(&db, "create", mail(20), NOW)?;
    step(&db, &[], "completed", NOW)?;
    step(&db, &["a"], "completed", NOW + 60)?;
    let row: String = db.query_row("SELECT watch FROM calendar_triggers", [], |r| r.get(0))?;
    let raw = || {
        db.query_row("SELECT task FROM calendar_tasks", [], |r| {
            r.get::<_, String>(0)
        })
    };
    assert!(!raw()?.contains("trigger"));

    db.execute("DELETE FROM calendar_triggers", [])?;
    let old = command(&db, "list", json!({}), NOW + 120)?;
    assert_eq!(old[0]["repeat"], "once");
    assert!(old[0]["next_due"].is_null() && next_due(&db)?.is_none());
    for at in [NOW + 120, NOW + 30 * DAY] {
        reconcile(
            &db,
            at,
            |_, _| Ok("completed".into()),
            |_, _| unreachable!(),
        )?;
    }
    assert_eq!(
        command(&db, "get", task.clone(), NOW)?["status"],
        "finished"
    );
    // The newer version takes over again.
    db.execute(
        "INSERT INTO calendar_triggers VALUES(?1,?2)",
        [task["id"].as_str().unwrap(), &row],
    )?;
    reconcile(
        &db,
        NOW + 31 * DAY,
        |_, _| unreachable!(),
        |_, _| unreachable!(),
    )?;
    assert_eq!(only(&db)?.cursor, Some(json!(2)));

    // Resuming in the older version cannot run the spent time either.
    let paused = command(&db, "pause", task, NOW + 31 * DAY)?;
    db.execute("DELETE FROM calendar_triggers", [])?;
    let error = command(&db, "resume", paused, NOW + 31 * DAY).unwrap_err();
    assert!(error.to_string().contains("already run"));
    Ok(())
}

#[test]
fn an_overflowing_batch_does_not_advance_the_trigger_cursor() -> Result<()> {
    let db = database()?;
    command(&db, "create", mail(20), NOW)?;
    let seen = only(&db)?;
    observe(&db, &seen, &found(1, &["a"]), NOW)?;
    db.execute(
        "UPDATE calendar_triggers SET watch=json_set(watch,'$.arrivals.count',?1)",
        [i64::MAX],
    )?;
    let seen = only(&db)?;
    assert!(observe(&db, &seen, &found(2, &["b"]), NOW + 1).is_err());
    assert_eq!(only(&db)?.cursor, Some(json!(1)));
    Ok(())
}

#[test]
fn a_changed_search_keeps_the_daily_limit_and_rejects_old_results() -> Result<()> {
    let db = database()?;
    let task = command(&db, "create", mail(1), NOW)?;
    step(&db, &[], "completed", NOW)?;
    step(&db, &["a"], "completed", NOW + 1)?;
    let old = only(&db)?;
    let edit = json!({
        "id":task["id"],"revision":1,
        "trigger":{"type":"mail","query":"is:starred","daily_limit":1}
    });
    let changed = command(&db, "update", edit.clone(), NOW + 2)?;
    assert_eq!(changed["revision"], 2);
    assert_eq!(changed["trigger"]["used_today"], 1);
    assert!(!observe(&db, &old, &found(3, &["stale"]), NOW + 3)?);
    assert!(command(&db, "update", edit, NOW + 3).is_err());
    assert!(step(&db, &[], "completed", NOW + 4)?.is_empty());
    assert!(step(&db, &["b"], "completed", NOW + 5)?.is_empty());
    let jobs = step(&db, &[], "completed", NOW + DAY)?;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0]["arrived"]["items"], json!([{"id":"b"}]));
    assert_eq!(jobs[0]["revision"], 2);
    Ok(())
}
