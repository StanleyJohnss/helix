//! Open real, closed history files. The two v7 branches had different
//! schemas, so a user_version override alone cannot reproduce either one.
use super::*;
use helix_memory::Memory;

const SCHEMA: [&str; 10] = [
    include_str!("../schema.sql"),
    include_str!("../migration_002.sql"),
    include_str!("../migration_003.sql"),
    include_str!("../migration_004.sql"),
    include_str!("../migration_005.sql"),
    include_str!("../migration_006.sql"),
    include_str!("../migration_007.sql"),
    include_str!("../migration_008.sql"),
    include_str!("../migration_009.sql"),
    include_str!("../migration_010.sql"),
];

#[derive(Clone, Copy, Debug)]
struct History {
    version: usize,
    workspace_seven: bool,
}

impl History {
    fn snapshots(self) -> bool {
        self.workspace_seven || self.version >= 9
    }

    fn seed(self, db: &Connection, root: &Path) -> Result<String> {
        let v = self.version;
        db.execute_batch("PRAGMA foreign_keys=ON")?;
        // The memory and calendar stores have their own unnumbered upgrades.
        // v10 already requires the archive indexes' source tables.
        for migration in &SCHEMA[..v.min(6)] {
            db.execute_batch(migration)?;
        }
        helix_memory::init(db)?;
        helix_calendar::init(db)?;
        if self.workspace_seven {
            db.execute_batch(include_str!("../migration_009.sql"))?;
            db.execute_batch("PRAGMA user_version=7")?;
        } else if v >= 7 {
            for migration in &SCHEMA[6..v] {
                db.execute_batch(migration)?;
            }
        }
        db.execute_batch(
            r#"INSERT INTO projects VALUES('p','Orbit','/Projects/Orbit',1704099600);
            INSERT INTO threads(id,project,title,updated) VALUES
                ('t','p','Launch report',1704099900),('next','p','Draft notes',1704100000);
            INSERT INTO runs(id,thread,parent,root_run,cwd,account,mode,grants,status,started,ended,budget,instructions,scheduled)
                VALUES('r','t',NULL,'r','/Projects/Orbit','fixture','local','[]','completed',1704099600,1704099900,4,'Check the build',1),
                      ('child','t','r','r','/Projects/Orbit','fixture','local','[]','completed',1704099620,1704099700,1,'Inspect CI',0),
                      ('live','next',NULL,'live','/Projects/Orbit','fixture','local','[]','ready',1704100000,NULL,4,'Continue',0);
            INSERT INTO questions(id,run,revision,items,status,answers)
                VALUES('q','r',1,'[{"id":"scope","title":"Which build?"}]','answered','{"scope":"124"}');
            INSERT INTO jobs(id,run,revision,args,status,result,started)
                VALUES('j','r',1,'{"op":"bash","command":"pwd"}','completed','{"ok":true,"preview":"/Projects/Orbit"}',1704099700);"#,
        )?;
        let source = Memory::new(db, root, "p", "t", "r").user("initial", "Compare the builds")?;
        Memory::new(db, root, "p", "child", "child").user("assignment", "Private notes")?;
        if v < 6 {
            // v1-v5 stored text privately and allowed sharing only files.
            db.execute_batch(
                "DROP INDEX memory_public;
                 ALTER TABLE memory_blocks DROP COLUMN shared;
                 ALTER TABLE memory_blocks ADD COLUMN shared INTEGER NOT NULL DEFAULT 0
                   CHECK(shared=0 OR (shared=1 AND kind='file'));
                 CREATE INDEX memory_public ON memory_blocks(project,seq) WHERE shared=1;",
            )?;
        }
        // Remove features added by the stores after these service versions.
        if v < 4 {
            db.execute_batch("DROP TABLE memory_scope_limits")?;
        }
        if v < 9 {
            db.execute_batch(
                "ALTER TABLE memory_revisions DROP COLUMN note_anchors;
                 DROP TABLE memory_held;
                 DROP TABLE calendar_trigger_files;
                 DROP TABLE calendar_trigger_runs;
                 DROP TABLE calendar_triggers;",
            )?;
        }
        if v < 10 {
            db.execute_batch("DROP TABLE memory_pending_sync")?;
        }
        db.execute(
            "INSERT INTO events(id,run,kind,at,revision,text,data,source) VALUES
             (37,'r','user',1704099600,1,'Compare the builds',json_object('source_id',?),'initial'),
             (42,'r','assistant',1704099900,1,'Build 124 passed','{}','reply')",
            [&source],
        )?;
        if v >= 2 {
            db.execute_batch(
                "INSERT INTO requests(id,run,revision,kind,started_ms,status,input,output,cached)
                 VALUES('request','r',1,'model',1704099700000,'completed',120,30,10);",
            )?;
            if v < 10 {
                db.execute_batch("INSERT INTO event_edits VALUES(42,23)")?;
            }
        }
        if v >= 3 {
            db.execute_batch("UPDATE requests SET attempts=2")?;
        }
        if v >= 4 {
            db.execute_batch("UPDATE threads SET pinned_at=1704099900 WHERE id='t'")?;
        }
        if v >= 5 {
            db.execute_batch("UPDATE runs SET effort='xhigh' WHERE id='r'")?;
        }
        if v >= 6 {
            db.execute_batch(
                "UPDATE runs SET model='gpt-6.3-astra',context_window=128000 WHERE id='r';
                 INSERT INTO owner_instructions VALUES(1,'Keep build numbers')",
            )?;
        }
        self.seed_calendar(db)?;
        // v7 settings and v10 keep the default. v8 opted out. v9 lost its
        // singleton, which must still be treated as protected.
        match v {
            8 => db.execute_batch("UPDATE service_settings SET protected=0")?,
            9 => db.execute_batch("DELETE FROM service_settings")?,
            _ => {}
        }
        if v >= 8 {
            db.execute_batch(
                r#"INSERT INTO approvals(id,run,root_run,revision,class,args,digest,title,detail,scope,status,created,expires,decided)
                    VALUES('old','r','r',1,'fetch','{"tool":"cargo"}','digest','Download','details','once','denied',1,3,2);
                   INSERT INTO audit VALUES(5,2,'r','old','workspace','fetch','denied','owner')"#,
            )?;
        }
        if self.snapshots() {
            db.execute_batch(
                "INSERT INTO workspace_snapshots(id,project,run,kind,label,created,tree,pinned,metadata,ignored,skipped,changed_files,insertions,deletions)
                 VALUES('snap','/Projects/Orbit','r','manual','Before release',1704099700,'tree',1,'{}','[]','[]',1,3,0);
                 UPDATE runs SET workspace_head='snap' WHERE id='r'",
            )?;
        }
        assert_eq!(version(db)?, v);
        Ok(source)
    }

