//! Work across all chats for the Now page. Start from live rows or stop at a
//! fixed limit, and read events only for the rows returned.
use crate::*;
use rusqlite::OptionalExtension;

const FINISHED: usize = 30;
/// Finish order is taken from this many of the newest ended tasks.
const CANDIDATES: usize = 200;

pub fn overview(app: &App, a: &Value) -> Result<Value> {
    let db = app.db.lock();
    let cursor = app.cursor.load(Ordering::Acquire);
    if a["cursor"] == cursor {
        return Ok(json!({"cursor":cursor,"unchanged":true}));
    }
    Ok(
        json!({"cursor":cursor,"runs":live(&db)?,"commands":commands(&db)?,"finished":finished(&db)?}),
    )
}

fn live(db: &Connection) -> Result<Vec<Value>> {
    let mut runs = rows(
        db,
        "SELECT json_object('id',r.id,'thread',r.thread,'title',t.title,'project',t.project,
            'status',r.status,'account',r.account,'revision',r.revision,'started',r.started,
            'wait_for',CASE WHEN r.status='waiting' THEN r.wait_for END,
            'wake_at',CASE WHEN r.status='waiting' THEN r.wake_at END,
            'wait_id',CASE WHEN r.status='waiting' THEN (SELECT max(e.id) FROM events e WHERE e.run=r.id
                AND e.revision=r.revision AND e.kind='status' AND json_extract(e.data,'$.phase')='waiting') END,
            'wait_note',CASE WHEN r.status='waiting' THEN (
                SELECT json_extract(e.data,'$.wait_note') FROM events e WHERE e.run=r.id AND e.revision=r.revision
                AND e.kind='status' AND json_extract(e.data,'$.phase')='waiting' ORDER BY e.id DESC LIMIT 1) END,
            'agents',(SELECT count(*) FROM runs c WHERE c.parent=r.id
                AND c.status IN ('ready','running','paused','waiting')))
         FROM runs r CROSS JOIN threads t ON t.id=r.thread
         WHERE r.status IN ('ready','running','paused','waiting') AND r.parent IS NULL
         ORDER BY +r.rowid",
        [],
    )?;
    for run in &mut runs {
        if let Some(stage) = activity::stage(db, run)? {
            run["stage"] = json!(stage);
        }
        if let Some(line) = doing(db, s(&run["id"]))? {
            run["doing"] = json!(line);
        }
    }
    Ok(runs)
}

