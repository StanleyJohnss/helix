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
    /// Runs with the owner’s normal files, environment and network.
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
            Class::Unconfined => "unconfined",
            Class::Effect => "effect",
            Class::Unknown => "unknown",
        }
    }
}

/// A fully resolved request. It carries no permission by itself.
#[derive(Debug)]
pub struct Prepared {
    pub tool: String,
    pub args: Value,
    pub class: Class,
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
    Deny(String),
}

/// Every tool and operation Helix knows. A new tool or operation without a
/// line here is refused, so a forgotten class cannot run silently.
fn classify(name: &str, args: &Value) -> Class {
    match (name, args["op"].as_str()) {
        ("help" | "ask" | "config" | "artifact" | "wait" | "jobs" | "agent", _) => Class::Internal,
        (
            "memory",
            Some(
                "index" | "search" | "plan" | "recall" | "read" | "bytes" | "image" | "video"
                | "history" | "edit" | "undo" | "restore" | "compact" | "stats" | "help",
            ),
        ) => Class::Internal,
        ("workspace", Some("bash" | "code" | "patch" | "image" | "wait_file" | "fetch")) => {
            Class::Unconfined
        }
        ("workspace", Some("snapshot" | "fork")) => Class::Internal,
        ("schedule", Some("list" | "get")) => Class::Internal,
        ("research" | "gmail" | "screen" | "schedule" | "extensions" | "document", _) => {
            Class::Effect
        }
        _ => Class::Unknown,
    }
}

pub fn prepare(name: &str, args: Value) -> Prepared {
    let class = classify(name, &args);
    Prepared {
        tool: name.to_owned(),
        args,
        class,
    }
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

/// Record the decision before handing the action to its adapter.
pub fn authorize(db: &Connection, r: &Run, call: &str, p: Prepared) -> Result<Decision> {
    match p.class {
        Class::Internal => (),
        Class::Unknown => {
            audit(db, r, call, &p, "deny", "policy")?;
            return Ok(Decision::Deny(
                "Unknown tool or operation. Use help for the available ones.".into(),
            ));
        }
        Class::Effect | Class::Unconfined => audit(db, r, call, &p, "allow", "policy")?,
    }
    Ok(Decision::Allow(allow(p)))
}

fn allow(p: Prepared) -> Authorized {
    Authorized { args: p.args }
}
