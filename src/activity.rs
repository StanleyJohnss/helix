//! The activity popover must stay useful when its original events are outside
//! the current history page. Keep every active item and a bounded recent list.
use crate::*;

const RECENT: usize = 20;

pub fn subagents(db: &Connection, thread: Option<&str>) -> Result<Vec<Value>> {
    rows(
        db,
        "WITH picked AS (
             SELECT rowid AS entry, status IN ('ready','running','paused','waiting') AS live,
                    row_number() OVER (
                        PARTITION BY status IN ('ready','running','paused','waiting') ORDER BY rowid DESC
                    ) AS position
             FROM runs WHERE thread=?1 AND parent IS NOT NULL
         )
         SELECT json_object(
             'id',r.id,'run',r.id,'parent',r.parent,'status',r.status,'started',r.started,'ended',r.ended,
             'title',coalesce(substr(e.text,1,192),'Subagent'),
             'summary',coalesce(substr(r.error,1,1025),(
                 SELECT substr(text,1,1025) FROM events WHERE run=r.id AND kind='assistant'
                 ORDER BY id DESC LIMIT 1)),
             'event',json_object('id',e.id,'run',r.id,'at',r.started,'kind','activity',
                 'text',substr(e.text,1,2049),'data',json_object('tool','agent','parent',r.parent)))
         FROM picked p JOIN runs r ON r.rowid=p.entry
         LEFT JOIN events e ON e.id=(
             SELECT id FROM events WHERE run=r.id AND kind='activity'
             AND json_extract(data,'$.tool')='agent' ORDER BY id LIMIT 1
         )
         WHERE p.live OR p.position<=?2 ORDER BY p.live DESC,p.entry DESC",
        params![thread, RECENT],
    )
}

pub fn commands(db: &Connection, thread: Option<&str>) -> Result<Vec<Value>> {
    // Only read the command already redacted for display. Raw arguments can
    // contain input, environment settings and other material outside the UI.
    let mut items = rows(
        db,
        "WITH picked AS (
            SELECT j.rowid AS entry, j.status IN ('queued','running') AS live,
                   row_number() OVER (
                       PARTITION BY j.status IN ('queued','running') ORDER BY j.rowid DESC
                   ) AS position
            FROM runs r JOIN jobs j ON j.run=r.id WHERE r.thread=?1
        )
        SELECT json_object(
            'id',j.id,'run',j.run,'status',j.status,'started',j.started,
            'interactive',json(iif(j.status='running' AND json_extract(j.args,'$.interactive')=1,'true','false')),
            'controllable',json(iif(j.status='running' AND json_extract(j.args,'$.op') IN ('bash','code'),'true','false')),
            'event',json_object('id',e.id,'run',j.run,'at',j.started,'kind','job',
                'text',coalesce(e.text,'Background command'),
                'data',json_object('job',j.id,'operation_id',j.id,'tool','workspace',
                    'op',json_extract(e.data,'$.op'),
                    'command',json_extract(e.data,'$.command'),
                    'command_source',json_extract(e.data,'$.command_source'),
                    'output',substr(coalesce(json_extract(j.result,'$.preview'),json_extract(j.result,'$.output')),1,1024),
                    'error',substr(json_extract(j.result,'$.error'),1,1024),
                    'source_id',json_extract(j.result,'$.source_id'),
                    'exit_code',json_extract(j.result,'$.exit_code'),
                    'duration_ms',json_extract(j.result,'$.duration_ms'))))
        FROM picked p JOIN jobs j ON j.rowid=p.entry
        LEFT JOIN events e ON e.kind='tool' AND e.run=j.run AND json_extract(e.data,'$.operation_id')=j.id
        WHERE p.live OR p.position<=?2 ORDER BY p.live DESC,p.entry DESC",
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
