//! The model gets a receipt for a job in state `approval` and continues.
//! The owner can decide on the Mac or a paired phone. The service runs
//! the stored action as that job only after a current decision.
use crate::*;
use helix_worker::FetchPlan;
use policy::Prepared;

/// Pending requests lapse after an hour so a stale card cannot start work.
const TTL: i64 = 3600;
const ACTIVE: &str = "('ready','running','waiting','paused')";

/// Open cards per task tree. More would train the owner to click through.
const MAX_OPEN: i64 = 3;

/// Show characters that could hide or reorder text on the card as codes.
pub fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let hidden = (c.is_control() && c != '\n')
            || (c.is_whitespace() && !matches!(c, ' ' | '\n'))
            || matches!(c,
                '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
                | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e0fff}');
        if hidden {
            out.push_str(&format!("\\u{{{:x}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

fn describe(app: &Service, r: &Run, p: &Prepared, plan: &FetchPlan) -> (String, String) {
    let mut text = format!(
        "cargo fetch{} from crates.io\n",
        if plan.locked { " --locked" } else { "" }
    );
    let mut list = |title: &str, items: Vec<String>| {
        if !items.is_empty() {
            text.push_str(&format!(
                "\n{title} ({}):\n  {}\n",
                items.len(),
                items.join("\n  ")
            ));
        }
    };
    let name = |(name, version): &(String, String)| format!("{name} {version}");
    list(
        "Not in Cargo.lock yet, cargo picks the versions and their dependencies",
        plan.unresolved.iter().map(name).collect(),
    );
    // Compare with the state the working copy started from. Tasks cannot
    // write that folder, unlike anything in the copy itself.
    match copies::base(app, &r.cwd).map(|base| helix_worker::locked_packages(&base)) {
        Some(Ok(known)) => {
            let (old, new): (Vec<_>, Vec<_>) =
                plan.packages.iter().partition(|p| known.contains(p));
            list("New in this project", new.into_iter().map(name).collect());
            list(
                "Already used by this project",
                old.into_iter().map(name).collect(),
            );
        }
        _ => list("Packages", plan.packages.iter().map(name).collect()),
    }
    if p.args["update"] == true {
        text.push_str("\nCargo may also change versions in Cargo.lock.\n");
    }
    ("Download Rust dependencies".into(), visible(&text))
}

pub fn request(app: &App, r: &Run, id: &str, p: Prepared, plan: &FetchPlan) -> Result<Value> {
    let (title, detail) = describe(app, r, &p, plan);
    app.transaction(|db| {
        r.check_effect(db)?;
        let open: i64 = db.query_row(
            "SELECT count(*) FROM approvals WHERE root_run=? AND status='pending'",
            [&r.root_run],
            |row| row.get(0),
        )?;
        ensure!(
            open < MAX_OPEN,
            "Too many requests are waiting for the owner. Wait for a decision before asking again."
        );
        let at = now();
        db.execute(
            "INSERT INTO approvals(id,run,root_run,revision,class,args,digest,title,detail,status,created,expires)
             VALUES(?,?,?,?,?,?,?,?,?,'pending',?,?)",
            params![id, r.id, r.root_run, r.revision, p.class.name(), p.args.to_string(),
                p.digest(r), title, detail, at, at + TTL],
        )?;
        db.execute(
            "INSERT INTO jobs(id,run,revision,args,status,started,fork) VALUES(?,?,?,?,'approval',?,?)",
            params![id, r.id, r.revision, p.args.to_string(), at, r.fork],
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
        "UPDATE approvals SET status=?,decided=?,args='{}',detail='' WHERE id=? AND status='pending'",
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
                "SELECT json_object('run',a.run,'thread',r.thread,'class',a.class,'expired',a.expires<=?2,'paused',r.status='paused',
                   'current',a.revision=r.revision AND r.status IN {ACTIVE})
                 FROM approvals a JOIN runs r ON r.id=a.run WHERE a.id=?1 AND a.status='pending'"
            ),
            params![id, now()],
        )?
        .context("This request was already decided")?;
        let row: Value = serde_json::from_str(&row)?;
        let run = s(&row["run"]).to_owned();
        ensure!(
            a.get("thread").is_none_or(|t| t == &row["thread"])
                && a.get("run").is_none_or(|r| r == &row["run"]),
            "This request belongs to a different task."
        );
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
        "UPDATE approvals SET status='revoked',args='{}',detail='' WHERE id=? AND status='approved'",
        [id],
    )?;
    let Some(run) = find(
        db,
        "SELECT run FROM jobs WHERE id=? AND status='queued'",
        [id],
    )?
    else {
        return Ok(());
    };
    let data = json!({"job":id,"status":"failed","error":clip(reason, 512),"executed":false});
    db.execute(
        "UPDATE jobs SET status='failed',result=?,args='{}' WHERE id=?",
        params![data.to_string(), id],
    )?;
    event(
        db,
        &run,
        "job",
        "Approved job could not start",
        data.clone(),
    )?;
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
            close(
                db,
                s(&row[0]),
                s(&row[1]),
                "expired",
                "The approval request expired",
            )?;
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

/// A run that ends or changes revokes its open requests and its grants.
pub fn revoke(db: &Connection, run: &str) -> Result<()> {
    end(db, "run=?1 OR root_run=?1", run)
}

/// Ending trust or changing it moves the project to another folder, so
/// earlier decisions no longer describe what would run.
pub fn revoke_project(db: &Connection, project: &str) -> Result<()> {
    let scope =
        "run IN (SELECT r.id FROM runs r JOIN threads t ON t.id=r.thread WHERE t.project=?1)";
    // The tasks go on, so one that waits for an answer must hear about it.
    for row in rows(
        db,
        &format!("SELECT json_array(run,id) FROM approvals WHERE status='pending' AND {scope}"),
        [project],
    )? {
        close(
            db,
            s(&row[0]),
            s(&row[1]),
            "revoked",
            "The project's trust changed. Ask again if this is still needed.",
        )?;
    }
    end(db, scope, project)
}

fn end(db: &Connection, scope: &str, id: &str) -> Result<()> {
    for row in rows(
        db,
        &format!("SELECT json_array(run,id) FROM approvals WHERE status='pending' AND ({scope})"),
        [id],
    )? {
        // The task that asked is changing, so there is nobody to notify.
        db.execute(
            "UPDATE jobs SET status='cancelled',args='{}' WHERE id=? AND status='approval'",
            [s(&row[1])],
        )?;
    }
    db.execute(
        &format!(
            "UPDATE approvals SET status='revoked',decided=?2,args='{{}}',detail=''
             WHERE (status IN ('pending','approved') OR (status='consumed' AND scope='task')) AND ({scope})"
        ),
        params![id, now()],
    )?;
    Ok(())
}

/// Grants end with the service. Requests from versions that asked with other
/// terms, such as commands outside the sandbox, are closed as well.
pub fn recover(db: &Connection) -> Result<()> {
    db.execute(
        "UPDATE approvals SET status='expired',args='{}',detail=''
         WHERE status='approved' OR (status='consumed' AND scope='task')",
        [],
    )?;
    for row in rows(
        db,
        "SELECT json_array(run,id) FROM approvals WHERE status='pending'
           AND (class<>'fetch' OR json_extract(args,'$.graph') IS NULL)",
        [],
    )? {
        close(
            db,
            s(&row[0]),
            s(&row[1]),
            "revoked",
            "Helix no longer accepts this kind of request",
        )?;
    }
    // Earlier versions kept the text of finished requests.
    db.execute(
        "UPDATE approvals SET args='{}',detail='' WHERE status<>'pending' AND (args<>'{}' OR detail<>'')",
        [],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::visible;

    #[test]
    fn hidden_characters_are_shown_as_codes() {
        assert_eq!(
            visible("cargo fetch\nв папке 日本"),
            "cargo fetch\nв папке 日本"
        );
        assert_eq!(
            visible("a\u{202e}b\u{200b}c\rd\u{1b}e\u{a0}f\u{e0041}g"),
            "a\\u{202e}b\\u{200b}c\\u{d}d\\u{1b}e\\u{a0}f\\u{e0041}g"
        );
    }
}
