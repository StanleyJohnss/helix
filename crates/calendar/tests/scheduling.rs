use anyhow::Result;
use helix_calendar::{
    Wake, command, current, delete_project, init, next_due, reconcile, run_now, wake_plan,
};
use jiff::Timestamp;
use rusqlite::Connection;
use serde_json::{Value, json};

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
fn a_click_at_the_deadline_consumes_the_same_period_as_the_timer() -> Result<()> {
    let db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let task = command(&db, "create", daily(), due)?;
    let now = due + DAY;
    // A failed request must leave both missed deadlines intact.
    assert!(
        run_now(&db, &task, now, |db, _| {
            insert(db, "once")?;
            Ok(None)
        })
        .is_err()
    );
    assert_eq!(next_due(&db)?, Some(due));
    run_now(&db, &task, now, |db, job| {
        assert_eq!(job["manual"], false);
        assert_eq!(job["count"], 2);
        insert(db, "once")
    })?;
    reconcile(
        &db,
        now,
        |_, _| Ok("completed".into()),
        |_, _| unreachable!(),
    )?;
    assert!(run_now(&db, &task, now, |_, _| unreachable!()).is_err());
    assert_eq!(next_due(&db)?, Some(now + DAY));
    Ok(())
}

#[test]
fn running_a_paused_or_finished_task_keeps_its_status_and_deletion_waits_for_idle() -> Result<()> {
    let db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let mut once = daily();
    once["repeat"] = json!("once");
    let task = command(&db, "create", once, due - 300)?;
    let paused = command(&db, "pause", task.clone(), due - 300)?;
    assert!(run_now(&db, &task, due - 200, |_, _| unreachable!()).is_err());
    run_now(&db, &paused, due - 200, |db, _| insert(db, "paused"))?;
    assert!(current(&db, "paused", due - 199)?);
    reconcile(
        &db,
        due - 195,
        |_, _| Ok("completed".into()),
        |_, _| unreachable!(),
    )?;
    assert_eq!(
        command(&db, "get", paused.clone(), due - 195)?["status"],
        "paused"
    );
    let resumed = command(&db, "resume", paused, due - 100)?;
    assert_eq!(resumed["next_due"], due);
    reconcile(&db, due, |_, _| unreachable!(), |db, _| insert(db, "once"))?;
    reconcile(
        &db,
        due + 2,
        |_, _| Ok("completed".into()),
        |_, _| unreachable!(),
    )?;
    let finished = command(&db, "get", resumed, due + 3)?;
    assert_eq!(finished["status"], "finished");
    run_now(&db, &finished, due + 3, |db, _| insert(db, "again"))?;
    assert!(current(&db, "again", due + 4)?);
    assert!(command(&db, "delete", finished.clone(), due + 4).is_err());
    reconcile(
        &db,
        due + 5,
        |_, _| Ok("completed".into()),
        |_, _| unreachable!(),
    )?;
    let after = command(&db, "get", finished, due + 5)?;
    assert_eq!(after["status"], "finished");
    assert!(after["next_due"].is_null());
    assert!(command(&db, "delete", task, due + 5).is_err());
    command(&db, "delete", after, due + 5)?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM calendar_history", [], |row| row
            .get::<_, i64>(0))?,
        0
    );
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
fn old_search_topics_survive_upgrade_once_without_rescheduling() -> Result<()> {
    let mut db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let mut request = daily();
    let prompt = "🌤".repeat(32_768);
    let topic = "☀".repeat(1_024);
    request["prompt"] = json!(prompt);
    let original = command(&db, "create", request, due)?;
    let mut existing = daily();
    existing["prompt"] = json!("Check Kyoto news each morning.");
    let duplicate = command(&db, "create", existing, due)?;
    for (task, topic) in [(&original, topic.as_str()), (&duplicate, "Kyoto news")] {
        db.execute(
            "UPDATE calendar_tasks SET task=json_set(task,'$.grants',json('[\"search\"]'),'$.topic',?1)
             WHERE id=?2",
            [topic, task["id"].as_str().unwrap()],
        )?;
    }
    // Abandon an update before the new interface confirms a healthy launch.
    {
        let tx = db.transaction()?;
        init(&tx)?;
    }
    let legacy: i64 = db.query_row(
        "SELECT count(*) FROM calendar_tasks WHERE json_type(task,'$.topic')='text'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(legacy, 2);
    init(&db)?;
    init(&db)?;
    let restored = command(&db, "get", original.clone(), due)?;
    assert_eq!(restored["revision"], original["revision"]);
    assert_eq!(restored["next_due"], original["next_due"]);
    assert!(restored["prompt"] == format!("{prompt}\n\nSearch topic\n{topic}"));
    assert_eq!(
        command(&db, "get", duplicate.clone(), due)?["prompt"],
        duplicate["prompt"]
    );
    let edited = command(
        &db,
        "update",
        json!({"id":restored["id"], "revision":1, "title":"Updated"}),
        due,
    )?;
    assert!(edited["prompt"] == restored["prompt"]);
    assert!(edited.get("grants").is_none() && edited.get("topic").is_none());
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

// Host rules in Vancouver changed after the 2025b tzdb bundled by chrono-tz.
// Compare the chosen instant with the user's local calendar, even on older Macs.
#[cfg(target_os = "macos")]
#[test]
fn runtime_uses_the_same_timezone_rules_as_macos() -> Result<()> {
    let db = database()?;
    let mut job = daily();
    job["zone"] = json!("America/Vancouver");
    job["date"] = json!("2027-01-12");
    let task = command(&db, "create", job, at("2027-01-10T00:00:00Z"))?;
    let output = std::process::Command::new("/bin/date")
        .env_clear()
        .env("TZ", "America/Vancouver")
        .args(["-r", &task["next_due"].to_string(), "+%Y-%m-%d %H:%M"])
        .output()?;
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout)?.trim(), "2027-01-12 09:00");
    Ok(())
}

