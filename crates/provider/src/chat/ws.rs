//! Connection-local Responses state. Durable history always comes from the
//! service. A socket is checked out exclusively, so dropping a cancelled future
//! can never leave the next request reading the tail of a cancelled response.
use super::{
    MISSING_INPUT, ModeError, UNSUPPORTED, check_mode,
    events::{Completed, Terminal, forward, send},
    output,
};
use crate::{
    Attempts, Provider,
    net::SHORT,
    state::{Account, Availability, Credentials, Model},
};
use anyhow::{Context, Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    sync::{
        mpsc::{self, Sender},
        oneshot,
    },
    time::{Instant, sleep_until, timeout_at},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::{client::generate_key, derive_accept_key},
        protocol::Role,
    },
};
use tokio_util::sync::CancellationToken;

pub struct Steering {
    pub run: String,
    /// A completed child can continue under this same lead until the lead exits.
    pub parent: Option<String>,
    /// Number of replay items before this turn's temporary reminders and excerpts.
    pub durable_items: usize,
    pub inbox: mpsc::Receiver<Steer>,
}

/// Submit only after a response.created with helix_steer=true. Acknowledge
/// response.steer.accepted after the durable inbox transition. If a concurrent
/// edit or retraction won, reply false and discard this connection's successor.
pub struct Steer {
    pub id: String,
    pub input: Vec<Value>,
    pub revoke: CancellationToken,
    pub accepted: oneshot::Receiver<bool>,
}

type Socket = WebSocketStream<reqwest::Upgraded>;
const LIFETIME: Duration = Duration::from_secs(60 * 60);
const IDLE: Duration = Duration::from_secs(15 * 60);

const PING_INTERVAL: Duration = Duration::from_secs(30);

struct Parked {
    parent: Option<String>,
    scope: Option<String>,
    finished: bool,
    resume: tokio_util::sync::DropGuard,
    ready: oneshot::Receiver<Lane>,
}

#[derive(Default)]
pub(crate) struct Pool(Mutex<HashMap<String, Parked>>);

impl Provider {
    /// Run IDs are unique across registrations. Cancellation can arrive
    /// after the service deleted a run or while it holds a write transaction.
    pub fn finish_run(&self, run: &str) {
        for account in self.0.state.all() {
            account
                .session
                .sockets
                .parked()
                .retain(|id, entry| id != run && entry.parent.as_deref() != Some(run));
        }
    }

    /// Keep a completed child's socket for that agent alone. A completed
    /// lead releases all its children and can pass its socket to a new run.
    /// Never transfer a pending steer or a lane without a history key.
    pub fn handoff(&self, account: &str, run: &str) {
        if let Ok(account) = self.0.state.get(account) {
            let mut pool = account.session.sockets.parked();
            pool.retain(|_, entry| entry.parent.as_deref() != Some(run));
            if let Some(mut parked) = pool.remove(run)
                && parked.scope.is_some()
            {
                if parked.parent.is_none() {
                    pool.retain(|_, entry| !entry.finished || entry.scope != parked.scope);
                    parked.finished = true;
                }
                pool.insert(run.to_owned(), parked);
            }
        }
    }
}