    fn seed_calendar(self, db: &Connection) -> Result<()> {
        let mut task = json!({
            "id":"daily","revision":1,"project":"p","account":"fixture","status":"active",
            "title":"Morning check","prompt":"Compare the builds","date":"2024-01-01",
            "time":"09:00","repeat":"daily","zone":"Etc/UTC","wake":false,
            "next_due":1704186000,"consumed_through":1704099600
        });
        if self.version < 5 {
            db.execute_batch("ALTER TABLE calendar_history DROP COLUMN manual")?;
            task["topic"] = json!("CI failures");
            task["grants"] = json!([]);
        }
        db.execute(
            "INSERT INTO calendar_tasks(id,task) VALUES('daily',?)",
            [task.to_string()],
        )?;
        db.execute_batch(
            "INSERT INTO calendar_history(schedule_id,revision,first_due,latest_due,count,actual,zone,run_id,status)
             VALUES('daily',1,1704099600,1704099600,1,1704099605,'Etc/UTC','r','completed')",
        )?;
        if self.version >= 5 {
            db.execute_batch("UPDATE calendar_history SET manual=1")?;
        }
        Ok(())
    }

    fn verify(self, db: &Connection, root: &Path, source: &str) -> Result<()> {
        let v = self.version;
        let paused = !self.workspace_seven && matches!(v, 7 | 9 | 10);
        assert_eq!(version(db)?, 11);
        assert_eq!(find(db, "PRAGMA quick_check", [])?.as_deref(), Some("ok"));
        assert!(!db.prepare("PRAGMA foreign_key_check")?.exists([])?);
        assert!(!db.table_exists(None, "service_settings")?);
        // v10 moves the cursor to a connection-local table.
        assert!(!db.table_exists(Some("main"), "event_edits")?);
        assert!(db.table_exists(Some("temp"), "event_edits")?);
        assert!(db.table_exists(None, "stream_chunks")?);
        assert!(db.column_exists(None, "memory_revisions", "note_anchors")?);
        assert!(db.table_exists(None, "calendar_triggers")?);
        self.verify_history(db, root, source)?;
        self.verify_schedule(db, paused)?;
        self.verify_workspace(db)
    }

