use anyhow::Result;
use helix_calendar::{
    Blocked, Found, Wake, Watched, command, current, delete_project, init, next_due, observe,
    reconcile, run_now, wake_plan, watched,
};
use jiff::Timestamp;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::cell::Cell;

const DAY: i64 = 86_400;

fn at(utc: &str) -> i64 {
    utc.parse::<Timestamp>().unwrap().as_second()
}

fn database() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("PRAGMA foreign_keys = ON; CREATE TABLE queue(id TEXT PRIMARY KEY);")?;
    init(&db)?;
    Ok(db)
}

fn daily() -> Value {
    json!({
        "project":"field", "account":"one", "title":"Morning brief", "prompt":"Prepare a brief.",
        "zone":"UTC", "date":"2026-12-21", "time":"09:00", "repeat":"daily", "wake":true
    })
}

fn insert(db: &Connection, id: &str) -> Result<Option<String>> {
    db.execute("INSERT INTO queue VALUES(?1)", [id])?;
    Ok(Some(id.into()))
}

#[test]
fn a_manual_run_preserves_the_timer_and_never_overlaps_scheduled_work() -> Result<()> {
    let db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let now = due - 300;
    let task = command(&db, "create", daily(), now)?;
    let wake = wake_plan(&db, now)?;
    assert!(command(&db, "delete", task.clone(), now).is_err());
    let run = run_now(&db, &task, now, |db, job| {
        assert_eq!(job["manual"], true);
        insert(db, "extra")
    })?;
    assert!(current(&db, &run, now)?);
    assert_eq!(next_due(&db)?, Some(due));
    assert_eq!(wake_plan(&db, now)?, wake);
    assert!(run_now(&db, &task, now + 1, |_, _| unreachable!()).is_err());
    assert!(!current(&db, &run, due)?);
    reconcile(&db, due, |_, _| Ok("running".into()), |_, _| unreachable!())?;
    let launched = reconcile(
        &db,
        due + 7,
        |_, _| Ok("completed".into()),
        |db, job| {
            assert_eq!(job["manual"], false);
            assert_eq!(job["latest_due"], due);
            assert_eq!(job["late_by"], 7);
            insert(db, "regular")
        },
    )?;
    assert_eq!(launched, ["regular"]);
    assert_eq!(next_due(&db)?, Some(due + DAY));
    let history = command(&db, "history", task, due + 7)?;
    assert_eq!(history[0]["manual"], false);
    assert_eq!(history[1]["manual"], true);
    Ok(())
}

#[test]
fn upgrading_history_keeps_scheduled_runs_and_does_not_requeue_them() -> Result<()> {
    let db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let task = command(&db, "create", daily(), due)?;
    reconcile(&db, due, |_, _| unreachable!(), |db, _| insert(db, "old"))?;
    db.execute("ALTER TABLE calendar_history DROP COLUMN manual", [])?;
    init(&db)?;
    init(&db)?;
    assert!(current(&db, "old", due)?);
    let last = command(&db, "get", task, due)?;
    assert_eq!(last["last"]["manual"], false);
    assert_eq!(last["last"]["run_id"], "old");
    assert_eq!(last["next_due"], due + DAY);
    Ok(())
}

#[test]
fn queue_and_three_missed_occurrences_commit_together_even_after_a_crash() -> Result<()> {
    let mut db = database()?;
    let first = at("2026-12-21T09:00:00Z");
    let task = command(&db, "create", daily(), first - 500)?;
    let now = first + 2 * DAY + 17 * 60;
    {
        let tx = db.transaction()?;
        reconcile(
            &tx,
            now,
            |_, _| unreachable!(),
            |db, _| insert(db, "morning"),
        )?;
        // Simulate the service dying after enqueue and before commit.
    }
    init(&db)?;
    assert_eq!(next_due(&db)?, Some(first));
    let runs = reconcile(
        &db,
        now,
        |_, _| unreachable!(),
        |db, job| {
            assert_eq!(job["count"], 3);
            assert_eq!(job["first_due"], first);
            assert_eq!(job["latest_due"], first + 2 * DAY);
            assert_eq!(job["late_by"], 17 * 60);
            insert(db, "morning")
        },
    )?;
    assert_eq!(runs, ["morning"]);
    assert_eq!(next_due(&db)?, Some(first + 3 * DAY));
    // The wake event races the timer and sees the same committed run.
    assert!(reconcile(&db, now, |_, _| Ok("running".into()), |_, _| unreachable!())?.is_empty());
    let history = command(&db, "history", task, now)?;
    assert_eq!(history.as_array().unwrap().len(), 1);
    assert_eq!(history[0]["actual"], now);
    assert_eq!(history[0]["status"], "running");
    Ok(())
}