impl Pool {
    fn parked(&self) -> MutexGuard<'_, HashMap<String, Parked>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn checkout(&self, run: &str, scope: Option<&str>) -> Option<(Lane, bool)> {
        let entry = {
            let mut pool = self.parked();
            if let Some(parked) = pool.remove(run) {
                parked
            } else {
                let scope = scope?;
                let previous = pool
                    .iter()
                    .find(|(_, p)| p.finished && p.scope.as_deref() == Some(scope))?
                    .0
                    .clone();
                pool.remove(&previous)?
            }
        };
        // Only the idle task reads the socket until it gives up ownership.
        // Cancellation while waiting also drops the receiver and socket.
        drop(entry.resume);
        Some((entry.ready.await.ok()?, entry.finished))
    }

    fn park(
        session: &Arc<crate::state::Session>,
        steering: &Steering,
        scope: Option<String>,
        mut lane: Lane,
    ) {
        let run = steering.run.clone();
        let released = CancellationToken::new();
        let (send, ready) = oneshot::channel();
        let transferable = lane.connected.as_ref().is_some_and(|c| c.pending.is_none());
        session.sockets.parked().insert(
            run.clone(),
            Parked {
                parent: steering.parent.clone(),
                scope: scope.filter(|_| transferable),
                finished: false,
                resume: released.clone().drop_guard(),
                ready,
            },
        );
        let signed_out = session.end.clone();
        let session = Arc::downgrade(session);
        let expires = lane.expires;
        // A completed HTTP recovery may retain an image hint, but never
        // the connection. The next create is a reconnect, not a first turn.
        lane.cold_reason = lane.connected.is_none().then_some("ws_reconnect");
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = signed_out.cancelled() => break,
                    _ = sleep_until(expires) => break,
                    // Consume an already queued close or late steer failure
                    // before handing the socket back to a waiting request.
                    reason = lane.keep_alive(&session), if lane.connected.is_some() => {
                        lane.connected = None;
                        lane.cold_reason = Some(reason);
                    }
                    _ = released.cancelled() => {
                        let _ = send.send(lane);
                        return;
                    }
                }
            }
            if let Some(session) = session.upgrade() {
                let mut pool = session.sockets.parked();
                if !released.is_cancelled() {
                    pool.remove(&run);
                }
            }
        });
    }
}

struct Lane {
    model: String,
    expires: Instant,
    compression: Option<String>,
    connected: Option<Connection>,
    cold_reason: Option<&'static str>,
}

impl Lane {
    async fn keep_alive(
        &mut self,
        session: &std::sync::Weak<crate::state::Session>,
    ) -> &'static str {
        let Some(connection) = &mut self.connected else {
            return "ws_idle_drop";
        };
        let socket = &mut connection.socket;
        let mut waiting = false;
        let mut next = Instant::now() + PING_INTERVAL;
        loop {
            tokio::select! {
                biased;
                frame = socket.next() => match frame {
                    // Tungstenite queues the Pong on read, including its payload.
                    Some(Ok(Message::Ping(_))) => {
                        if !matches!(timeout_at(next, socket.flush()).await, Ok(Ok(()))) {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(data))) => if data.is_empty() { waiting = false; },
                    Some(Ok(Message::Text(data))) => {
                        let Ok(event) = serde_json::from_str::<Value>(&data) else { break };
                        match event["type"].as_str() {
                            Some("codex.rate_limits" | "rate_limits") => {
                                if let Some(session) = session.upgrade() {
                                    session.limits.event(&event, &self.model);
                                }
                            }
                            Some("response.steer.failed") => return "steer_retract",
                            _ => break,
                        }
                    }
                    _ => break,
                },
                _ = sleep_until(next) => {
                    next = Instant::now() + PING_INTERVAL;
                    if waiting || !write(socket, Message::Ping(Default::default()), next).await {
                        break;
                    }
                    waiting = true;
                }
            }
        }
        "ws_idle_drop"
    }
}

struct Connection {
    socket: Socket,
    // A credential rotation starts a fresh authenticated connection.
    grant: [u8; 32],
    previous: String,
    prefix: Prefix,
    // Detect a replay that accidentally made a previously temporary hint durable.
    hint: Option<(usize, Fingerprint)>,
    pending: Option<(String, Prefix)>,
}

// Avoid retaining attachment bytes in an idle connection. Continue only when
// the service supplied exactly the same items, including all provider output.
#[derive(Default)]
struct Prefix(Vec<Fingerprint>);

#[derive(Default)]
struct HashWriter {
    hash: Sha256,
    bytes: usize,
}

impl std::io::Write for HashWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.hash.update(buf);
        self.bytes += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(PartialEq)]
struct Fingerprint {
    bytes: usize,
    digest: [u8; 32],
}

impl Fingerprint {
    fn of(item: &Value) -> Self {
        let mut writer = HashWriter::default();
        serde_json::to_writer(&mut writer, item).expect("JSON value");
        Self {
            bytes: writer.bytes,
            digest: writer.hash.finalize().into(),
        }
    }
}