#[test]
fn only_missing_or_null_list_filters_can_expand_the_scope() -> Result<()> {
    let db = database()?;
    let now = at("2026-12-21T08:00:00Z");
    command(&db, "create", daily(), now)?;
    assert_eq!(
        command(&db, "list", json!({"project":null,"account":null}), now)?,
        command(&db, "list", json!({}), now)?
    );
    assert!(command(&db, "list", json!({"project":false}), now).is_err());
    assert_eq!(
        command(&db, "list", json!({"project":null,"account":"two"}), now)?,
        json!([])
    );
    Ok(())
}

#[test]
fn deleting_a_chat_erases_its_link_without_reopening_its_period() -> Result<()> {
    let db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let task = command(&db, "create", daily(), due)?;
    reconcile(
        &db,
        due,
        |_, _| unreachable!(),
        |db, _| insert(db, "finished"),
    )?;
    // The service deletes a completed chat before the next status refresh.
    helix_calendar::delete_run(&db, "finished")?;
    let view = command(&db, "get", task, due)?;
    assert!(view["last"].is_null() && view["active_run"].is_null());
    let paused = command(&db, "pause", view, due)?;
    let resumed = command(&db, "resume", paused, due - 60)?;
    assert_eq!(resumed["next_due"], due + DAY);
    Ok(())
}

#[test]
fn a_history_failure_rolls_back_only_the_affected_enqueue() -> Result<()> {
    let db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let task = command(&db, "create", daily(), due)?;
    let mut other = daily();
    other["account"] = json!("two");
    other["time"] = json!("09:01");
    command(&db, "create", other, due)?;
    db.execute_batch(
        "CREATE TEMP TRIGGER reject_history BEFORE INSERT ON calendar_history
         WHEN NEW.run_id = 'one' BEGIN SELECT RAISE(ABORT,'fixture failure'); END;",
    )?;
    let launched = reconcile(
        &db,
        due + 60,
        |_, _| unreachable!(),
        |db, job| insert(db, job["account"].as_str().unwrap()),
    )?;
    assert_eq!(launched, ["two"]);
    assert_eq!(command(&db, "get", task, due + 60)?["pending"]["count"], 1);
    db.execute_batch("DROP TRIGGER reject_history")?;
    let recovered = reconcile(
        &db,
        due + 120,
        |_, _| Ok("running".into()),
        |db, _| insert(db, "one"),
    )?;
    assert_eq!(recovered, ["one"]);
    Ok(())
}

// Corrupt one field of the only task, leaving the generated SQLite columns intact.
fn overwrite(db: &Connection, path: &str, value: impl Into<Value>) -> Result<()> {
    let json = value.into().to_string();
    let changed = db.execute(
        "UPDATE calendar_tasks SET task=json_set(task,?1,json(?2))",
        [path, &json],
    )?;
    assert_eq!(changed, 1);
    Ok(())
}

