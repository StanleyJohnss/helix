//! The activity panel must stay useful when its original events are outside
//! the current history page. Keep every active item and a bounded recent list.
use crate::*;

const RECENT: usize = 20;
const TRANSCRIPT_EVENTS: usize = 64;
const TRANSCRIPT_BYTES: usize = 1024 * 1024;

/// Thinking includes time to first token. Title requests have no visible stage.
pub fn stage(db: &Connection, run: &Value) -> Result<Option<String>> {
    let sql = match s(&run["status"]) {
        "ready" => return Ok(Some("queued".into())),
        "paused" => return Ok(Some("paused".into())),
        "running" =>
            "SELECT coalesce(
                (SELECT coalesce(stage,CASE kind WHEN 'model' THEN 'thinking' ELSE kind END)
                 FROM requests WHERE run=?1 AND revision=?2
                 AND status='pending' AND kind IN ('search','model') ORDER BY rowid DESC LIMIT 1),
                (SELECT CASE name WHEN 'agent' THEN 'agent' WHEN 'workspace' THEN 'command'
                        WHEN 'research' THEN 'search' ELSE 'tool' END
                 FROM calls WHERE run=?1 AND revision=?2 AND status='executing' LIMIT 1),
                'preparing')",
        "waiting" =>
            "SELECT CASE
                WHEN wait_for='interface' THEN 'wait_interface'
                WHEN wait_for='timer' THEN 'wait_timer'
                WHEN wait_for='child' OR wait_for LIKE 'child:%' THEN 'wait_agent'
                WHEN wait_for='job' OR wait_for LIKE 'job:%' THEN
                    (SELECT CASE
                        WHEN max(json_extract(j.args,'$.op')='wait_file') THEN 'wait_file' ELSE 'wait_job' END
                     FROM jobs j WHERE j.run=?1 AND j.revision=?2 AND j.status IN ('queued','running')
                        AND (wait_for='job' OR wait_for='job:'||j.id))
                WHEN EXISTS(SELECT 1 FROM questions q WHERE q.run=?1 AND q.revision=?2
                            AND q.status='open') THEN 'wait_answer'
                WHEN wake_at IS NOT NULL THEN 'wait_timer'
                ELSE 'waiting' END FROM runs WHERE id=?1",
        _ => return Ok(None),
    };
    Ok(Some(db.prepare_cached(sql)?.query_row(
        params![s(&run["id"]), run["revision"].as_i64()],
        |row| row.get(0),
    )?))
}

pub fn subagents(db: &Connection, thread: Option<&str>) -> Result<Vec<Value>> {
    rows(
        db,
        "WITH recent AS (
             SELECT rowid AS entry FROM runs WHERE thread=?1 AND parent IS NOT NULL
               AND status NOT IN ('ready','running','paused','waiting')
             ORDER BY rowid DESC LIMIT ?2
         ), picked AS (
             SELECT rowid AS entry, 1 AS live FROM runs WHERE thread=?1 AND parent IS NOT NULL
               AND status IN ('ready','running','paused','waiting')
             UNION ALL SELECT entry, 0 FROM recent
         )
         SELECT json_object(
             'id',r.id,'run',r.id,'parent',r.parent,'status',r.status,'started',r.started,'ended',r.ended,
             'timeline',(SELECT t.id||'/'||coalesce(edit.cursor,0) FROM events t
                 LEFT JOIN event_edits edit ON edit.event=t.id
                 WHERE t.run=r.id ORDER BY t.id DESC LIMIT 1),
             'name',json_extract(e.data,'$.name'),
             'title',coalesce(nullif(trim(json_extract(e.data,'$.title')),''),substr(e.text,1,192),'Subagent'),
             'summary',coalesce(substr(r.error,1,1025),(
                 SELECT substr(text,1,1025) FROM live_events WHERE run=r.id AND kind='assistant'
                 ORDER BY id DESC LIMIT 1)),
             'event',json_object('id',e.id,'run',r.id,'at',r.started,'kind','activity',
                 'text',e.text,'data',json_object('tool','agent','parent',r.parent,'type',json_extract(e.data,'$.type'),
                     'name',json_extract(e.data,'$.name'),'title',json_extract(e.data,'$.title'))))
         FROM picked p JOIN runs r ON r.rowid=p.entry
         LEFT JOIN events e ON e.id=(
             SELECT id FROM events WHERE run=r.id AND kind='activity'
             AND json_extract(data,'$.tool')='agent' ORDER BY id LIMIT 1
         )
         ORDER BY p.live DESC,p.entry DESC",
        params![thread, RECENT],
    )
}

