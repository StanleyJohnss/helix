//! Every tool call goes `prepare → authorize → execute(Authorized)`.
//!
//! `Authorized` has private fields, so code outside this module cannot build
//! one. Adapters with effects take it by value or reference, which makes
//! "execute without a decision" a compile error instead of a convention.
use crate::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Reads or edits Helix's own state for this run.
    Internal,
    /// Runs in the protected sandbox: project copy, no network.
    Confined,
    /// Downloads dependencies with HTTPS to registries, no project code.
    Fetch,
    /// Runs with the owner's full files, network and keychain. Only exists
    /// while protected mode is off.
    Unconfined,
    /// Reaches the web, mail, other apps or future runs.
    Effect,
    /// Not on the list below. Never runs.
    Unknown,
}

impl Class {
    pub fn name(self) -> &'static str {
        match self {
            Class::Internal => "internal",
            Class::Confined => "confined",
            Class::Fetch => "fetch",
            Class::Unconfined => "unconfined",
            Class::Effect => "effect",
            Class::Unknown => "unknown",
        }
    }

    fn parse(name: &str) -> Result<Self> {
        Ok(match name {
            "fetch" => Class::Fetch,
            _ => bail!("Unknown approval class"),
        })
    }
}

/// A fully resolved request. It carries no permission by itself.
#[derive(Debug)]
pub struct Prepared {
    pub tool: String,
    pub args: Value,
    pub class: Class,
}

impl Prepared {
    /// Binds an approval to the run's folder, class and exact arguments.
    pub fn digest(&self, r: &Run) -> String {
        digest(format!(
            "{}\0{}\0{}\0{}",
            self.class.name(),
            self.tool,
            r.cwd.display(),
            self.args
        ))
    }
}

/// Proof that the policy allowed this exact action.
#[derive(Debug)]
pub struct Authorized {
    args: Value,
}

impl Authorized {
    pub fn args(&self) -> &Value {
        &self.args
    }
    pub fn into_args(self) -> Value {
        self.args
    }
}

pub enum Decision {
    Allow(Authorized),
    Ask(Prepared),
    Deny(String),
}

/// Every tool and operation Helix knows. A new tool or operation without a
/// line here is refused, so a forgotten class cannot run silently.
fn classify(protected: bool, name: &str, args: &Value) -> Class {
    match (name, args["op"].as_str()) {
        ("help" | "ask" | "config" | "artifact" | "wait" | "jobs" | "agent", _) => Class::Internal,
        (
            "memory",
            Some(
                "index" | "search" | "plan" | "recall" | "read" | "bytes" | "image" | "video"
                | "history" | "edit" | "undo" | "restore" | "compact" | "stats" | "help",
            ),
        ) => Class::Internal,
        ("workspace", Some("bash" | "code" | "patch" | "image" | "wait_file" | "fetch"))
            if !protected =>
        {
            Class::Unconfined
        }
        ("workspace", Some("fetch")) => Class::Fetch,
        ("workspace", Some("snapshot" | "fork")) => Class::Internal,
        ("workspace", Some("bash" | "code" | "patch" | "image" | "wait_file")) => Class::Confined,
        ("research" | "gmail" | "screen" | "schedule" | "extensions" | "document", _) => {
            Class::Effect
        }
        _ => Class::Unknown,
    }
}

/// Classify a call. `r.protected` must be the current setting.
pub fn prepare(r: &Run, name: &str, mut args: Value) -> Prepared {
    let class = classify(r.protected, name, &args);
    if class == Class::Fetch {
        // Only these fields reach the card, the digest and the worker. The
        // service adds the graph after reading the manifests itself.
        args = json!({"op":"fetch","tool":args["tool"],"update":args["update"] == true});
        if let Some(folder) = &r.folder {
            args["folder"] = json!(folder);
        }
    }
    Prepared {
        tool: name.to_owned(),
        args,
        class,
    }
}

const ACTIVE: &str = "('ready','running','waiting','paused')";

fn task_grant(db: &Connection, r: &Run, p: &Prepared) -> Result<bool> {
    // A task grant covers the root task and its subagents while the root is
    // active, for the same project graph. Scheduled runs start a new root.
    Ok(db.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM approvals a JOIN runs root ON root.id=a.root_run
             WHERE a.root_run=?1 AND a.class=?2 AND a.digest=?3 AND a.scope='task'
               AND a.status='consumed' AND root.status IN {ACTIVE})"
        ),
        params![r.root_run, p.class.name(), p.digest(r)],
        |row| row.get(0),
    )?)
}