#[test]
fn a_stored_revision_cannot_wrap_and_reenable_a_stale_edit() -> Result<()> {
    let db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let mut task = command(&db, "create", daily(), due)?;
    overwrite(&db, "$.revision", i64::MAX)?;
    task["revision"] = json!(i64::MAX);
    assert!(command(&db, "pause", task.clone(), due).is_err());
    let unchanged = command(&db, "get", task, due)?;
    assert_eq!(unchanged["status"], "active");
    assert_eq!(unchanged["revision"], i64::MAX);
    Ok(())
}

#[test]
fn overflowing_missed_runs_never_reach_the_queue() -> Result<()> {
    let db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let task = command(&db, "create", daily(), due)?;
    let period = json!({"first_due":due-DAY, "latest_due":due-DAY, "count":i64::MAX});
    overwrite(&db, "$.pending", period.clone())?;
    assert!(reconcile(&db, due, |_, _| unreachable!(), |_, _| unreachable!()).is_err());
    let unchanged = command(&db, "get", task, due)?;
    assert_eq!(unchanged["pending"], period);
    assert_eq!(unchanged["next_due"], due);
    Ok(())
}

#[test]
fn an_impossible_clock_does_not_advance_an_impossible_deadline() -> Result<()> {
    let db = database()?;
    command(&db, "create", daily(), at("2026-12-21T09:00:00Z"))?;
    overwrite(&db, "$.next_due", i64::MAX)?;
    assert!(reconcile(&db, i64::MAX, |_, _| unreachable!(), |_, _| unreachable!()).is_err());
    assert_eq!(next_due(&db)?, Some(i64::MAX));
    Ok(())
}

#[test]
fn an_unrepresentable_wake_time_does_not_wrap_into_the_future() -> Result<()> {
    let db = database()?;
    command(&db, "create", daily(), at("2026-12-21T09:00:00Z"))?;
    overwrite(&db, "$.next_due", i64::MIN + 1)?;
    assert!(wake_plan(&db, i64::MIN).is_err());
    Ok(())
}

#[test]
fn an_invalid_consumed_deadline_cannot_reopen_old_work() -> Result<()> {
    let db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let task = command(&db, "create", daily(), due)?;
    let paused = command(&db, "pause", task, due)?;
    overwrite(&db, "$.consumed_through", i64::MAX)?;
    assert!(command(&db, "resume", paused.clone(), due).is_err());
    assert_eq!(command(&db, "get", paused, due)?["status"], "paused");
    Ok(())
}

#[test]
fn an_impossible_history_interval_returns_an_error() -> Result<()> {
    let db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let task = command(&db, "create", daily(), due)?;
    reconcile(&db, due, |_, _| unreachable!(), |db, _| insert(db, "once"))?;
    db.execute("UPDATE calendar_history SET latest_due=?1", [i64::MIN])?;
    assert!(command(&db, "history", task, due).is_err());
    Ok(())
}

#[test]
fn a_corrupt_one_time_deadline_cannot_overflow_the_reported_delay() -> Result<()> {
    let db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let mut once = daily();
    once["repeat"] = json!("once");
    let task = command(&db, "create", once, due)?;
    overwrite(&db, "$.next_due", i64::MIN)?;
    assert!(run_now(&db, &task, due, |_, _| unreachable!()).is_err());
    assert_eq!(next_due(&db)?, Some(i64::MIN));
    Ok(())
}

#[test]
fn a_large_clock_jump_keeps_the_exact_weekday_count() -> Result<()> {
    let db = database()?;
    let mut request = daily();
    request["repeat"] = json!("weekdays");
    request["date"] = json!("0001-01-01");
    let first = at("0001-01-01T09:00:00Z"); // Monday
    let last = at("9999-01-01T09:00:00Z"); // Friday
    command(&db, "create", request, first)?;
    let runs = reconcile(
        &db,
        last,
        |_, _| unreachable!(),
        |db, job| {
            assert_eq!(job["first_due"], first);
            assert_eq!(job["latest_due"], last);
            assert_eq!(job["count"], 521_671 * 5);
            insert(db, "combined")
        },
    )?;
    assert_eq!(runs, ["combined"]);
    assert_eq!(next_due(&db)?, Some(last + 3 * DAY));
    Ok(())
}

