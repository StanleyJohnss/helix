//! Exercise calendar commands and recovery in a disposable transaction per seed.
//! Replay one case with HELIX_FUZZ_START=<seed> HELIX_FUZZ_SEEDS=1 scripts/fuzz.sh calendar.
#[path = "../../../scripts/fuzz.rs"]
mod fuzz;

use anyhow::{Result, ensure};
use fuzz::Rng;
use helix_calendar::{command, init, next_due, next_local, reconcile, wake_plan};
use jiff::{Timestamp, tz::TimeZone};
use rusqlite::Connection;
use serde_json::{Value, json};

const DAY: i64 = 86_400;
const DATES: &[(&str, &str)] = &[
    ("Europe/Berlin", "2024-03-31"),
    ("Europe/Berlin", "2024-10-27"),
    ("America/New_York", "2024-03-10"),
    ("America/New_York", "2024-11-03"),
    ("Australia/Lord_Howe", "2024-04-07"),
    ("Australia/Lord_Howe", "2024-10-06"),
    ("Pacific/Apia", "2011-12-30"),
    ("UTC", "2000-02-29"),
    ("Asia/Kathmandu", "2024-02-29"),
    ("America/Santiago", "2024-09-08"),
];

fn schedule(zone: &str, date: &str, time: &str, repeat: &str) -> Value {
    json!({
        "project":"sample", "account":"one", "title":"Brief", "prompt":"Prepare a brief.",
        "date":date, "time":time, "zone":zone, "repeat":repeat, "wake":true
    })
}

// Replaying every signal and waking once at the end must produce the same period.
fn missed(db: &Connection, mut request: Value, now: i64, rng: &mut Rng) -> Result<()> {
    // Start both on and before the transition to exercise skipped whole weeks.
    let now = now - rng.below(21) as i64 * DAY;
    request["date"] = json!(
        TimeZone::UTC
            .to_datetime(Timestamp::from_second(now + DAY)?)
            .date()
    );
    command(db, "create", request, now)?;
    let first = next_due(db)?.unwrap();
    ensure!(first >= now);
    let until = first + rng.below(42 * DAY as usize) as i64;
    db.execute_batch("SAVEPOINT replay")?;
    let mut last = now - 1;
    let mut count = 0;
    while let Some(due) = next_due(db)?.filter(|due| *due <= until) {
        ensure!(due > last && count < 45);
        reconcile(db, due, |_, _| unreachable!(), |_, _| Ok(None))?;
        count += 1;
        last = due;
    }
    let following = next_due(db)?;
    db.execute_batch("ROLLBACK TO replay; RELEASE replay")?;
    let runs = reconcile(
        db,
        until,
        |_, _| unreachable!(),
        |_, job| {
            assert_eq!(job["first_due"], first);
            assert_eq!(job["latest_due"], last);
            assert_eq!(job["count"], count);
            assert_eq!(job["late_by"], until - last);
            Ok(Some("run".into()))
        },
    )?;
    ensure!(runs == ["run"] && next_due(db)? == following);
    if let Some(wake) = wake_plan(db, until)? {
        ensure!(wake.at > until && wake.at <= wake.due && Some(wake.due) == following);
    }
    Ok(())
}

fn damaged(db: &Connection, mut request: Value, now: i64, rng: &mut Rng) -> Result<()> {
    request["id"] = json!("sample");
    request["status"] = json!("active");
    request["revision"] = json!(1);
    request["next_due"] = json!(now);
    let edge = [i64::MIN, i64::MAX, -1, 0, 1][rng.below(5)];
    let mutation = rng.below(5);
    let raw = match mutation {
        0 => {
            request["pending"] = json!({"first_due":now-DAY,"latest_due":now-DAY,"count":edge});
            request.to_string()
        }
        1 => {
            request["next_due"] = json!(edge);
            request.to_string()
        }
        2 => {
            request["revision"] = json!(edge);
            request.to_string()
        }
        _ => String::from_utf8_lossy(&rng.mutate(request.to_string().as_bytes())).into_owned(),
    };
    // SQLite rejects malformed JSON syntax while the calendar decodes the stored fields.
    let inserted = db.execute(
        "INSERT INTO calendar_tasks(id,task) VALUES('sample',?1)",
        [raw],
    );
    if mutation >= 3 && inserted.is_err() {
        return Ok(());
    }
    inserted?;
    let _ = command(db, "list", json!({}), now);
    let _ = wake_plan(db, edge);
    let _ = reconcile(
        db,
        now,
        |_, _| Ok("completed".into()),
        |_, job| {
            assert_eq!(job["id"], "sample");
            assert!(job["count"].as_i64().unwrap() > 0);
            let latest = job["latest_due"].as_i64().unwrap();
            assert!(job["first_due"].as_i64().unwrap() <= latest && latest <= now);
            Ok(None)
        },
    );
    let _ = command(db, "pause", json!({"id":"sample", "revision":edge}), now);
    Ok(())
}

fn exercise(db: &Connection, rng: &mut Rng) -> Result<()> {
    let (zone, date) = DATES[rng.below(DATES.len())];
    let now = format!("{date}T00:00:00Z")
        .parse::<Timestamp>()?
        .as_second()
        - DAY;
    let hour = if rng.below(4) == 0 {
        rng.below(24)
    } else {
        rng.below(4)
    };
    let time = format!("{hour:02}:{:02}", rng.below(60));
    let repeat = ["daily", "weekly", "weekdays", "once"][rng.below(4)];
    let mut request = schedule(zone, date, &time, repeat);
    match rng.below(4) {
        0 | 1 => missed(db, request, now, rng)?,
        2 => damaged(db, request, now, rng)?,
        _ => {
            let edges = [
                i64::MIN,
                i64::MAX,
                Timestamp::MIN.as_second(),
                Timestamp::MAX.as_second(),
                now,
            ];
            let clock = edges[rng.below(edges.len())];
            let zones = [
                "",
                "Etc/Unknown",
                "CST",
                "IST",
                "US/Pacific",
                "UTC+2",
                "utc",
                zone,
            ];
            let name = zones[rng.below(zones.len())];
            if let Ok(due) = next_local(&time, clock, Some(name)) {
                ensure!(due > clock);
            }
            request["zone"] = json!(name);
            let key = ["date", "time", "repeat", "zone"][rng.below(4)];
            let bytes = rng.mutate(request[key].as_str().unwrap().as_bytes());
            request[key] = json!(String::from_utf8_lossy(&bytes));
            if let Ok(task) = command(db, "create", request, clock) {
                ensure!(task["next_due"].as_i64().unwrap() >= clock);
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "seeded calendar recovery and rule checks"]
fn fuzz_calendar() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch("PRAGMA foreign_keys=ON")?;
    init(&db)?;
    fuzz::run(|seed, rng| {
        let tx = db.transaction().unwrap();
        exercise(&tx, rng).unwrap_or_else(|err| panic!("calendar seed {seed}: {err:#}"));
    });
    Ok(())
}