    fn verify_history(self, db: &Connection, root: &Path, source: &str) -> Result<()> {
        let v = self.version;
        assert_eq!(
            one(
                db,
                "SELECT json_array(p.name,p.path,t.title,t.pinned_at,r.account,r.instructions,
                     r.status,r.effort,r.model,r.context_window,c.parent,c.instructions)
                     FROM projects p JOIN threads t ON p.id=t.project JOIN runs r ON t.id=r.thread
                     JOIN runs c ON c.parent=r.id WHERE r.id='r'",
                []
            )?,
            json!([
                "Orbit",
                "/Projects/Orbit",
                "Launch report",
                (v >= 4).then_some(1704099900),
                "fixture",
                "Check the build",
                "completed",
                (v >= 5).then_some("xhigh"),
                (v >= 6).then_some("gpt-6.3-astra"),
                (v >= 6).then_some(128000),
                "r",
                "Inspect CI"
            ])
        );
        assert_eq!(
            owner_instructions(db)?,
            if v >= 6 { "Keep build numbers" } else { "" }
        );
        assert_eq!(
            rows(
                db,
                "SELECT json_array(e.id,e.kind,e.text,e.source,json_extract(e.data,'$.source_id'))
                      FROM events e JOIN message_fts f ON f.rowid=e.id
                      WHERE e.run='r' ORDER BY e.id",
                []
            )?,
            [
                json!([37, "user", "Compare the builds", "initial", source]),
                json!([42, "assistant", "Build 124 passed", "reply", null])
            ]
        );
        let peer = Memory::new(db, root, "p", "next", "live");
        assert_eq!(peer.preview(source)?, "Compare the builds");
        assert_eq!(
            rows(
                db,
                "SELECT json_array(run,event_key,shared) FROM memory_blocks ORDER BY seq",
                []
            )?,
            [
                json!(["r", "initial", 1]),
                json!(["child", "assignment", 0])
            ]
        );
        let work = one(
            db,
            "SELECT json_array(q.status,json_extract(q.items,'$[0].title'),json_extract(q.answers,'$.scope'),
                 j.status,json_extract(j.result,'$.preview')) FROM questions q JOIN jobs j USING(run)
             WHERE q.id='q' AND j.id='j'",
            [],
        )?;
        assert_eq!(
            work,
            json!([
                "answered",
                "Which build?",
                "124",
                "completed",
                "/Projects/Orbit"
            ])
        );
        let requests = rows(
            db,
            "SELECT json_array(id,run,input,output,cached,attempts,transport,previous_response_id,
               matched_prefix_bytes,matched_prefix_ratio,replay_reason,
               cache_write_tokens,cache_write_30m_tokens,cache_write_12h_tokens) FROM requests",
            [],
        )?;
        if v == 1 {
            assert!(requests.is_empty());
        } else {
            assert_eq!(
                requests,
                [json!([
                    "request",
                    "r",
                    120,
                    30,
                    10,
                    if v == 2 { 1 } else { 2 },
                    null,
                    null,
                    null,
                    null,
                    null,
                    null,
                    null,
                    null
                ])]
            );
        }
        Ok(())
    }

    fn verify_schedule(self, db: &Connection, paused: bool) -> Result<()> {
        let v = self.version;
        let active = one(
            db,
            "SELECT json_array(status,(SELECT count(*) FROM events WHERE run='live' AND kind='status'))
             FROM runs WHERE id='live'",
            [],
        )?;
        assert_eq!(
            active,
            if paused {
                json!(["paused", 1])
            } else {
                json!(["ready", 0])
            }
        );
        let prompt = if v < 5 {
            "Compare the builds\n\nSearch topic\nCI failures"
        } else {
            "Compare the builds"
        };
        assert_eq!(
            rows(
                db,
                "SELECT json_array(t.id,t.status,t.revision,json_extract(t.task,'$.prompt'),
                      h.run_id,h.revision,h.latest_due,h.status,h.manual)
                      FROM calendar_tasks t JOIN calendar_history h ON h.schedule_id=t.id",
                []
            )?,
            [json!([
                "daily",
                if paused { "paused" } else { "active" },
                if paused { 2 } else { 1 },
                prompt,
                "r",
                1,
                1704099600,
                "completed",
                i32::from(v >= 5)
            ])]
        );
        Ok(())
    }

    fn verify_workspace(self, db: &Connection) -> Result<()> {
        if self.version >= 8 {
            assert_eq!(
                one(
                    db,
                    "SELECT json_array(a.status,a.title,a.args,a.detail,l.decision,l.via)
                         FROM approvals a JOIN audit l ON l.call=a.id WHERE l.seq=5",
                    []
                )?,
                json!(["denied", "Download", "{}", "", "denied", "owner"])
            );
        }
        let trees = rows(
            db,
            "SELECT json_array(s.id,s.tree,s.label,s.pinned) FROM workspace_snapshots s
                             JOIN runs r ON r.workspace_head=s.id WHERE r.id='r'",
            [],
        )?;
        if self.snapshots() {
            assert_eq!(trees, [json!(["snap", "tree", "Before release", 1])]);
        } else {
            assert!(trees.is_empty());
        }
        Ok(())
    }

    fn upgrade(self) -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let file = root.join("history.sqlite3");
        let source = self.seed(&Connection::open(&file)?, root)?;
        for pass in 1..=2 {
            eprintln!("Checking {self:?}, open {pass}");
            let mut db = Connection::open(&file)?;
            init(&mut db, root)?.commit(&db, root)?;
            self.verify(&db, root, &source)?;
        }
        Ok(())
    }
}