/// The newest visible message or tool call of a task and its agents.
fn doing(db: &Connection, run: &str) -> Result<Option<String>> {
    let family = rows(
        db,
        "SELECT json_quote(id) FROM runs WHERE id=?1
         UNION ALL SELECT json_quote(id) FROM runs WHERE parent=?1",
        [run],
    )?;
    let mut latest = db.prepare_cached(
        "SELECT id,CASE WHEN kind='tool'
                THEN coalesce(nullif(json_extract(data,'$.title'),''),text) ELSE text END
         FROM events WHERE run=? AND kind IN ('assistant','commentary','tool') AND trim(text)<>''
         ORDER BY id DESC LIMIT 1",
    )?;
    let mut found: Option<(i64, String)> = None;
    for member in &family {
        let item = latest
            .query_row([s(member)], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        if let Some(item) = item
            && found.as_ref().is_none_or(|old| old.0 < item.0)
        {
            found = Some(item);
        }
    }
    Ok(found.and_then(|(_, text)| {
        let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
        Some(clip(line, 200))
    }))
}

fn commands(db: &Connection) -> Result<Vec<Value>> {
    let threads = rows(
        db,
        "SELECT DISTINCT json_quote(r.thread) FROM jobs j CROSS JOIN runs r ON r.id=j.run
         WHERE j.status IN ('queued','running')",
        [],
    )?;
    let mut commands = vec![];
    for thread in &threads {
        for job in activity::commands(db, thread.as_str())? {
            if !matches!(s(&job["status"]), "queued" | "running") {
                continue;
            }
            let command = job["event"]["data"]["command"]
                .as_str()
                .unwrap_or_else(|| s(&job["title"]));
            commands.push(
                json!({"id":job["id"],"run":job["run"],"thread":thread,"title":job["title"],
                "command":clip(command, 1024),"started":job["started"],
                "controllable":job["controllable"]}),
            );
        }
    }
    commands.sort_by_key(|job| job["started"].as_i64());
    Ok(commands)
}

fn finished(db: &Connection) -> Result<Vec<Value>> {
    rows(
        db,
        "WITH recent AS (
            SELECT rowid AS entry,ended FROM runs
            WHERE +parent IS NULL AND +status IN ('completed','failed','cancelled')
            ORDER BY rowid DESC LIMIT ?1
         ), picked AS (
            SELECT entry,ended FROM recent ORDER BY ended DESC,entry DESC LIMIT ?2
         )
         SELECT json_object('id',r.id,'thread',r.thread,'title',t.title,'project',t.project,
            'status',r.status,'ended',r.ended,
            'result',substr(coalesce((SELECT e.text FROM events e WHERE e.run=r.id
                AND e.kind IN ('assistant','error') ORDER BY e.id DESC LIMIT 1),r.error,''),1,280))
         FROM picked p CROSS JOIN runs r ON r.rowid=p.entry CROSS JOIN threads t ON t.id=r.thread
         ORDER BY p.ended DESC,p.entry DESC",
        params![CANDIDATES, FINISHED],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::setup;

    async fn read(app: &App, args: Value) -> Result<Value> {
        commands::handle(app, "overview", &args, &uuid()).await
    }

    #[tokio::test]
    async fn work_across_chats_is_listed_once() -> Result<()> {
        let (_tmp, app, run) = setup().await?;
        let job = uuid();
        let mut waiting = String::new();
        app.transaction(|db| {
            event(db, &run.id, "commentary", "Reading the notes\nMore", json!({}))?;
            db.execute(
                "INSERT INTO runs(id,thread,parent,root_run,cwd,account,mode,grants,status,started,budget,instructions)
                 SELECT 'child',thread,id,id,cwd,account,mode,grants,'running',started,1,'' FROM runs WHERE id=?",
                [&run.id],
            )?;
            event(db, "child", "tool", "Running a command", json!({"title":"Checking the build"}))?;
            event(db, "child", "internal", "Private", json!({}))?;
            db.execute(
                "INSERT INTO jobs(id,run,revision,args,status,started) VALUES(?,?,1,'{\"op\":\"bash\"}','running',?)",
                params![job, run.id, now()],
            )?;
            event(db, &run.id, "tool", "Running a command",
                json!({"operation_id":job,"op":"bash","command":"cargo test"}))?;
            event(db, &run.id, "commentary", "Latest line", json!({}))?;
            // Finished tasks in many chats, then one that is still waiting.
            for index in 0..40 {
                let thread = chats::create(db, &json!(run.project), &format!("Chat {index}"))?;
                let id = format!("done-{index}");
                db.execute(
                    "INSERT INTO runs(id,thread,root_run,cwd,account,mode,grants,status,started,ended,budget,instructions)
                     VALUES(?1,?2,?1,'/test','test','local','[]','completed',0,?3,1,'')",
                    params![id, s(&thread["id"]), index],
                )?;
                event(db, &id, "assistant", &"é".repeat(400), json!({}))?;
                if index == 0 {
                    waiting = s(&thread["id"]).to_owned();
                }
            }
            db.execute(
                "INSERT INTO runs(id,thread,root_run,cwd,account,mode,grants,status,started,budget,instructions,wait_for,wake_at)
                 VALUES('sleep',?1,'sleep','/test','test','local','[]','waiting',0,1,'','timer',99)",
                [&waiting],
            )?;
            event(db, "sleep", "status", "Waiting",
                json!({"phase":"waiting","wait_note":"Check again"}))
        })?;

        let view = read(&app, json!({})).await?;
        let runs = view["runs"].as_array().unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0]["id"], run.id);
        assert_eq!(runs[0]["agents"], 1);
        assert_eq!(runs[0]["stage"], "preparing");
        assert_eq!(runs[0]["doing"], "Latest line");
        assert_eq!(runs[0]["project"], run.project);
        assert!(runs[0]["wait_for"].is_null() && runs[0]["wait_id"].is_null());
        assert_eq!(runs[1]["stage"], "wait_timer");
        assert_eq!(runs[1]["wake_at"], 99);
        assert_eq!(runs[1]["wait_note"], "Check again");
        assert!(runs[1]["wait_id"].is_i64());
        assert!(runs[1].get("doing").is_none());

        let commands = view["commands"].as_array().unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0]["id"], job);
        assert_eq!(commands[0]["thread"], run.thread);
        assert_eq!(commands[0]["title"], "cargo test");
        assert_eq!(commands[0]["command"], "cargo test");
        assert_eq!(commands[0]["controllable"], true);

        let finished = view["finished"].as_array().unwrap();
        assert_eq!(finished.len(), FINISHED);
        assert_eq!(finished[0]["id"], "done-39");
        assert_eq!(finished[0]["title"], "Chat 39");
        assert_eq!(s(&finished[0]["result"]).chars().count(), 280);

        let cursor = view["cursor"].clone();
        assert_eq!(
            read(&app, json!({"cursor":cursor})).await?,
            json!({"cursor":cursor,"unchanged":true})
        );
        Ok(())
    }
}
