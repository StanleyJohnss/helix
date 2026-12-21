//! Owner approvals. A request becomes a job in state `approval`; the model gets
//! a receipt and continues. On approval the service runs the stored action as
//! that job. Cards exist only in the native UI, which alone sends decisions.
use crate::*;
use policy::{Class, Prepared};

/// Pending requests lapse after an hour so a stale card cannot start work.
const TTL: i64 = 3600;
const ACTIVE: &str = "('ready','running','waiting','paused')";

fn describe(r: &Run, p: &Prepared) -> (String, String) {
    let folder = r.cwd.display();
    match p.class {
        Class::Fetch => (
            format!("Download {} dependencies", if p.args["tool"] == "cargo" { "Rust" } else { "project" }),
            format!("cargo fetch\nin {folder}"),
        ),
        _ => {
            let limit = match p.args["timeout_secs"].as_i64() {
                Some(secs) => format!("\ntime limit {secs} s"),
                None => "\nno time limit".into(),
            };
            (
                "Run a command outside the sandbox".into(),
                format!("{}\n\nin {folder}{limit}", s(&p.args["command"])),
            )
        }
    }
}

pub fn request(app: &App, r: &Run, id: &str, p: Prepared) -> Result<Value> {
    let (title, detail) = describe(r, &p);
    app.transaction(|db| {
        r.check_effect(db)?;
        let at = now();
        db.execute(
            "INSERT INTO approvals(id,run,root_run,revision,class,args,digest,title,detail,status,created,expires)
             VALUES(?,?,?,?,?,?,?,?,?,'pending',?,?)",
            params![id, r.id, r.root_run, r.revision, p.class.name(), p.args.to_string(),
                p.digest(r), title, detail, at, at + TTL],
        )?;
        db.execute(
            "INSERT INTO jobs(id,run,revision,args,status,started) VALUES(?,?,?,?,'approval',?)",
            params![id, r.id, r.revision, p.args.to_string(), at],
        )?;
        event(
            db,
            &r.id,
            "job",
            "Waiting for approval",
            json!({"job":id,"tool":p.args["op"],"status":"awaiting_approval","title":title}),
        )?;
        Ok(())
    })?;
    Ok(json!({
        "job":id,"status":"awaiting_approval","executed":false,
        "note":"The owner must approve this in Helix. Continue independent work, then use wait with for:'job:ID'. A denial or expiry also completes the job."
    }))
}

/// Close a request that will never run and wake whoever waits on its job.
fn close(db: &Connection, run: &str, id: &str, status: &str, message: &str) -> Result<()> {
    db.execute(
        "UPDATE approvals SET status=?,decided=? WHERE id=? AND status='pending'",
        params![status, now(), id],
    )?;
    let data = json!({"job":id,"status":"failed","error":message,"executed":false});
    let changed = db.execute(
        "UPDATE jobs SET status='failed',result=?,args='{}' WHERE id=? AND status='approval'",
        params![data.to_string(), id],
    )?;
    if changed == 1 {
        event(db, run, "job", message, data.clone())?;
        notify(db, run, &format!("job:{id}"), "job", &data)?;
    }
    Ok(())
}

