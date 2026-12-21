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
    /// Runs with the owner's full files, network and keychain.
    Unconfined,
    /// Reaches the web, mail, other apps or future runs.
    Effect,
}

impl Class {
    pub fn name(self) -> &'static str {
        match self {
            Class::Internal => "internal",
            Class::Confined => "confined",
            Class::Fetch => "fetch",
            Class::Unconfined => "unconfined",
            Class::Effect => "effect",
        }
    }

    fn parse(name: &str) -> Result<Self> {
        Ok(match name {
            "fetch" => Class::Fetch,
            "unconfined" => Class::Unconfined,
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

#[derive(Debug)]
enum Via {
    Internal,
    Unprotected,
    Sandbox,
    Grant,
    Approval,
}

/// Proof that the policy allowed this exact action.
#[derive(Debug)]
pub struct Authorized {
    args: Value,
    class: Class,
    via: Via,
}

impl Authorized {
    pub fn args(&self) -> &Value {
        &self.args
    }
    pub fn into_args(self) -> Value {
        self.args
    }
    /// The owner approved this one action outside the protected sandbox.
    pub fn approved_unconfined(&self) -> bool {
        self.class == Class::Unconfined && matches!(self.via, Via::Approval)
    }
}

pub enum Decision {
    Allow(Authorized),
    Ask(Prepared),
    Deny(String),
}

/// Classify a call. `r.protected` must be the current setting.
pub fn prepare(r: &Run, name: &str, mut args: Value) -> Result<Prepared> {
    let class = match name {
        "workspace" => {
            let unconfined = args.get("sandbox") == Some(&Value::Bool(false));
            if let Some(object) = args.as_object_mut() {
                object.remove("sandbox");
            }
            if !r.protected {
                Class::Unconfined
            } else if args["op"] == "fetch" {
                Class::Fetch
            } else if unconfined {
                // The card shows the command; nothing else may feed it input.
                ensure!(
                    args["op"] == "bash"
                        && args["interactive"] != true
                        && args.get("stdin").is_none_or(Value::is_null),
                    "Only a bash command without stdin or interactive input can ask to run outside the sandbox"
                );
                // Approved requests always run as a job.
                if let Some(object) = args.as_object_mut() {
                    object.remove("background");
                }
                required(&args, "command")?;
                Class::Unconfined
            } else {
                Class::Confined
            }
        }
        "research" | "gmail" | "screen" | "schedule" | "extensions" => Class::Effect,
        _ => Class::Internal,
    };
    Ok(Prepared {
        tool: name.to_owned(),
        args,
        class,
    })
}

const ACTIVE: &str = "('ready','running','waiting','paused')";

fn task_grant(db: &Connection, r: &Run, class: Class) -> Result<bool> {
    // A task grant covers the root task and its subagents while the root is
    // active. Scheduled runs start a new root and never inherit it.
    Ok(db.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM approvals a JOIN runs root ON root.id=a.root_run
             WHERE a.root_run=?1 AND a.class=?2 AND a.scope='task' AND a.status='consumed'
               AND root.status IN {ACTIVE})"
        ),
        params![r.root_run, class.name()],
        |row| row.get(0),
    )?)
}

fn audit(db: &Connection, r: &Run, call: &str, p: &Prepared, decision: &str, via: &str) -> Result<()> {
    db.execute(
        "INSERT INTO audit(at,run,call,tool,class,decision,via) VALUES(?,?,?,?,?,?,?)",
        params![now(), r.id, call, p.tool, p.class.name(), decision, via],
    )?;
    Ok(())
}

/// Decide. Deny wins; anything outside the effective grant needs the owner.
pub fn authorize(db: &Connection, r: &Run, call: &str, p: Prepared) -> Result<Decision> {
    let (decision, via) = match p.class {
        Class::Internal => {
            return Ok(Decision::Allow(allow(p, Via::Internal)));
        }
        _ if !r.protected => ("allow", Via::Unprotected),
        Class::Confined => ("allow", Via::Sandbox),
        // Protected mode hides these tools. Refuse even if a caller names one.
        Class::Effect => ("deny", Via::Sandbox),
        Class::Fetch if task_grant(db, r, Class::Fetch)? => ("allow", Via::Grant),
        Class::Fetch | Class::Unconfined => ("ask", Via::Sandbox),
    };
    let layer = match via {
        Via::Unprotected => "unprotected",
        Via::Grant => "task_grant",
        _ => "policy",
    };
    audit(db, r, call, &p, decision, layer)?;
    Ok(match decision {
        "allow" => Decision::Allow(allow(p, via)),
        "ask" => Decision::Ask(p),
        _ => Decision::Deny("This tool is unavailable in protected mode".into()),
    })
}

fn allow(p: Prepared, via: Via) -> Authorized {
    Authorized {
        args: p.args,
        class: p.class,
        via,
    }
}

/// Consume an approved request exactly once, just before it runs. The stored
/// arguments are executed, never a new request from the model.
pub fn approved(db: &Connection, id: &str) -> Result<(Run, Authorized)> {
    let consumed = db.execute(
        "UPDATE approvals SET status='consumed' WHERE id=? AND status='approved'",
        [id],
    )?;
    ensure!(consumed == 1, "This approval is no longer valid");
    let (run, revision, class, args, stored): (String, i64, String, String, String) = db.query_row(
        "SELECT run,revision,class,args,digest FROM approvals WHERE id=?",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
    )?;
    let r = Run::get(db, &run)?;
    ensure!(
        r.revision == revision && matches!(r.status.as_str(), "ready" | "running" | "waiting"),
        "The task changed after this approval"
    );
    let p = Prepared {
        tool: "workspace".into(),
        args: serde_json::from_str(&args)?,
        class: Class::parse(&class)?,
    };
    ensure!(p.digest(&r) == stored, "The approved action changed");
    audit(db, &r, id, &p, "execute", "approval")?;
    Ok((r, allow(p, Via::Approval)))
}
