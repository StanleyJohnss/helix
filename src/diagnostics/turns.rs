//! One sample per model or research request, including failed and cancelled
//! requests. The runtime adds tool time to the same turn after dispatch.
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const LIMIT: usize = 32;

#[derive(Clone, Copy, Serialize)]
struct Turn {
    at_ms: i64,
    run: Option<Uuid>,
    turn: Option<Uuid>,
    kind: &'static str,
    fixture: bool,
    status: &'static str,
    queue_ms: u64,
    context_ms: u64,
    provider_ms: Option<u64>,
    ttfb_ms: Option<u64>,
    stream_ms: Option<u64>,
    retries: u64,
    tool_count: u64,
    tool_ms: u64,
    tool_errors: u64,
}

pub(crate) struct Turns(Mutex<VecDeque<Turn>>);

impl Default for Turns {
    fn default() -> Self {
        Self(Mutex::new(VecDeque::with_capacity(LIMIT)))
    }
}

impl Turns {
    pub(crate) fn snapshot(&self) -> Value {
        let turns = self.0.lock().clone();
        json!(turns)
    }

    pub(crate) fn start<'a>(
        &'a self,
        run: &str,
        turn: &str,
        research: bool,
        fixture: bool,
        cancel: &'a CancellationToken,
    ) -> Request<'a> {
        Request {
            history: self,
            run: Uuid::try_parse(run).ok(),
            turn: Uuid::try_parse(turn).ok(),
            kind: if research { "search" } else { "model" },
            fixture,
            cancel,
            at_ms: chrono::Utc::now().timestamp_millis(),
            start: Instant::now(),
            admitted: None,
            sending: None,
            returned: None,
            attempts: None,
            completed: false,
        }
    }

    fn update(&self, turn: &str, change: impl FnOnce(&mut Turn)) {
        if let Ok(id) = Uuid::try_parse(turn)
            && let Some(row) = self.0.lock().iter_mut().rev().find(|t| t.turn == Some(id))
        {
            change(row);
        }
    }

    /// Charge the new call once, even on the third or fourth retry.
    pub(crate) fn retried_after_outage(&self, turn: &str) {
        self.update(turn, |row| {
            row.retries += u64::from(row.provider_ms.is_some())
        });
    }

    pub(crate) fn tool(&self, turn: &str, elapsed: Duration, error: bool) {
        self.update(turn, |row| {
            row.tool_count += 1;
            row.tool_ms += ms(elapsed);
            row.tool_errors += u64::from(error);
        });
    }
}

fn ms(duration: Duration) -> u64 {
    duration.as_millis() as u64
}

/// Record early returns from the queue, context assembly or stream without
/// changing any of the cancellation or accounting paths.
pub(crate) struct Request<'a> {
    history: &'a Turns,
    run: Option<Uuid>,
    turn: Option<Uuid>,
    kind: &'static str,
    fixture: bool,
    cancel: &'a CancellationToken,
    at_ms: i64,
    start: Instant,
    pub(crate) admitted: Option<Instant>,
    pub(crate) sending: Option<Instant>,
    pub(crate) returned: Option<Instant>,
    pub(crate) attempts: Option<helix_provider::Attempts>,
    pub(crate) completed: bool,
}

impl Drop for Request<'_> {
    fn drop(&mut self) {
        let end = self.returned.unwrap_or_else(Instant::now);
        let (attempts, times) = self
            .attempts
            .as_ref()
            .map(|meter| meter.timings(end))
            .unwrap_or_default();
        let admitted = self.admitted.unwrap_or(end);
        let row = Turn {
            at_ms: self.at_ms,
            run: self.run,
            turn: self.turn,
            kind: self.kind,
            fixture: self.fixture,
            status: if self.cancel.is_cancelled() {
                "cancelled"
            } else if self.completed {
                "completed"
            } else {
                "failed"
            },
            queue_ms: ms(admitted - self.start),
            context_ms: ms(self.sending.unwrap_or(end) - admitted),
            provider_ms: self.sending.map(|start| ms(end - start)),
            ttfb_ms: times.map(|(wait, _)| ms(wait)),
            stream_ms: times.map(|(_, stream)| ms(stream)),
            retries: attempts.saturating_sub(1),
            tool_count: 0,
            tool_ms: 0,
            tool_errors: 0,
        };
        let mut history = self.history.0.lock();
        if history.len() == LIMIT {
            history.pop_front();
        }
        history.push_back(row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_cancelled_wait_records_neither_untrusted_text_nor_a_provider_call()
    -> anyhow::Result<()> {
        let (_temp, app, mut run) = crate::tests::setup().await?;
        run.id = "untrusted prompt".into();
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(
            crate::inference::respond(&app, &run, "private path", None, &cancel)
                .await
                .is_err()
        );
        let snapshot = app.diagnostics.turns.snapshot();
        let row = &snapshot[0];
        assert_eq!(row["status"], "cancelled");
        assert!(row["run"].is_null() && row["turn"].is_null());
        assert!(row["provider_ms"].is_null() && row["ttfb_ms"].is_null());
        assert_eq!(row["retries"], 0);
        assert!(!snapshot.to_string().contains("untrusted prompt"));
        assert!(!snapshot.to_string().contains("private path"));
        Ok(())
    }
}