pub async fn decide(app: &App, a: &Value) -> Result<Value> {
    let id = required(a, "id")?;
    let decision = required(a, "decision")?;
    ensure!(
        matches!(decision, "deny" | "once" | "task"),
        "Unknown decision"
    );
    let outcome = app.transaction(|db| {
        let row = find(
            db,
            &format!(
                "SELECT json_object('run',a.run,'class',a.class,'expired',a.expires<=?2,'paused',r.status='paused',
                   'current',a.revision=r.revision AND r.status IN {ACTIVE})
                 FROM approvals a JOIN runs r ON r.id=a.run WHERE a.id=?1 AND a.status='pending'"
            ),
            params![id, now()],
        )?
        .context("This request was already decided")?;
        let row: Value = serde_json::from_str(&row)?;
        let run = s(&row["run"]).to_owned();
        if row["expired"] == 1 {
            close(db, &run, id, "expired", "The approval request expired")?;
            return Ok(Err("This request expired"));
        }
        if row["paused"] == 1 {
            return Ok(Err("Resume the task before deciding"));
        }
        if row["current"] != 1 {
            close(db, &run, id, "revoked", "The task changed before approval")?;
            return Ok(Err("The task changed before approval"));
        }
        ensure!(
            decision != "task" || row["class"] == "fetch",
            "This action can only be approved once"
        );
        db.execute(
            "INSERT INTO audit(at,run,call,tool,class,decision,via) VALUES(?,?,?,'workspace',?,?,'owner')",
            params![now(), run, id, s(&row["class"]), decision],
        )?;
        if decision == "deny" {
            close(db, &run, id, "denied", "The owner denied this action")?;
            return Ok(Ok(false));
        }
        db.execute(
            "UPDATE approvals SET status='approved',scope=?,decided=? WHERE id=? AND status='pending'",
            params![decision, now(), id],
        )?;
        db.execute(
            "UPDATE jobs SET status='queued' WHERE id=? AND status='approval'",
            [id],
        )?;
        Ok(Ok(true))
    })?;
    match outcome {
        Err(message) => bail!(message),
        Ok(true) => tools::start_approved(app, id)?,
        Ok(false) => {}
    }
    app.dispatch.notify_one();
    Ok(json!({}))
}

/// An approved request that cannot start fails its job instead of hanging.
pub fn abandon(db: &Connection, id: &str, reason: &str) -> Result<()> {
    db.execute(
        "UPDATE approvals SET status='revoked' WHERE id=? AND status='approved'",
        [id],
    )?;
    let Some(run) = find(db, "SELECT run FROM jobs WHERE id=? AND status='queued'", [id])? else {
        return Ok(());
    };
    let data = json!({"job":id,"status":"failed","error":clip(reason, 512),"executed":false});
    db.execute(
        "UPDATE jobs SET status='failed',result=?,args='{}' WHERE id=?",
        params![data.to_string(), id],
    )?;
    event(db, &run, "job", "Approved job could not start", data.clone())?;
    notify(db, &run, &format!("job:{id}"), "job", &data)
}

/// Expire stale requests. Runs on each snapshot while the app is open.
pub fn sweep(app: &App) -> Result<()> {
    let stale = rows(
        &app.db.lock(),
        "SELECT json_array(run,id) FROM approvals WHERE status='pending' AND expires<=?",
        [now()],
    )?;
    if stale.is_empty() {
        return Ok(());
    }
    app.transaction(|db| {
        for row in &stale {
            close(db, s(&row[0]), s(&row[1]), "expired", "The approval request expired")?;
        }
        Ok(())
    })?;
    app.dispatch.notify_one();
    Ok(())
}

/// Pending requests for the native cards, across all chats like questions.
pub fn pending(db: &Connection) -> Result<Vec<Value>> {
    rows(
        db,
        &format!(
            "SELECT json_object('id',a.id,'run',a.run,'thread',r.thread,'status',a.status,'class',a.class,
               'title',a.title,'detail',a.detail,
               'scopes',json(CASE a.class WHEN 'fetch' THEN '[\"once\",\"task\"]' ELSE '[\"once\"]' END),
               'created',a.created,'expires',a.expires)
             FROM approvals a JOIN runs r ON r.id=a.run
             WHERE a.status='pending' AND a.revision=r.revision AND r.status IN {ACTIVE}
             ORDER BY a.created"
        ),
        [],
    )
}

/// A run that ends or changes revokes its open requests.
pub fn revoke(db: &Connection, run: &str) -> Result<()> {
    db.execute(
        "UPDATE approvals SET status='revoked',decided=? WHERE run=? AND status IN ('pending','approved')",
        params![now(), run],
    )?;
    db.execute(
        "UPDATE jobs SET status='cancelled',args='{}' WHERE run=? AND status='approval'",
        [run],
    )?;
    Ok(())
}