impl Prefix {
    fn new(items: &[Value]) -> Self {
        Self(items.iter().map(Fingerprint::of).collect())
    }

    fn overlap(&self, next: &Self) -> (usize, usize) {
        let matched = self
            .0
            .iter()
            .zip(&next.0)
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.bytes)
            .sum();
        (matched, self.0.iter().map(|item| item.bytes).sum())
    }
}

impl Connection {
    fn delta<'a>(&self, input: &'a [Value], next: &Prefix) -> Option<Vec<&'a Value>> {
        if !next.0.starts_with(&self.prefix.0) {
            return None;
        }
        let tail = &input[self.prefix.0.len()..];
        let mut delta = Vec::new();
        if let Some((_, pending)) = &self.pending {
            // The server prepends the steer to the matching tool results.
            // Locally the exchange is atomic, followed by the user block.
            let user = tail.iter().position(|item| item["role"] == "user")?;
            if Prefix::new(tail.get(user..user + pending.0.len())?).0 != pending.0 {
                return None;
            }
            delta.extend(&tail[..user]);
            delta.extend(&tail[user + pending.0.len()..]);
        } else {
            delta.extend(tail);
        }
        Some(delta)
    }
}

// Borrow large media items until serialization. Only the resulting text
// frame needs to own a second copy of the bytes.
#[derive(serde::Serialize)]
#[serde(tag = "type")]
enum Command<'a> {
    #[serde(rename = "response.create")]
    Create {
        previous_response_id: Option<&'a str>,
        input: Vec<&'a Value>,
        #[serde(flatten)]
        settings: BTreeMap<&'a str, &'a Value>,
    },
    #[serde(rename = "response.steer")]
    Steer {
        previous_response_id: &'a str,
        input: &'a [Value],
    },
}

impl Command<'_> {
    fn frame(self) -> Result<Message> {
        Ok(Message::text(serde_json::to_string(&self)?))
    }
}

#[derive(Default)]
pub(super) struct Replay {
    pub output: Vec<Value>,
    pub http_reason: Option<&'static str>,
    steers: Vec<Value>,
}

impl Replay {
    pub(super) fn finish(&mut self, terminal: &mut Terminal) -> Result<()> {
        if terminal.failure.is_some() || (self.output.is_empty() && self.steers.is_empty()) {
            return Ok(());
        }
        let response = terminal
            .event
            .get_mut("response")
            .and_then(Value::as_object_mut)
            .context("Invalid ChatGPT completion.")?;
        if !self.output.is_empty() {
            let output = response
                .get_mut("output")
                .and_then(Value::as_array_mut)
                .context("Invalid ChatGPT completion output.")?;
            self.output.append(output);
            std::mem::swap(output, &mut self.output);
        }
        if !self.steers.is_empty() {
            response.insert(
                "helix_steers".into(),
                Value::Array(std::mem::take(&mut self.steers)),
            );
        }
        Ok(())
    }

    async fn extend(
        &mut self,
        events: &Sender<Value>,
        body: &mut Value,
        output: &[Value],
        steer: Option<Steer>,
    ) -> Result<()> {
        let mut event = json!({"type":"helix.partial","index":self.output.len(),"output":output});
        let input = body
            .get_mut("input")
            .and_then(Value::as_array_mut)
            .context(MISSING_INPUT)?;
        input.extend_from_slice(output);
        self.output.extend_from_slice(output);
        if let Some(steer) = steer {
            event["type"] = "helix.steered".into();
            event["helix_id"] = json!(steer.id);
            self.steers
                .push(json!({"id":steer.id,"index":self.output.len(),"pending":false}));
            input.extend(steer.input);
        }
        send(events, event).await
    }
}

pub(super) struct Turn<'a> {
    pub provider: &'a Provider,
    pub account: &'a Account,
    pub model: &'a Model,
    pub events: &'a Sender<Value>,
    pub attempts: &'a Attempts,
    pub credentials: &'a Credentials,
}

enum Outcome {
    Reply(Box<Terminal>),
    MediaRefused(Box<Terminal>),
    Reconnect,
    Http,
}