fn version(db: &Connection) -> Result<usize> {
    Ok(db.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}

#[test]
fn every_historical_schema_upgrades_to_eleven_and_reopens() -> Result<()> {
    for version in 1..=10 {
        let history = History {
            version,
            workspace_seven: false,
        };
        history
            .upgrade()
            .with_context(|| format!("Upgrading v{version}"))?;
    }
    Ok(())
}

#[test]
fn workspace_seven_keeps_history_without_settings() -> Result<()> {
    History {
        version: 7,
        workspace_seven: true,
    }
    .upgrade()
}

#[test]
fn a_future_database_is_rejected_before_any_write() -> Result<()> {
    let home = tempfile::tempdir()?;
    let file = home.path().join("history.sqlite3");
    Connection::open(&file)?.execute_batch(
        "CREATE TABLE future(data TEXT); INSERT INTO future VALUES('Saved'); PRAGMA user_version=12",
    )?;
    let before = std::fs::read(&file)?;
    let mut db = Connection::open(&file)?;
    let error = init(&mut db, home.path())
        .err()
        .context("Accepted a future database")?;
    assert_eq!(
        error.to_string(),
        "This database needs a newer Helix version"
    );
    assert!(db.is_autocommit());
    assert_eq!(version(&db)?, 12);
    drop(db);
    assert_eq!(std::fs::read(file)?, before);
    Ok(())
}