/// Only the user-facing events of the child belong in its transcript. Never
/// read a model request, private notes, raw tool inputs or a sibling's events.
pub fn transcript(db: &Connection, args: &Value) -> Result<Value> {
    let thread = required(args, "thread")?;
    let run = required(args, "run")?;
    let before = args
        .get("before")
        .map(|v| {
            v.as_i64()
                .filter(|id| *id > 0)
                .context("Invalid transcript boundary")
        })
        .transpose()?;
    let allowed: bool = db.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM runs child JOIN runs parent
            ON parent.id=child.parent AND parent.thread=child.thread
            WHERE child.thread=?1 AND child.id=?2 AND
                (?3 IS NULL OR EXISTS(SELECT 1 FROM events WHERE run=?2 AND id=?3))
        )",
        params![thread, run, before],
        |row| row.get(0),
    )?;
    ensure!(
        allowed,
        "This subagent is unavailable in the selected chat."
    );

    let mut statement = db.prepare_cached(
        "SELECT json_object('id',id,'run',run,'at',at,'kind',kind,'text',text,'data',json(data))
         FROM live_events WHERE run=?1 AND id<?2 AND kind IN (
             'activity','user','commentary','assistant','tool','result','job','ask',
             'answer','status','artifact','error','summary'
         ) ORDER BY id DESC LIMIT ?3",
    )?;
    let mut rows = statement.query(params![
        run,
        before.unwrap_or(i64::MAX),
        TRANSCRIPT_EVENTS + 1
    ])?;
    let mut events = vec![];
    let mut bytes = 0;
    let mut earlier = false;
    while let Some(row) = rows.next()? {
        let value = row.get_ref(0)?.as_str()?;
        bytes += value.len() + 1;
        if events.len() == TRANSCRIPT_EVENTS || (bytes > TRANSCRIPT_BYTES && !events.is_empty()) {
            earlier = true;
            break;
        }
        events.push(serde_json::from_str::<Value>(value)?);
    }
    events.reverse();
    let mut page =
        json!({"thread":thread, "run":run, "has_earlier":earlier,"page_events":TRANSCRIPT_EVENTS});
    page["events"] = Value::Array(events);
    Ok(page)
}