/// After a denial only the owner reopens the question, by writing in the chat.
fn denied(db: &Connection, r: &Run, class: Class) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM approvals a WHERE a.root_run=?1 AND a.class=?2 AND a.status='denied'
           AND NOT EXISTS(SELECT 1 FROM events e WHERE e.run=a.root_run AND e.kind='user' AND e.at>a.decided))",
        params![r.root_run, class.name()],
        |row| row.get(0),
    )?)
}

fn audit(
    db: &Connection,
    r: &Run,
    call: &str,
    p: &Prepared,
    decision: &str,
    via: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO audit(at,run,call,tool,class,decision,via) VALUES(?,?,?,?,?,?,?)",
        params![now(), r.id, call, p.tool, p.class.name(), decision, via],
    )?;
    Ok(())
}

/// Decide. Deny wins; anything outside the effective grant needs the owner.
pub fn authorize(db: &Connection, r: &Run, call: &str, p: Prepared) -> Result<Decision> {
    const HIDDEN: &str = "This tool is unavailable in protected mode";
    let (decision, via, reason) = match p.class {
        Class::Internal => return Ok(Decision::Allow(allow(p))),
        Class::Unknown => (
            "deny",
            "policy",
            "Unknown tool or operation. Use help for the available ones.",
        ),
        // Refused rather than ignored: the command text does not show what
        // the files it runs would do with the owner's full access.
        Class::Confined if p.args["sandbox"] == false => (
            "deny",
            "policy",
            "Commands cannot leave the sandbox in protected mode. Show the owner the exact command so they can run it themselves, or continue without it.",
        ),
        // Protected mode hides these tools. Refuse even if a caller names one.
        Class::Effect if r.protected => ("deny", "policy", HIDDEN),
        Class::Effect | Class::Unconfined if !r.protected => ("allow", "unprotected", ""),
        Class::Confined => ("allow", "policy", ""),
        Class::Fetch if task_grant(db, r, &p)? => ("allow", "task_grant", ""),
        Class::Fetch if denied(db, r, p.class)? => (
            "deny",
            "owner",
            "The owner denied downloads for this task. Continue without them until the owner writes again.",
        ),
        Class::Fetch => ("ask", "policy", ""),
        Class::Effect | Class::Unconfined => ("deny", "policy", HIDDEN),
    };
    audit(db, r, call, &p, decision, via)?;
    Ok(match decision {
        "allow" => Decision::Allow(allow(p)),
        "ask" => Decision::Ask(p),
        _ => Decision::Deny(reason.into()),
    })
}

fn allow(p: Prepared) -> Authorized {
    Authorized { args: p.args }
}

/// Consume an approved request exactly once, just before it runs. The stored
/// arguments are executed, never a new request from the model.
pub fn approved(db: &Connection, id: &str, root: &Path) -> Result<(Run, Authorized)> {
    let consumed = db.execute(
        "UPDATE approvals SET status='consumed' WHERE id=? AND status='approved'",
        [id],
    )?;
    ensure!(consumed == 1, "This approval is no longer valid");
    let (run, revision, class, args, stored): (String, i64, String, String, String) = db
        .query_row(
            "SELECT run,revision,class,args,digest FROM approvals WHERE id=?",
            [id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )?;
    // The row stays as the grant and the record of the decision. The exact
    // text is needed only until now.
    db.execute("UPDATE approvals SET args='{}',detail='' WHERE id=?", [id])?;
    let mut r = Run::get(db, &run)?;
    // A nested Code Mode request may have selected a different fork. The
    // original request's digest must still match before consuming the grant.
    if let Some(fork) = find(
        db,
        "SELECT fork FROM jobs WHERE id=? AND fork IS NOT NULL",
        [id],
    )? {
        r.cwd = root.join("forks.noindex").join(&fork).join("workspace");
        r.fork = Some(fork);
    }
    ensure!(
        r.revision == revision && matches!(r.status.as_str(), "ready" | "running" | "waiting"),
        "The task changed after this approval"
    );
    let p = Prepared {
        tool: "workspace".into(),
        args: serde_json::from_str(&args)?,
        class: Class::parse(&class)?,
    };
    if let Some(folder) = p.args["folder"].as_str() {
        r.cwd = folders::resolve(db, &r, folder)?;
        r.folder = Some(folder.to_owned());
        r.fork = None;
    }
    ensure!(p.digest(&r) == stored, "The approved action changed");
    audit(db, &r, id, &p, "execute", "approval")?;
    Ok((r, allow(p)))
}
