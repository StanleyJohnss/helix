//! Per-request read volume. Keep run-local fingerprints across service restarts.
use crate::*;
use rusqlite::OptionalExtension;
use serde::Serialize;

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS completed_model_requests ON requests(run,revision)
             WHERE kind='model' AND status='completed';
         CREATE TABLE IF NOT EXISTS truncated_previews(
            source TEXT PRIMARY KEY REFERENCES memory_blocks(id) ON DELETE CASCADE
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS read_targets(
            run TEXT REFERENCES runs(id) ON DELETE CASCADE, digest BLOB,
            PRIMARY KEY(run,digest)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS read_samples(
            request_id TEXT PRIMARY KEY REFERENCES requests(id) ON DELETE CASCADE,
            truncated_reads INTEGER NOT NULL, truncated_recalls INTEGER NOT NULL,
            ccm_full INTEGER NOT NULL, repeated_sources INTEGER NOT NULL,
            repeated_files INTEGER NOT NULL, rereads INTEGER NOT NULL,
            reread_turns INTEGER NOT NULL DEFAULT 0, reread_input_tokens INTEGER
         );",
    )?;
    Ok(())
}

#[derive(Clone, Default, Serialize)]
pub(crate) struct Counts {
    truncated_reads: u64,
    truncated_recalls: u64,
    ccm_full: u64,
    repeated_sources: u64,
    repeated_files: u64,
    rereads: u64,
    reread_turns: u64,
    reread_input_tokens: Option<u64>,
}

fn repeated(db: &Connection, run: &str, target: &[u8]) -> Result<bool> {
    let digest = Sha256::new()
        .chain_update(run)
        .chain_update(target)
        .finalize();
    Ok(db
        .prepare_cached("INSERT OR IGNORE INTO read_targets VALUES(?,?)")?
        .execute(params![run, &digest[..]])?
        == 0)
}

pub struct Command {
    paths: Vec<PathBuf>,
    full: bool,
}

impl Command {
    pub fn inspect(r: &Run, args: &Value) -> Self {
        let paths = if args["op"] == "bash" {
            workflow::read_paths(s(&args["command"]), &r.cwd)
        } else {
            Vec::new()
        };
        Self {
            paths,
            full: sources::full_preview(args),
        }
    }

    // Record whether selection shortened the archived command. The timeline
    // may still display a complete result for an output shortened by CCM.
    pub fn record(
        self,
        db: &Connection,
        app: &Service,
        r: &Run,
        id: &str,
        data: &Value,
        selected: bool,
    ) -> Result<()> {
        if (selected || data["preview_truncated"] == true)
            && let Some(source) = data["source_id"].as_str()
        {
            db.execute(
                "INSERT OR IGNORE INTO truncated_previews VALUES(?)",
                [source],
            )?;
        }
        let mut counts = Counts {
            ccm_full: self.full.into(),
            ..Counts::default()
        };
        if data["ok"] == true {
            for path in self.paths {
                counts.repeated_files +=
                    u64::from(repeated(db, &r.id, path.as_os_str().as_encoded_bytes())?);
            }
        }
        counts.record(db, app, id)
    }
}

pub fn memory(
    db: &Connection,
    app: &Service,
    r: &Run,
    id: &str,
    op: &str,
    source: &str,
) -> Result<()> {
    let shortened: bool = db
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM truncated_previews WHERE source=?)")?
        .query_row([source], |row| row.get(0))?;
    Counts {
        repeated_sources: repeated(db, &r.id, source.as_bytes())?.into(),
        truncated_reads: (shortened && op == "read").into(),
        truncated_recalls: (shortened && op == "recall").into(),
        ..Counts::default()
    }
    .record(db, app, id)
}

impl Counts {
    fn record(mut self, db: &Connection, app: &Service, call: &str) -> Result<()> {
        self.rereads = u64::from(
            self.repeated_files
                + self.repeated_sources
                + self.truncated_reads
                + self.truncated_recalls
                > 0,
        );
        if self.rereads == 0 && self.ccm_full == 0 {
            return Ok(());
        }
        // Code Mode callbacks are tools, not additional model decisions.
        let Some(turn) = find(
            db,
            "WITH RECURSIVE owners(turn) AS (
                SELECT turn FROM calls WHERE id=? UNION
                SELECT c.turn FROM calls c JOIN owners o ON c.id=substr(o.turn,6) WHERE o.turn LIKE 'code:%'
             ) SELECT q.id FROM owners JOIN requests q ON q.id=owners.turn WHERE q.kind='model'",
            [call],
        )? else {
            return Ok(());
        };
        db.prepare_cached(
            "INSERT INTO read_samples(request_id,truncated_reads,truncated_recalls,ccm_full,
                repeated_sources,repeated_files,rereads)
            VALUES(?,?,?,?,?,?,?)
            ON CONFLICT(request_id) DO UPDATE SET
               truncated_reads=truncated_reads+excluded.truncated_reads,
               truncated_recalls=truncated_recalls+excluded.truncated_recalls,
               ccm_full=ccm_full+excluded.ccm_full,
               repeated_sources=repeated_sources+excluded.repeated_sources,
               repeated_files=repeated_files+excluded.repeated_files,
               rereads=rereads+excluded.rereads",
        )?
        .execute(params![
            turn,
            self.truncated_reads,
            self.truncated_recalls,
            self.ccm_full,
            self.repeated_sources,
            self.repeated_files,
            self.rereads
        ])?;
        publish(db, app, &turn)
    }
}