pub fn commands(db: &Connection, thread: Option<&str>) -> Result<Vec<Value>> {
    // Only the visible command belongs in the activity list.
    let mut items = rows(
        db,
        "WITH recent AS (
            SELECT j.rowid AS entry FROM runs r JOIN jobs j ON j.run=r.id
            WHERE r.thread=?1 AND j.status NOT IN ('queued','running')
            ORDER BY j.rowid DESC LIMIT ?2
        ), picked AS (
            SELECT j.rowid AS entry, 1 AS live FROM jobs j JOIN runs r ON j.run=r.id
            WHERE r.thread=?1 AND j.status IN ('queued','running')
            UNION ALL SELECT entry, 0 FROM recent
        )
        SELECT json_object(
            'id',j.id,'run',j.run,'status',j.status,'started',j.started,
            'op',coalesce(json_extract(j.args,'$.op'),json_extract(j.result,'$.op'),json_extract(e.data,'$.op')),
            'interactive',json(iif(j.status='running' AND json_extract(j.args,'$.interactive')=1,'true','false')),
            'controllable',json(iif(j.status='running' AND json_extract(j.args,'$.op') IN ('bash','code'),'true','false')),
            'event',json_object('id',e.id,'run',j.run,'at',j.started,'kind','job',
                'text',coalesce(e.text,'Background command'),
                'data',json_object('job',j.id,'operation_id',j.id,'tool','workspace',
                    'op',coalesce(json_extract(e.data,'$.op'),json_extract(j.args,'$.op'),json_extract(j.result,'$.op')),
                    'title',json_extract(e.data,'$.title'),
                    'command',json_extract(e.data,'$.command'),
                    'command_source',json_extract(e.data,'$.command_source'),
                    'output',substr(coalesce(json_extract(j.result,'$.preview'),json_extract(j.result,'$.output')),1,1024),
                    'error',substr(json_extract(j.result,'$.error'),1,1024),
                    'source_id',json_extract(j.result,'$.source_id'),
                    'exit_code',json_extract(j.result,'$.exit_code'),
                    'duration_ms',json_extract(j.result,'$.duration_ms'))))
        FROM picked p JOIN jobs j ON j.rowid=p.entry
        LEFT JOIN events e ON e.kind='tool' AND e.run=j.run AND json_extract(e.data,'$.operation_id')=j.id
        ORDER BY p.live DESC,p.entry DESC",
        params![thread, RECENT],
    )?;
    for item in &mut items {
        let event = &item["event"];
        let data = &event["data"];
        let title = data["command"]
            .as_str()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| s(&event["text"]));
        let summary = data["error"].as_str().unwrap_or_else(|| s(&data["output"]));
        let summary = clip(summary, 256);
        item["title"] = json!(clip(title, 192));
        item["summary"] = json!(summary);
        if let Some(duration) = item["event"]["data"]["duration_ms"].as_i64() {
            item["ended"] = json!(item["started"].as_i64().unwrap_or_default() + duration / 1000);
        }
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_pages_stay_in_the_selected_child_and_chat() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("schema.sql"))?;
        db.execute_batch(include_str!("migration_002.sql"))?;
        db.execute_batch("CREATE TEMP VIEW live_events AS SELECT * FROM events")?;
        db.execute_batch(
            "INSERT INTO projects VALUES('p','Example','/test',0);
             INSERT INTO threads VALUES('a','p','One',0),('b','p','Two',0);
             INSERT INTO runs(id,thread,parent,root_run,cwd,account,mode,grants,status,started,budget,instructions)
             VALUES ('lead','a',NULL,'lead','/test','test','local','[]','completed',0,1,''),
                    ('left','a','lead','lead','/test','test','local','[]','completed',0,1,''),
                    ('right','a','lead','lead','/test','test','local','[]','completed',0,1,'');",
        )?;
        event(
            &db,
            "left",
            "activity",
            "Assignment",
            json!({"tool":"agent"}),
        )?;
        event(&db, "right", "assistant", "Sibling only", json!({}))?;
        let other = db.last_insert_rowid();
        for index in 0..TRANSCRIPT_EVENTS {
            event(&db, "left", "commentary", &index.to_string(), json!({}))?;
        }
        event(&db, "left", "internal", "Private", json!({}))?;
        let args = json!({"thread":"a","run":"left"});
        let latest = transcript(&db, &args)?;
        assert_eq!(latest["has_earlier"], true);
        assert_eq!(
            latest["events"].as_array().unwrap().len(),
            TRANSCRIPT_EVENTS
        );
        assert_eq!(latest["events"][0]["text"], "0");
        let before = latest["events"][0]["id"].clone();
        let older = transcript(&db, &json!({"thread":"a","run":"left","before":before}))?;
        assert_eq!(older["has_earlier"], false);
        assert_eq!(older["events"].as_array().unwrap().len(), 1);
        assert_eq!(older["events"][0]["text"], "Assignment");
        for denied in [
            json!({"thread":"b","run":"left"}),
            json!({"thread":"a","run":"lead"}),
            json!({"thread":"a","run":"left","before":other}),
        ] {
            assert!(transcript(&db, &denied).is_err());
        }
        Ok(())
    }
}
