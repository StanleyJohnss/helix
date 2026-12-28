//! One sample per model or research request, including failed and cancelled
//! requests. The runtime adds tool time to the same turn after dispatch.
use crate::context_samples::{Transport, reads::Counts};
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

#[derive(Clone, Serialize)]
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
    cache_write_tokens: Option<u64>,
    cache_write_30m_tokens: Option<u64>,
    cache_write_12h_tokens: Option<u64>,
    #[serde(flatten)]
    route: Option<Transport>,
    reads: Counts,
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
            memory_edit: false,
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

    pub(crate) fn reads(&self, turn: &str, counts: Counts) {
        self.update(turn, |row| row.reads = counts);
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
    pub(crate) memory_edit: bool,
}

impl Drop for Request<'_> {
    fn drop(&mut self) {
        let end = self.returned.unwrap_or_else(Instant::now);
        let (attempts, times) = self
            .attempts
            .as_ref()
            .map(|meter| meter.timings(end))
            .unwrap_or_default();
        let usage = self
            .attempts
            .as_ref()
            .map(|a| a.snapshot())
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
            cache_write_tokens: usage["cache_write_tokens"].as_u64(),
            cache_write_30m_tokens: usage["cache_write_30m_tokens"].as_u64(),
            cache_write_12h_tokens: usage["cache_write_12h_tokens"].as_u64(),
            route: self
                .attempts
                .as_ref()
                .and_then(|meter| Transport::read(meter.transport(), self.memory_edit)),
            reads: Counts::default(),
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