/// A model response may contain several calls. Attribute its next completed
/// request once, skipping research, failed retries and superseded revisions.
/// The full input is an upper bound when a turn also did unrelated work.
pub fn charge(
    db: &Connection,
    app: &Service,
    r: &Run,
    next: &str,
    input: Option<i64>,
) -> Result<()> {
    let turn = db.prepare_cached(
        "UPDATE read_samples SET reread_turns=1,reread_input_tokens=?1
         WHERE rereads>0 AND reread_turns=0 AND request_id=(
             SELECT id FROM requests WHERE run=?2 AND revision=?3 AND kind='model' AND status='completed'
             AND rowid<(SELECT rowid FROM requests WHERE id=?4) ORDER BY rowid DESC LIMIT 1
         ) RETURNING request_id",
    )?.query_row(params![input,r.id,r.revision,next], |row|row.get::<_,String>(0)).optional()?;
    if let Some(turn) = turn {
        publish(db, app, &turn)?;
    }
    Ok(())
}

fn publish(db: &Connection, app: &Service, turn: &str) -> Result<()> {
    let counts = db
        .prepare_cached(
            "SELECT truncated_reads,truncated_recalls,ccm_full,repeated_sources,repeated_files,
                    rereads,reread_turns,reread_input_tokens FROM read_samples WHERE request_id=?",
        )?
        .query_row([turn], |row| {
            Ok(Counts {
                truncated_reads: row.get(0)?,
                truncated_recalls: row.get(1)?,
                ccm_full: row.get(2)?,
                repeated_sources: row.get(3)?,
                repeated_files: row.get(4)?,
                rereads: row.get(5)?,
                reread_turns: row.get(6)?,
                reread_input_tokens: row.get(7)?,
            })
        })?;
    app.diagnostics.turns.reads(turn, counts);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_batch_of_rereads_costs_one_following_request_even_after_restart() -> Result<()> {
        let (tmp, app, run) = crate::tests::setup().await?;
        let first = uuid();
        let batch = uuid();
        let insert = |db: &Connection, turn: &str, kind: &str| -> Result<()> {
            db.execute("INSERT INTO requests(id,run,revision,kind,started_ms,status) VALUES(?,?,1,?,1,'completed')", params![turn,run.id,kind])?;
            Ok(())
        };
        let call = |db: &Connection, turn: &str| -> Result<String> {
            let id = uuid();
            db.execute("INSERT INTO calls(id,run,turn,call_id,name,args,revision,status) VALUES(?1,?2,?3,?1,'workspace','{}',1,'done')", params![id,run.id,turn])?;
            Ok(id)
        };
        let source = app.transaction(|db| {
            insert(db, &first, "model")?;
            let id = call(db, &first)?;
            let source =
                run.history(db, &app.root)
                    .archive_bytes(&id, b"original", "bash", false)?;
            Command::inspect(&run, &json!({"op":"bash","command":"cat src/lib.rs"})).record(
                db,
                &app,
                &run,
                &id,
                &json!({"source_id":source,"ok":true}),
                true,
            )?;
            Ok(source)
        })?;
        drop(app);
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        let stop = CancellationToken::new();
        drop(
            app.diagnostics
                .turns
                .start(&run.id, &batch, false, true, &stop),
        );
        app.transaction(|db| {
            db.execute("UPDATE runs SET status='running' WHERE id=?", [&run.id])?;
            insert(db, &batch, "model")
        })?;
        for op in ["read", "recall"] {
            let id = app.transaction(|db| call(db, &batch))?;
            let data = tools::execute(
                &app,
                &run,
                &id,
                "memory",
                json!({"op": op, "source_id": source}),
                &stop,
            )
            .await?;
            assert_eq!(data["text"], "original");
        }
        app.transaction(|db| {
            let callback = format!("code:{}", call(db, &batch)?);
            let cmd = json!({
                "op":"bash",
                "command":"sed -n '1,5p' ./src/lib.rs; head -n 5 src/lib.rs # CCM_FULL"
            });
            let id = call(db, &callback)?;
            Command::inspect(&run, &cmd).record(db, &app, &run, &id, &json!({"ok":true}), false)?;
            insert(db, &uuid(), "search")?;
            for n in [3700, 5900] {
                let turn = uuid();
                insert(db, &turn, "model")?;
                charge(db, &app, &run, &turn, Some(n))?;
            }
            let rows = db.query_row("SELECT count(*) FROM read_samples", [], |row| {
                row.get::<_, usize>(0)
            })?;
            assert_eq!(rows, 1);
            Ok(())
        })?;
        assert_eq!(
            app.diagnostics.turns.snapshot()[0]["reads"],
            json!({
                "truncated_reads":1,"truncated_recalls":1,"repeated_sources":1,"repeated_files":2,
                "ccm_full":1,"rereads":3,"reread_turns":1,"reread_input_tokens":3700
            })
        );
        Ok(())
    }
}