#[test]
fn a_mismatched_stored_id_cannot_redirect_an_edit_or_a_launch() -> Result<()> {
    let db = database()?;
    let due = at("2026-12-21T09:00:00Z");
    let first = command(&db, "create", daily(), due)?;
    let second = command(&db, "create", daily(), due + 1)?;
    db.execute(
        "UPDATE calendar_tasks SET task=json_set(task,'$.id',?1) WHERE id=?2",
        [
            second["id"].as_str().unwrap(),
            first["id"].as_str().unwrap(),
        ],
    )?;
    assert!(command(&db, "pause", first, due).is_err());
    assert!(reconcile(&db, due, |_, _| unreachable!(), |_, _| unreachable!()).is_err());
    assert_eq!(command(&db, "get", second.clone(), due)?, second);
    Ok(())
}

#[test]
fn chat_and_daily_schedules_resolve_gaps_and_folds_once() -> Result<()> {
    // A one-hour gap, a repeated hour, half-hour transitions and a skipped date.
    for (zone, date, time, due, next) in [
        (
            "Europe/Berlin",
            "2024-03-31",
            "02:42",
            "2024-03-31T01:00:00Z",
            "2024-04-01T00:42:00Z",
        ),
        (
            "Europe/Dublin",
            "2024-10-27",
            "01:37",
            "2024-10-27T00:37:00Z",
            "2024-10-28T01:37:00Z",
        ),
        (
            "Australia/Lord_Howe",
            "2024-10-06",
            "02:14",
            "2024-10-05T15:30:00Z",
            "2024-10-06T15:14:00Z",
        ),
        (
            "Australia/Lord_Howe",
            "2024-04-07",
            "01:45",
            "2024-04-06T14:45:00Z",
            "2024-04-07T15:15:00Z",
        ),
        (
            "Pacific/Apia",
            "2011-12-30",
            "00:00",
            "2011-12-30T10:00:00Z",
            "2011-12-31T10:00:00Z",
        ),
    ] {
        let db = database()?;
        let mut request = daily();
        request["zone"] = json!(zone);
        request["date"] = json!(date);
        request["time"] = json!(time);
        let (due, next) = (at(due), at(next));
        assert_eq!(
            helix_calendar::next_local(time, due - 1, Some(zone))?,
            due,
            "{zone}"
        );
        assert_eq!(
            helix_calendar::next_local(time, due, Some(zone))?,
            next,
            "{zone}"
        );
        command(&db, "create", request, due - 1)?;
        assert_eq!(next_due(&db)?, Some(due), "{zone}");
        reconcile(
            &db,
            next - 1,
            |_, _| unreachable!(),
            |db, job| {
                assert_eq!(job["count"], 1, "{zone}");
                insert(db, "only")
            },
        )?;
        assert_eq!(next_due(&db)?, Some(next), "{zone}");
    }
    Ok(())
}

#[test]
fn a_leap_day_is_counted_only_in_a_gregorian_leap_year() -> Result<()> {
    let db = database()?;
    let mut request = daily();
    request["date"] = json!("2100-02-29");
    let first = at("2000-02-29T09:00:00Z");
    assert!(command(&db, "create", request.clone(), first).is_err());
    request["date"] = json!("2000-02-29");
    command(&db, "create", request, first - DAY)?;
    let last = at("2100-03-01T09:00:00Z");
    reconcile(
        &db,
        last,
        |_, _| unreachable!(),
        |db, job| {
            assert_eq!(job["first_due"], first);
            assert_eq!(job["latest_due"], last);
            assert_eq!(job["count"], (last - first) / DAY + 1);
            insert(db, "combined")
        },
    )?;
    assert_eq!(next_due(&db)?, Some(last + DAY));
    Ok(())
}

#[test]
fn a_manual_run_on_a_paused_task_cannot_store_an_invalid_clock() -> Result<()> {
    let db = database()?;
    let now = at("2026-12-21T08:00:00Z");
    let task = command(&db, "create", daily(), now)?;
    let paused = command(&db, "pause", task, now)?;
    assert!(run_now(&db, &paused, i64::MAX, |_, _| unreachable!()).is_err());
    assert_eq!(command(&db, "get", paused.clone(), now)?, paused);
    Ok(())
}
