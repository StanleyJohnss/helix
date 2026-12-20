use crate::api::Rejected;
use anyhow::Result;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};

/// The coordinator only consults this for mailbox changes. A preflight GET
/// can fail with the same HTTP code as a write, without starting an intent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WriteOutcome {
    NotStarted,
    Rejected,
    Confirmed,
    Partial,
    Unknown,
}

#[derive(Debug)]
struct WriteFailure(WriteOutcome, anyhow::Error);

impl std::fmt::Display for WriteFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0 == WriteOutcome::Unknown {
            f.write_str("Outcome unknown. Check Gmail before retrying. ")?;
        }
        self.1.fmt(f)
    }
}

impl std::error::Error for WriteFailure {}

pub fn unknown_write(error: anyhow::Error) -> anyhow::Error {
    WriteFailure(WriteOutcome::Unknown, error).into()
}

pub fn write_outcome(result: &Result<Value>) -> WriteOutcome {
    use WriteOutcome::*;
    match result {
        Err(e) => e.downcast_ref::<WriteFailure>().map_or(NotStarted, |e| e.0),
        Ok(v)
            if v["outcome_unknown"] == true
                || v["outcome_unknown"]
                    .as_array()
                    .is_some_and(|ids| !ids.is_empty()) =>
        {
            Unknown
        }
        Ok(v) if v["partial"] == true => {
            if v["completed"].as_array().is_some_and(Vec::is_empty) {
                Rejected
            } else {
                Partial
            }
        }
        Ok(_) => Confirmed,
    }
}

/// A single write operation can span several HTTP batches. The connector
/// holds its writer lock and dispatches those requests in order.
pub(crate) struct WriteIntent<'a> {
    record: &'a (dyn Fn() -> Result<()> + Sync),
    started: AtomicBool,
}

impl<'a> WriteIntent<'a> {
    pub fn new(record: &'a (dyn Fn() -> Result<()> + Sync)) -> Self {
        Self {
            record,
            started: AtomicBool::new(false),
        }
    }

    pub fn begin(&self) -> Result<()> {
        if !self.started.load(Ordering::Relaxed) {
            (self.record)()?;
            self.started.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    pub fn finish(&self, result: Result<Value>) -> Result<Value> {
        result.map_err(|e| {
            if !self.started.load(Ordering::Relaxed) {
                e
            } else if e
                .downcast_ref::<Rejected>()
                .is_some_and(|r| r.status.is_client_error())
            {
                WriteFailure(WriteOutcome::Rejected, e).into()
            } else {
                unknown_write(e)
            }
        })
    }
}