/// A steered response may close in the middle of building an item. Even
/// output_item.done can describe an incomplete call. Check the item itself
/// before handing the completed prefix to the normal response decoder.
fn finish_steered(event: &mut Value, completed: &mut Completed) {
    let response = &mut event["response"];
    let mut items = std::mem::take(&mut completed.0);
    if let Some(output) = response["output"].as_array_mut() {
        for (index, item) in output.drain(..).enumerate() {
            items.insert(index as u64, item);
        }
    }
    response["output"] = Value::Array(
        items
            .into_values()
            .filter(|v| v.get("status").is_none_or(|s| s == "completed"))
            .collect(),
    );
    response["status"] = json!("completed");
    event["type"] = json!("response.completed");
}

fn has_image(body: &Value) -> bool {
    body["input"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|item| [&item["content"], &item["output"]])
        .filter_map(Value::as_array)
        .flatten()
        .any(|part| part["type"] == "input_image")
}

impl Turn<'_> {
    async fn availability(
        &self,
        websocket: Availability,
        steering: Option<Availability>,
    ) -> Result<()> {
        self.provider
            .0
            .state
            .update(self.account, |account| {
                if let Some(model) = account
                    .models
                    .iter_mut()
                    .find(|m| m.slug == self.model.slug)
                {
                    model.capabilities.websocket = websocket;
                    if let Some(status) = steering {
                        model.capabilities.steering = status;
                    }
                }
            })
            .await
    }

    async fn connect(&self) -> Result<Option<Socket>> {
        // HTTPS GET + HTTP/1.1 upgrade is wss://api.openai.com/v1/responses.
        // Reuse reqwest's TLS, trust roots, proxy discovery and redirect policy.
        let http = &self.provider.0.http;
        let key = generate_key();
        let Ok(response) = http
            .upgrade
            .get(format!("{}/responses", http.resource))
            .bearer_auth(&self.credentials.access_token)
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Key", &key)
            .header("Sec-WebSocket-Version", "13")
            .header("Accept-Encoding", "identity")
            .timeout(SHORT)
            .send()
            .await
        else {
            return Ok(None);
        };
        self.account
            .session
            .limits
            .headers(response.headers(), Some(&self.model.slug));
        if response.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
            if matches!(
                response.status().as_u16(),
                400 | 403 | 404 | 405 | 426 | 501
            ) {
                self.availability(Availability::Unavailable, None).await?;
            }
            return Ok(None);
        }
        let headers = response.headers();
        let has_token = |name: &str, token: &str| {
            headers
                .get_all(name)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .any(|s| s.split(',').any(|v| v.trim().eq_ignore_ascii_case(token)))
        };
        if !has_token("Upgrade", "websocket")
            || !has_token("Connection", "upgrade")
            || headers.contains_key("Sec-WebSocket-Extensions")
            || headers.contains_key("Sec-WebSocket-Protocol")
            || !headers
                .get("Sec-WebSocket-Accept")
                .is_some_and(|v| v == derive_accept_key(key.as_bytes()).as_str())
        {
            return Ok(None);
        }
        let Ok(stream) = response.upgrade().await else {
            return Ok(None);
        };
        Ok(Some(
            WebSocketStream::from_raw_socket(stream, Role::Client, None).await,
        ))
    }

    async fn begin(&self, body: &Value) -> Result<()> {
        self.provider
            .0
            .state
            .start_attempt(self.account, &self.model.slug, &body["reasoning"])
            .await?;
        self.provider.current(self.account)?.check_inference()?;
        self.attempts.begin();
        Ok(())
    }

    async fn settle(&self, usage: &Value) -> Result<()> {
        self.attempts.settle(usage);
        self.provider
            .0
            .state
            .update(self.account, |a| {
                a.usage.settle(usage);
            })
            .await
    }

    pub(super) async fn request(
        &self,
        body: &mut Value,
        steering: &mut Steering,
        replay: &mut Replay,
    ) -> Result<Option<Terminal>> {
        let session = &self.account.session;
        let scope = body[super::CACHE_KEY]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let grant: [u8; 32] = Sha256::digest(&self.credentials.access_token).into();
        let parked = session
            .sockets
            .checkout(&steering.run, scope.as_deref())
            .await;
        let handoff = parked.as_ref().is_some_and(|(_, finished)| *finished);
        let mut lane = match parked {
            Some((lane, _))
                if lane.model == self.model.slug
                    && lane.expires > Instant::now()
                    && lane.connected.as_ref().is_none_or(|c| c.grant == grant) =>
            {
                lane
            }
            other => Lane {
                model: self.model.slug.clone(),
                expires: Instant::now() + LIFETIME,
                compression: None,
                connected: None,
                cold_reason: other.map(|_| {
                    if handoff {
                        "new_run_same_thread"
                    } else {
                        "ws_reconnect"
                    }
                }),
            },
        };
        let input = body["input"].as_array().context(MISSING_INPUT)?;
        let original_len = input.len();
        let mut prefix = Prefix::new(
            input
                .get(..steering.durable_items)
                .context("Invalid replay boundary")?,
        );
        let mut reply = None;
        let supported = !matches!(self.model.capabilities.websocket, Availability::Unavailable);
        if supported {
            for retry in [false, true] {
                let fields = body
                    .as_object()
                    .context("Expected a ChatGPT request object.")?;
                let input = fields
                    .get("input")
                    .and_then(Value::as_array)
                    .context(MISSING_INPUT)?;
                let mut connection = lane.connected.take();
                let delta = connection.as_ref().and_then(|c| c.delta(input, &prefix));
                let matched = connection.as_ref().map(|c| c.prefix.overlap(&prefix));
                if handoff && delta.is_none() {
                    connection = None;
                    lane.compression = None;
                    lane.cold_reason.get_or_insert("new_run_same_thread");
                } else if delta.is_none()
                    && connection.as_ref().is_some_and(|c| c.pending.is_some())
                {
                    connection = None;
                    lane.cold_reason = Some("steer_retract");
                }
                let reason = if delta.is_some() {
                    None
                } else if retry {
                    Some("ws_reconnect")
                } else if lane.cold_reason.is_some() {
                    lane.cold_reason
                } else if connection
                    .as_ref()
                    .and_then(|c| c.hint.as_ref())
                    .is_some_and(|(index, hint)| prefix.0.get(*index) == Some(hint))
                {
                    Some("reminder_drift")
                } else if connection.is_some() {
                    Some("prefix_mismatch")
                } else {
                    Some("first_turn")
                };
                let route = if delta.is_some() {
                    "ws_delta"
                } else {
                    "ws_full"
                };
                let mut connection = if let Some(connection) = connection {
                    connection
                } else {
                    lane.expires = Instant::now() + LIFETIME;
                    let Some(socket) = self.connect().await? else {
                        break;
                    };
                    Connection {
                        socket,
                        grant,
                        previous: String::new(),
                        prefix: Prefix::default(),
                        hint: None,
                        pending: None,
                    }
                };
                // Each run owns its socket. Named streams are optional and some
                // ChatGPT plan routes reject stream_id.
                let linked = delta.is_some();
                let frame = Command::Create {
                    previous_response_id: delta.as_ref().map(|_| connection.previous.as_str()),
                    input: delta.unwrap_or_else(|| input.iter().collect()),
                    settings: fields
                        .iter()
                        .filter(|(k, _)| !matches!(k.as_str(), "input" | "stream"))
                        .map(|(k, v)| (k.as_str(), v))
                        .collect(),
                }
                .frame()?;
                self.begin(body).await?;
                self.attempts.route(route, reason, matched);
                replay.http_reason = Some("ws_reconnect");
                let outcome = if write(&mut connection.socket, frame, lane.expires).await {
                    self.drive(body, steering, replay, &mut connection, &mut lane)
                        .await?
                } else {
                    Outcome::Reconnect
                };
                match outcome {
                    Outcome::MediaRefused(terminal) => {
                        // The suffix was never accepted. Keep the last completed
                        // prefix, not the fingerprint of the refused request.
                        if linked {
                            lane.connected = Some(connection);
                        }
                        reply = Some(*terminal);
                        break;
                    }
                    Outcome::Reply(terminal) => {
                        if terminal.failure.is_none() && !connection.previous.is_empty() {
                            // The server already holds this turn's reminders. Compare the
                            // next local replay against only durable items, including
                            // any predecessor output and steers added during drive().
                            let input = body["input"].as_array().context(MISSING_INPUT)?;
                            prefix.0.extend(
                                input[original_len..]
                                    .iter()
                                    .chain(output(&terminal.event["response"]))
                                    .map(Fingerprint::of),
                            );
                            connection.hint = (steering.durable_items < original_len).then(|| {
                                (
                                    steering.durable_items,
                                    Fingerprint::of(&input[steering.durable_items]),
                                )
                            });
                            connection.prefix = prefix;
                            lane.connected = Some(connection);
                        }
                        reply = Some(*terminal);
                        break;
                    }
                    Outcome::Reconnect if !retry => continue,
                    _ => break,
                }
            }
        }
        if reply.is_none()
            && !matches!(
                self.model.capabilities.image_compression,
                Availability::Unavailable
            )
            && let Some(compression) = &lane.compression
            && has_image(body)
        {
            body["image"]["context_compression"] = json!(compression);
        }
        if lane.connected.is_some() || lane.compression.is_some() {
            Pool::park(session, steering, scope, lane);
        }
        Ok(reply)
    }

    async fn drive(
        &self,
        body: &mut Value,
        steering: &mut Steering,
        replay: &mut Replay,
        connection: &mut Connection,
        lane: &mut Lane,
    ) -> Result<Outcome> {
        let mut completed = Completed::default();
        let mut active: Option<String> = None;
        let mut sent: Option<Steer> = None;
        let mut accepted: Option<String> = None;
        let mut terminal: Option<Terminal> = None;
        let mut eligible = true;
        let can_steer = !matches!(self.model.capabilities.steering, Availability::Unavailable);
        let mut first = true;
        let mut recover = Outcome::Http;
        // A previous pending steer was omitted from this delta. A late refusal
        // invalidates that optimization and requires the complete local input.
        let pending = connection.pending.take();
        let mut previous = std::mem::take(&mut connection.previous);
        let socket = &mut connection.socket;
        loop {
            let until = if terminal.is_some() { SHORT } else { IDLE };
            let frame = tokio::select! {
                Some(msg) = steering.inbox.recv(), if can_steer && active.is_some() && sent.is_none() && eligible && terminal.is_none() => {
                    if msg.revoke.is_cancelled() { continue; }
                    let frame = Command::Steer {
                        previous_response_id: active.as_deref().context("Missing active response.")?,
                        input:&msg.input,
                    }.frame()?;
                    sent = Some(msg);
                    if !write(socket,frame, lane.expires).await { break; }
                    continue;
                }
                result = timeout_at(lane.expires.min(Instant::now()+until),socket.next()) => result,
            };
            let data = match frame {
                Ok(Some(Ok(Message::Text(text)))) => text,
                Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
                _ => {
                    if active.is_none() && terminal.is_none() {
                        recover = Outcome::Reconnect;
                    }
                    break;
                }
            };
            if first {
                self.attempts.first_byte();
                first = false;
            }
            let mut event: Value =
                serde_json::from_str(&data).context("Malformed ChatGPT socket event.")?;
            ensure!(
                event.get("stream_id").is_none_or(|s| s == "main"),
                "Unexpected ChatGPT response stream."
            );
            // Admission errors can follow transport metadata. Any other event
            // makes it unsafe to resume the previous response after a refusal.
            if !matches!(
                event["type"].as_str(),
                Some("codex.response.metadata" | "codex.rate_limits" | "rate_limits" | "error")
            ) {
                previous.clear();
            }
            self.account.session.limits.event(&event, &self.model.slug);
            match event["type"].as_str() {
                Some("response.created") => {
                    if let Some(done) = terminal.take() {
                        let Some(msg) = sent.take().filter(|_| accepted.take().is_some()) else {
                            bail!("Unexpected ChatGPT continuation.")
                        };
                        self.settle(&done.usage).await?;
                        self.begin(body).await?;
                        self.attempts.reason("in_flight_steer");
                        replay
                            .extend(
                                self.events,
                                body,
                                output(&done.event["response"]),
                                Some(msg),
                            )
                            .await?;
                        completed = Completed::default();
                    } else {
                        ensure!(active.is_none(), "Overlapping ChatGPT responses.");
                        if !matches!(self.model.capabilities.websocket, Availability::Verified) {
                            self.availability(Availability::Verified, None).await?;
                        }
                    }
                    active = Some(
                        event["response"]["id"]
                            .as_str()
                            .context("Missing ChatGPT response ID.")?
                            .to_owned(),
                    );
                    event["helix_steer"] = json!(can_steer && eligible);
                    send(self.events, event).await?;
                    continue;
                }
                Some("response.steer.accepted") => {
                    let Some(msg) = sent.as_mut() else { continue };
                    ensure!(
                        accepted.is_none()
                            && event["steer"]["previous_response_id"] == json!(active),
                        "Unexpected steering acknowledgement."
                    );
                    accepted = Some(
                        event["steer"]["id"]
                            .as_str()
                            .context("Missing steering ID.")?
                            .to_owned(),
                    );
                    event["helix_id"] = json!(msg.id);
                    send(self.events, event).await?;
                    if !(&mut msg.accepted).await.unwrap_or(false) || msg.revoke.is_cancelled() {
                        self.attempts.reason("steer_retract");
                        replay.http_reason = Some("steer_retract");
                        // The service has already applied a retraction or edit.
                        // Finish the predecessor, but never dispatch the successor.
                        sent = None;
                        eligible = false;
                        accepted = None;
                    } else {
                        self.availability(Availability::Verified, Some(Availability::Verified))
                            .await?;
                        continue;
                    }
                }
                Some("response.steer.failed") => {
                    let reason = event["error"]["code"]
                        .as_str()
                        .or_else(|| event["steer"]["error"]["code"].as_str());
                    if matches!(reason, Some("steering_not_supported" | UNSUPPORTED)) {
                        self.availability(Availability::Verified, Some(Availability::Unavailable))
                            .await?;
                    }
                    if pending
                        .as_ref()
                        .is_some_and(|(id, _)| event["steer"]["id"] == *id)
                    {
                        break;
                    }
                    let Some(msg) = sent.take() else { continue };
                    ensure!(
                        accepted.is_none() || event["steer"]["id"] == json!(accepted),
                        "Unexpected rejected steering ID."
                    );
                    accepted = None;
                    eligible = false;
                    event["helix_id"] = json!(msg.id);
                    send(self.events, event).await?;
                }
                Some("response.steer.pending") => {
                    let id = accepted.take().context("Unexpected pending steering ID.")?;
                    ensure!(
                        event["reason"] == "waiting_for_required_input"
                            && event["steer"]["id"] == id,
                        "Unexpected pending steering ID."
                    );
                    let msg = sent.take().context("Missing steering input.")?;
                    let done = terminal
                        .as_ref()
                        .context("Missing response for pending steering.")?;
                    connection.pending = Some((id, Prefix::new(&msg.input)));
                    event["helix_id"] = json!(msg.id);
                    send(self.events, event).await?;
                    replay.steers.push(json!({
                        "id":msg.id,
                        "index":replay.output.len()+output(&done.event["response"]).len(),
                        "pending":true
                    }));
                }
                _ => {
                    let steered = event["type"] == "response.incomplete"
                        && event["response"]["incomplete_details"]["reason"] == "steered";
                    if steered {
                        ensure!(sent.is_some() || !eligible, "Unexpected steered response.");
                        send(self.events, event.clone()).await?;
                        finish_steered(&mut event, &mut completed);
                    }
                    let status = event["status"]
                        .as_u64()
                        .and_then(|n| n.try_into().ok())
                        .unwrap_or(200);
                    let Some(mut done) =
                        completed.consume(&mut event, status, None, self.credentials)?
                    else {
                        forward(self.events, event, replay.output.len()).await?;
                        continue;
                    };
                    if let Some(error) = &mut done.failure {
                        error.before_work = active.is_none()
                            && done.usage.is_null()
                            && done.event["type"] == "error";
                        match error.code.as_str() {
                            "previous_response_not_found"
                            | "websocket_connection_limit_reached"
                            | "websocket_stream_limit_reached" => {
                                recover = Outcome::Reconnect;
                                break;
                            }
                            // A refusal of a named optional tool, media or cache key
                            // says nothing about WebSocket support. Use the normal
                            // admission path to remember only that feature.
                            _ if error.before_work && error.media_refusal(body).is_some() => {
                                done.event = Value::Null;
                                if !previous.is_empty() && pending.is_none() {
                                    connection.previous = previous;
                                    return Ok(Outcome::MediaRefused(Box::new(done)));
                                }
                            }
                            UNSUPPORTED
                                if error.before_work && error.optional_refusal(body).is_some() =>
                            {
                                done.event = Value::Null;
                            }
                            UNSUPPORTED | "steering_not_supported" | "invalid_stream_id"
                                if error.before_work =>
                            {
                                // The plan can reject a particular input on both transports.
                                // Try HTTP once without disabling a working socket for later turns.
                                if error.code != UNSUPPORTED {
                                    self.availability(Availability::Unavailable, None).await?;
                                }
                                replay.http_reason = Some("ws_unavailable");
                                break;
                            }
                            _ if error.before_work => done.event = Value::Null,
                            _ => {}
                        }
                        return Ok(Outcome::Reply(Box::new(done)));
                    }
                    let response = &done.event["response"];
                    ensure!(
                        active.is_some() && response["id"] == json!(active),
                        "Unexpected ChatGPT completion ID."
                    );
                    if let Some(ModeError::InvalidReply(reason)) = check_mode(body, &done, None) {
                        self.settle(&done.usage).await?;
                        bail!("{reason}");
                    }
                    if let Some(compression @ ("enabled" | "disabled")) =
                        response["image"]["context_compression"].as_str()
                    {
                        lane.compression = Some(compression.to_owned());
                    }
                    terminal = Some(done);
                }
            }
            if sent.is_none()
                && let Some(done) = terminal.take()
            {
                if eligible {
                    connection.previous = active.context("Missing active response.")?;
                } else if output(&done.event["response"]).is_empty() {
                    // Retraction or refusal after an immediate steer left no
                    // completed item to run. Resume from the original request.
                    self.settle(&done.usage).await?;
                    completed = Completed::default();
                    break;
                }
                return Ok(Outcome::Reply(Box::new(done)));
            }
        }
        if let Some(msg) = sent {
            let event = json!({
                "type":"response.steer.failed","helix_id":msg.id,"error":{"code":"connection_lost"}
            });
            send(self.events, event).await?;
        }
        if let Some(done) = terminal {
            // The complete predecessor can still run its client calls. Local
            // intake owns the unapplied user message on the next request.
            if !output(&done.event["response"]).is_empty() {
                return Ok(Outcome::Reply(Box::new(done)));
            }
            self.settle(&done.usage).await?;
            completed = Completed::default();
        }
        if active.is_some() {
            let partial: Vec<_> = completed
                .0
                .into_iter()
                .enumerate()
                .take_while(|(pos, (index, item))| {
                    *pos as u64 == *index
                        && item.get("status").is_none_or(|s| s == "completed")
                        && item["type"] != "function_call"
                        && item["execution"] != "client"
                })
                .map(|(_, (_, item))| item)
                .collect();
            if !partial.is_empty() {
                replay.extend(self.events, body, &partial, None).await?;
            }
            send(
                self.events,
                json!({"type":"helix.replay","index":replay.output.len()}),
            )
            .await?;
        }
        Ok(recover)
    }
}

async fn write(socket: &mut Socket, frame: Message, expires: Instant) -> bool {
    matches!(
        timeout_at(expires.min(Instant::now() + IDLE), socket.send(frame)).await,
        Ok(Ok(()))
    )
}