#[test]
fn an_overdue_ask_cannot_authorize_an_old_report_or_overlap_the_next_one() -> Result<()> {
    let db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let task = command(&db, "create", daily(), due)?;
    reconcile(&db, due, |_, _| unreachable!(), |db, _| insert(db, "a"))?;
    assert!(current(&db, "a", due)?);
    // Authority expires at the next deadline, before delivery of the timer.
    assert!(!current(&db, "a", due + DAY)?);
    assert!(helix_calendar::assigned(&db, "a")?);
    reconcile(
        &db,
        due + DAY,
        |_, _| Ok("waiting".into()),
        |_, _| unreachable!(),
    )?;
    reconcile(
        &db,
        due + 2 * DAY,
        |_, _| Ok("outcome_unknown".into()),
        |_, _| unreachable!(),
    )?;
    let pending = command(&db, "get", task.clone(), due + 2 * DAY)?;
    assert_eq!(pending["pending"]["count"], 2);
    assert!(helix_calendar::assigned(&db, "a")?);
    assert!(pending["blocked"].is_string());
    let now = due + 2 * DAY + 300;
    reconcile(
        &db,
        now,
        |_, _| Ok("cancelled".into()),
        |db, job| {
            assert_eq!(job["count"], 2);
            assert_eq!(job["late_by"], 300);
            insert(db, "b")
        },
    )?;
    assert!(!current(&db, "a", now)?);
    assert!(current(&db, "b", now)?);
    delete_project(&db, "field")?;
    assert!(!current(&db, "b", now)?);
    assert!(command(&db, "get", task, now).is_err());
    Ok(())
}

#[test]
fn a_retried_task_keeps_its_original_accounts() -> Result<()> {
    let db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let mut private = daily();
    private["gmail"] = json!("test@example.invalid");
    private["repeat"] = json!("once");
    let task = command(&db, "create", private, due)?;
    assert!(task.get("grants").is_none() && task.get("topic").is_none());
    let mut edit = task.clone();
    edit["gmail"] = json!("other@example.invalid");
    assert!(command(&db, "update", edit, due).is_err());
    let mut public = daily();
    public["account"] = json!("two");
    command(&db, "create", public, due)?;
    let runs = reconcile(
        &db,
        due,
        |_, _| unreachable!(),
        |db, job| {
            if job["account"] == "one" {
                insert(db, "private")?;
                return Ok(None);
            }
            insert(db, "public")
        },
    )?;
    assert_eq!(runs, ["public"]);
    init(&db)?;
    let mut edit = task.clone();
    edit["account"] = json!("two");
    assert!(command(&db, "update", edit, due).is_err());
    let late = due + 900;
    let runs = reconcile(
        &db,
        late,
        |_, _| Ok("completed".into()),
        |db, job| {
            assert_eq!(job["account"], "one");
            assert_eq!(job["gmail"], "test@example.invalid");
            assert!(job.get("grants").is_none() && job.get("topic").is_none());
            assert_eq!(job["late_by"], 900);
            insert(db, "private")
        },
    )?;
    assert_eq!(runs, ["private"]);
    reconcile(
        &db,
        late,
        |_, _| Ok("completed".into()),
        |_, _| unreachable!(),
    )?;
    assert_eq!(command(&db, "get", task, late)?["status"], "finished");
    Ok(())
}

#[test]
fn editing_and_cancelling_revoke_the_old_run_and_wake_request() -> Result<()> {
    let db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let task = command(&db, "create", daily(), due - 180)?;
    let id = task["id"].as_str().unwrap().to_owned();
    assert_eq!(
        wake_plan(&db, due - 180)?,
        Some(Wake {
            id: id.clone(),
            at: due - 60,
            due
        })
    );
    assert_eq!(wake_plan(&db, due - 15)?.unwrap().at, due);
    reconcile(&db, due, |_, _| unreachable!(), |db, _| insert(db, "old"))?;
    let changed = command(
        &db,
        "update",
        json!({"id":id,"revision":1,"zone":"Europe/Berlin"}),
        due,
    )?;
    assert!(!current(&db, "old", due)?);
    assert!(!helix_calendar::assigned(&db, "old")?);
    assert_eq!(changed["next_due"], due + DAY - 3600);
    assert_eq!(changed["last"]["zone"], "UTC");
    assert!(command(&db, "pause", task, due).is_err());
    let paused = command(&db, "pause", changed, due)?;
    assert!(wake_plan(&db, due)?.is_none());
    let now = due + 3 * DAY;
    let resumed = command(&db, "resume", paused, now)?;
    assert_eq!(resumed["next_due"], due + 4 * DAY - 3600);
    command(&db, "cancel", resumed, now)?;
    assert!(wake_plan(&db, now)?.is_none());
    // A stale system wake is only a signal. The cancelled schedule stays closed.
    reconcile(
        &db,
        now + DAY,
        |_, _| Ok("cancelled".into()),
        |_, _| unreachable!(),
    )?;
    assert_eq!(next_due(&db)?, None);
    Ok(())
}

#[test]
fn local_time_skips_a_dst_gap_and_never_replays_a_fold() -> Result<()> {
    let db = database()?;
    let mut task = daily();
    task["zone"] = json!("America/New_York");
    task["date"] = json!("2026-03-08");
    task["time"] = json!("02:37");
    let start = at("2026-03-08T06:00:00Z");
    let gap = command(&db, "create", task, start)?;
    assert_eq!(gap["next_due"], at("2026-03-08T07:00:00Z"));
    let first = at("2026-11-01T05:37:00Z");
    let fold = command(
        &db,
        "update",
        json!({"id":gap["id"],"revision":1,
        "date":"2026-11-01","time":"01:37"}),
        first - 3600,
    )?;
    assert_eq!(fold["next_due"], first);
    reconcile(
        &db,
        first,
        |_, _| unreachable!(),
        |db, _| insert(db, "first"),
    )?;
    assert_eq!(next_due(&db)?, Some(first + DAY + 3600));
    reconcile(
        &db,
        first + 3600,
        |_, _| Ok("completed".into()),
        |_, _| unreachable!(),
    )?;
    Ok(())
}

/// 2026-12-21T08:00:00Z
const NOW: i64 = 1_797_840_000;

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
