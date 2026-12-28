//! Only registration metadata goes on disk. Keychain items are bound to an
//! installation, an issued client and a verified subject, never an email.
use crate::limits::PlanLimits;
use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::ErrorKind,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zeroize::ZeroizeOnDrop;

pub(crate) const USAGE_URL: &str = "https://chatgpt.com/settings/usage";
pub(crate) const NO_ASTRA: &str = "GPT-6.3 Astra is unavailable for this ChatGPT account. Choose another model or refresh the model list.";
pub(crate) const PERMISSION: &str = "chatgpt.tokens.use.direct";
pub(crate) const LIMIT: &str = "ChatGPT usage limit reached. Manage usage at https://chatgpt.com/settings/usage and resume when ready.";

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Usage {
    requests: u64,
    input_tokens: u64,
    output_tokens: u64,
    cached_tokens: u64,
    cache_write_tokens: u64,
    cache_write_30m_tokens: u64,
    cache_write_12h_tokens: u64,
    cache_write_reports: u64,
    cache_write_splits: u64,
    missing_usage: u64,
    missing_input_tokens: u64,
    missing_output_tokens: u64,
    missing_cached_tokens: u64,
}

impl Usage {
    // An interrupted or cancelled request may still consume the user's plan.
    // Start with missing metrics and settle only those the server returns.
    fn begin(&mut self) {
        // Saved totals can already be at the integer limit. As with tokens,
        // saturate each counter independently so the account remains usable.
        self.requests = self.requests.saturating_add(1);
        self.missing_usage = self.missing_usage.saturating_add(1);
        self.missing_input_tokens = self.missing_input_tokens.saturating_add(1);
        self.missing_output_tokens = self.missing_output_tokens.saturating_add(1);
        self.missing_cached_tokens = self.missing_cached_tokens.saturating_add(1);
    }

    /// Returns true when all three counters were reported, including zeroes.
    pub fn settle(&mut self, usage: &Value) -> bool {
        let input = usage["input_tokens"].as_u64();
        let output = usage["output_tokens"].as_u64();
        let details = &usage["input_tokens_details"];
        let cached = details["cached_tokens"].as_u64();
        // Writes are a subset of uncached input, not additional input.
        // Older plan responses can omit either the total or its TTL split.
        if let Some(total) = details["cache_write_tokens"].as_u64()
            && input.is_none_or(|n| total <= n.saturating_sub(cached.unwrap_or(0)))
        {
            self.cache_write_reports = self.cache_write_reports.saturating_add(1);
            self.cache_write_tokens = self.cache_write_tokens.saturating_add(total);
            let split = &details["cache_write_tokens_details"];
            if let Some(short) = split["ttl_30m_tokens"].as_u64()
                && let Some(long) = split["ttl_12h_tokens"].as_u64()
                && short.checked_add(long) == Some(total)
            {
                self.cache_write_splits = self.cache_write_splits.saturating_add(1);
                self.cache_write_30m_tokens = self.cache_write_30m_tokens.saturating_add(short);
                self.cache_write_12h_tokens = self.cache_write_12h_tokens.saturating_add(long);
            }
        }
        self.input_tokens = self.input_tokens.saturating_add(input.unwrap_or_default());
        self.output_tokens = self
            .output_tokens
            .saturating_add(output.unwrap_or_default());
        self.cached_tokens = self
            .cached_tokens
            .saturating_add(cached.unwrap_or_default());
        self.missing_usage -= u64::from(input.is_some() && output.is_some());
        self.missing_input_tokens -= u64::from(input.is_some());
        self.missing_output_tokens -= u64::from(output.is_some());
        self.missing_cached_tokens -= u64::from(cached.is_some());
        input.is_some() && output.is_some() && cached.is_some()
    }

    fn report(&self) -> Value {
        let mut value = json!(self);
        // A partial total cannot price a request with multiple attempts.
        // Registrations from older versions have no historical write reports.
        if self.requests == 0 || self.cache_write_reports != self.requests {
            value["cache_write_tokens"] = Value::Null;
        }
        if self.requests == 0 || self.cache_write_splits != self.requests {
            value["cache_write_30m_tokens"] = Value::Null;
            value["cache_write_12h_tokens"] = Value::Null;
        }
        value
    }

    fn display(&self) -> Value {
        let mut value = self.report();
        if self.input_tokens > 0 && self.missing_cached_tokens < self.requests {
            value["cache_ratio"] = json!(self.cached_tokens as f64 / self.input_tokens as f64);
        } else {
            value["cache_ratio"] = Value::Null;
        }
        value
    }
}

/// Share clones within a run. Distinct handles keep simultaneous conversations
/// independent even when they use the same ChatGPT registration.
#[derive(Default, Clone)]
pub struct Attempts(Arc<Mutex<RunUsage>>);

#[derive(Default)]
struct RunUsage {
    counts: Usage,
    incomplete: u64,
    transport: Value,
    sent: Option<Instant>,
    first_byte: Option<Instant>,
    finished: Option<Instant>,
}

impl Attempts {
    fn run(&self) -> MutexGuard<'_, RunUsage> {
        // Preserve partial measurements even if a previous observer panicked.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts every dispatched inference attempt. A pending or interrupted
    /// attempt counts as incomplete until a terminal event supplies metrics.
    pub fn snapshot(&self) -> Value {
        let run = self.run();
        let mut value = run.counts.report();
        value["incomplete"] = json!(run.incomplete);
        value
    }

    /// Attempts dispatched and, if streaming began, time to the first body
    /// byte and time in the stream. Admission retries count towards the wait.
    /// If interrupted, use the time the caller stopped polling the response.
    pub fn timings(&self, stopped: Instant) -> (u64, Option<(Duration, Duration)>) {
        let run = self.run();
        let times = run
            .sent
            .zip(run.first_byte)
            .map(|(sent, first)| (first - sent, run.finished.unwrap_or(stopped) - first));
        (run.counts.requests, times)
    }

    /// Last dispatch for this logical request. Usage still includes all attempts.
    pub fn transport(&self) -> Value {
        self.run().transport.clone()
    }

    pub(crate) fn route(
        &self,
        transport: &str,
        reason: Option<&str>,
        prefix: Option<(usize, usize)>,
    ) {
        self.run().transport = json!({
            "transport":transport,"previous_response_id":transport=="ws_delta",
            "matched_prefix_bytes":prefix.map(|(matched,_)|matched),
            "matched_prefix_ratio":prefix.map(|(matched,total)|matched as f64/total.max(1) as f64),
            "replay_reason":reason
        });
    }

    pub(crate) fn reason(&self, reason: &str) {
        self.run().transport["replay_reason"] = json!(reason);
    }

    pub(crate) fn begin(&self) {
        let mut run = self.run();
        run.counts.begin();
        run.incomplete += 1;
        run.sent.get_or_insert_with(Instant::now);
    }

    pub(crate) fn first_byte(&self) {
        self.run().first_byte = Some(Instant::now());
    }

    pub(crate) fn settle(&self, usage: &Value) {
        let mut run = self.run();
        if run.first_byte.is_some() {
            run.finished = Some(Instant::now());
        }
        if run.counts.settle(usage) {
            run.incomplete -= 1;
        }
    }
}

#[derive(Default, Clone, Copy, Serialize, Deserialize)]
pub(crate) enum Availability {
    #[default]
    #[serde(rename = "Not tested")]
    NotTested,
    Verified,
    Unavailable,
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub(crate) struct Capabilities {
    pub chat: Availability,
    pub web_search: Availability,
    #[serde(default)]
    pub search_sources: Availability,
    pub persistent: Availability,
    #[serde(default)]
    pub reasoning_summary: Availability,
    /// A completed request accepted the field. Only usage can show a cache hit.
    #[serde(default)]
    pub prompt_cache_key: Availability,
    /// HTTP recovery can reject the cache hint even when WebSocket returns it.
    #[serde(default)]
    pub image_compression: Availability,
    #[serde(default)]
    pub websocket: Availability,
    #[serde(default)]
    pub steering: Availability,
}

/// A speed the account's catalog offers for a model. The catalog names and
/// describes it, so a new one needs no change here.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct SpeedTier {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub note: String,
    /// ChatGPT refused it although the catalog lists it.
    #[serde(default)]
    pub refused: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Model {
    pub slug: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_levels: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
    #[serde(default)]
    pub advertises_persistent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_persistent: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistent_reason: Option<String>,
    #[serde(default)]
    pub speed_tiers: Vec<SpeedTier>,
    /// The id and note of the only tier that earlier versions kept.
    #[serde(default, skip_serializing)]
    pub fast_tier: Option<(String, String)>,
}

impl Model {
    pub const EFFORTS: [&'static str; 7] =
        ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

    fn efforts(&self) -> Vec<&'static str> {
        Self::EFFORTS
            .into_iter()
            .filter(|effort| match &self.effort_levels {
                Some(levels) => levels.iter().any(|level| level == effort),
                // Old Astra registrations predate effort metadata. Other models
                // may have no reasoning setting at all. Leave them on Default.
                None => {
                    self.default_effort.as_deref() == Some(*effort)
                        || (self.is_astra() && !matches!(*effort, "none" | "minimal"))
                }
            })
            .collect()
    }

    fn is_astra(&self) -> bool {
        self.slug == "gpt-6.3-astra"
            || self.display_name.eq_ignore_ascii_case("GPT-6.3 Astra")
            || self.display_name.eq_ignore_ascii_case("GPT-6.3-Astra")
    }

    fn persistent_available(&self) -> Option<bool> {
        if self.supports_persistent == Some(false) {
            return Some(false);
        }
        match self.capabilities.persistent {
            Availability::Verified => Some(true),
            Availability::Unavailable => Some(false),
            Availability::NotTested => self.supports_persistent.or_else(|| {
                if self.advertises_persistent {
                    Some(true)
                } else if !self.is_astra() && self.effort_levels.is_some() {
                    Some(false)
                } else {
                    None
                }
            }),
        }
    }

    pub fn speeds(&self) -> impl Iterator<Item = &SpeedTier> {
        self.speed_tiers.iter().filter(|tier| !tier.refused)
    }

    fn check_reasoning(&self, reasoning: &Value) -> Result<()> {
        if let Some(effort) = reasoning.get("effort") {
            ensure!(
                self.efforts().iter().any(|s| effort == s),
                "The selected model does not offer that reasoning effort. Choose an available effort."
            );
        }
        if reasoning.pointer("/experimental/persistent").is_some()
            && self.persistent_available() == Some(false)
        {
            return Err(anyhow!("{}", self.persistent_reason.as_deref().unwrap_or("Native Persistent is unavailable for this model. Choose a fixed effort or refresh the catalog.")));
        }
        Ok(())
    }

    pub fn public(&self) -> Value {
        let efforts = self.efforts();
        let default = self
            .default_effort
            .as_deref()
            .filter(|level| efforts.contains(level));
        json!({
            "slug":self.slug,"display_name":self.display_name,
            "effort_levels":efforts,"default_effort":default,
            "context_window":self.context_window,"capabilities":self.capabilities,
            "persistent_available":self.persistent_available(),"persistent_reason":self.persistent_reason,
            "speed_tiers":self.speeds()
                .map(|tier| json!({"id":tier.id,"name":tier.name,"note":tier.note}))
                .collect::<Vec<_>>()
        })
    }
}

#[derive(Default)]
pub(crate) struct Session {
    pub end: CancellationToken,
    pub sockets: crate::chat::ws::Pool,
    pub renew: tokio::sync::Mutex<()>,
    pub catalog: tokio::sync::Mutex<Option<tokio::time::Instant>>,
    pub limits: PlanLimits,
    pub last_limits_check: tokio::sync::Mutex<Option<(tokio::time::Instant, bool)>>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Account {
    pub id: String,
    pub client_id: String,
    pub subject: String,
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub connected: bool,
    pub plan_enabled: bool,
    pub usage_limited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    usage_resets_at: Option<i64>,
    pub pending_removal: bool,
    pub models: Vec<Model>,
    // Earlier versions saved Astra's capabilities on the account. Keep the
    // projection readable during rollback as well as on the first upgrade.
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistent_reason: Option<String>,
    pub usage: Usage,
    pub notice: Option<String>,
    #[serde(skip)]
    pub session: Arc<Session>,
}

impl Account {
    pub fn register(client_id: String, subject: String, email: Option<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            client_id,
            subject,
            email,
            display_name: None,
            connected: false,
            plan_enabled: false,
            usage_limited: false,
            usage_resets_at: None,
            pending_removal: false,
            models: vec![],
            capabilities: Capabilities::default(),
            persistent_reason: None,
            usage: Usage::default(),
            notice: None,
            session: Arc::default(),
        }
    }

    fn astra(&self) -> Option<&Model> {
        self.models.iter().find(|m| m.is_astra())
    }

    pub fn model(&self) -> Option<&str> {
        self.astra().map(|m| m.slug.as_str())
    }

    pub fn resolve_model(&self, slug: Option<&str>) -> Result<&Model> {
        match slug {
            None => self.astra().context(NO_ASTRA),
            Some(slug) => self.models.iter().find(|m| m.slug == slug)
                .context("The selected model is unavailable for this ChatGPT account. Choose another model or refresh the model list."),
        }
    }

    pub fn check_plan(&self) -> Result<()> {
        ensure!(
            self.connected && !self.session.end.is_cancelled(),
            "Sign in with ChatGPT to continue."
        );
        ensure!(
            self.plan_enabled,
            "ChatGPT plan usage is disabled. Sign in again to enable it."
        );
        Ok(())
    }

    pub fn check_inference(&self) -> Result<()> {
        self.check_plan()?;
        ensure!(!self.paused_at(chrono::Utc::now().timestamp()), LIMIT);
        Ok(())
    }

    fn paused_at(&self, now: i64) -> bool {
        self.usage_limited && self.usage_resets_at.is_none_or(|deadline| now < deadline)
    }

    pub fn pause_usage(&mut self, reset: Option<i64>) {
        self.usage_limited = true;
        // A second refusal (including a failed Check again) can omit a
        // deadline already supplied by the first one.
        self.usage_resets_at = reset.or(self.usage_resets_at).or_else(|| {
            self.session
                .limits
                .exhausted_until(chrono::Utc::now().timestamp())
        });
        self.notice = Some(LIMIT.into());
    }

    pub fn resume_usage(&mut self) {
        self.usage_limited = false;
        self.usage_resets_at = None;
        if self.notice.as_deref() == Some(LIMIT) {
            self.notice = None;
        }
    }

    fn public(&self) -> Value {
        let name = self.display_name.as_deref().unwrap_or("ChatGPT");
        json!({
            "id":self.id,
            "display_name":self.display_name,
            "label":format!("{name} · {}", self.id.get(..8).unwrap_or(&self.id)),
            "connected": self.connected && !self.session.end.is_cancelled(),
            "plan_enabled":self.plan_enabled,
            "usage_limited":self.usage_limited,
            "usage_resets_at":self.usage_resets_at,
            "pending_removal":self.pending_removal,
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Registry {
    host_id: String,
    accounts: Vec<Account>,
    active: Option<String>,
    acknowledged: bool,
}

impl Registry {
    fn expire_usage_pauses(&mut self, now: i64) {
        for account in &mut self.accounts {
            if account.usage_limited && !account.paused_at(now) {
                account.resume_usage();
            }
        }
    }

    fn account(&self, id: &str) -> Result<&Account> {
        self.accounts
            .iter()
            .find(|p| p.id == id)
            .context("Select a saved ChatGPT account.")
    }

    fn same_session(&mut self, account: &Account) -> Result<&mut Account> {
        let current = self
            .accounts
            .iter_mut()
            .find(|a| a.id == account.id)
            .context("Unknown ChatGPT account.")?;
        ensure!(
            Arc::ptr_eq(&current.session, &account.session),
            "ChatGPT session has changed."
        );
        Ok(current)
    }
}

/// A held lock also excludes a second service process from rotating a token.
pub(crate) struct State {
    _lease: File,
    path: PathBuf,
    pub host: String,
    registry: Mutex<Registry>,
    writer: Arc<tokio::sync::Semaphore>,
}

impl State {
    pub fn open(root: &Path) -> Result<Self> {
        let dir = root.join("chatgpt");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        let lease = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(dir.join("session.lock"))?;
        lease
            .try_lock()
            .context("Another Helix service owns this ChatGPT session.")?;
        let path = dir.join("registrations.json");
        let mut registry: Registry = match File::open(&path) {
            Ok(file) => {
                serde_json::from_reader(file).context("Cannot read saved ChatGPT registrations.")?
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let fresh = Registry {
                    host_id: Uuid::new_v4().urn().to_string(),
                    accounts: vec![],
                    active: None,
                    acknowledged: false,
                };
                Self::persist(&path, &fresh)?;
                fresh
            }
            Err(e) => return Err(e.into()),
        };
        ensure!(
            registry.host_id.starts_with("urn:uuid:")
                && Uuid::parse_str(&registry.host_id)?.get_version_num() == 4,
            "Invalid ChatGPT host registration."
        );
        for account in &mut registry.accounts {
            // Until the next catalog, keep the speed that was already offered.
            for model in &mut account.models {
                if let Some((id, note)) = model.fast_tier.take()
                    && model.speed_tiers.is_empty()
                {
                    model.speed_tiers.push(SpeedTier {
                        id,
                        name: "Fast".into(),
                        note,
                        refused: false,
                    });
                }
            }
            if let Some(model) = account.models.iter_mut().find(|m| m.is_astra()) {
                model.capabilities = account.capabilities.clone();
                model.persistent_reason = account.persistent_reason.clone();
            }
        }
        Ok(Self {
            _lease: lease,
            path,
            host: registry.host_id.clone(),
            registry: Mutex::new(registry),
            writer: Arc::new(tokio::sync::Semaphore::new(1)),
        })
    }

    fn persist(path: &Path, registry: &Registry) -> Result<()> {
        let dir = path
            .parent()
            .context("Missing ChatGPT registration directory.")?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut file, registry)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }

    fn registry(&self) -> MutexGuard<'_, Registry> {
        // Account changes publish a whole saved copy. The only in-place edit
        // on a shared registry expires elapsed pauses and is safe to repeat.
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // During open the registry is still private to the blocking startup task.
    pub fn finish_removal(&mut self, account: &Account, notice: &str) -> Result<()> {
        let registry = self
            .registry
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        let saved = registry.same_session(account)?;
        saved.pending_removal = false;
        saved.notice = Some(notice.into());
        Self::persist(&self.path, registry)
    }

    async fn transaction(
        self: &Arc<Self>,
        change: impl FnOnce(&mut Registry) -> Result<()>,
    ) -> Result<()> {
        let permit = self.writer.clone().acquire_owned().await?;
        let mut next = self.registry().clone();
        next.expire_usage_pauses(chrono::Utc::now().timestamp());
        change(&mut next)?;
        // Cancellation after submission must not release the writer or the file
        // lease between rename and publication. Readers see the last saved state.
        let state = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            Self::persist(&state.path, &next)?;
            *state.registry() = next;
            Ok(())
        })
        .await?
    }

    pub fn get(&self, id: &str) -> Result<Account> {
        self.registry().account(id).cloned()
    }

    pub fn selected(&self, args: &Value) -> Result<Account> {
        let registry = self.registry();
        let id = match args.get("account") {
            None | Some(Value::Null) => registry.active.as_deref(),
            Some(id) => id.as_str(),
        }
        .context("Select a ChatGPT account first.")?;
        registry.account(id).cloned()
    }

    pub async fn select(self: &Arc<Self>, account: &Account) -> Result<()> {
        self.transaction(|r| {
            r.active = Some(account.id.clone());
            Ok(())
        })
        .await
    }

    pub async fn acknowledge(self: &Arc<Self>) -> Result<()> {
        self.transaction(|r| {
            let id = r.active.as_deref().context("Sign in with ChatGPT first.")?;
            r.account(id)?.check_plan()?;
            r.acknowledged = true;
            Ok(())
        })
        .await
    }

    pub async fn update(
        self: &Arc<Self>,
        account: &Account,
        change: impl FnOnce(&mut Account),
    ) -> Result<()> {
        self.transaction(|r| {
            let a = r.same_session(account)?;
            change(a);
            a.capabilities = a
                .astra()
                .map(|m| m.capabilities.clone())
                .unwrap_or_default();
            a.persistent_reason = a.astra().and_then(|m| m.persistent_reason.clone());
            Ok(())
        })
        .await
    }

    pub async fn start_attempt(
        self: &Arc<Self>,
        account: &Account,
        slug: &str,
        reasoning: &Value,
    ) -> Result<()> {
        self.transaction(|r| {
            let a = r.same_session(account)?;
            a.check_inference()?;
            a.resolve_model(Some(slug))?.check_reasoning(reasoning)?;
            a.usage.begin();
            Ok(())
        })
        .await
    }

    pub async fn connect(self: &Arc<Self>, account: &mut Account) -> Result<()> {
        self.transaction(|r| {
            r.active = Some(account.id.clone());
            if let Some(a) = r.accounts.iter_mut().find(|a| a.id == account.id) {
                // Include usage published while this sign-in waited for the writer.
                account.usage = a.usage.clone();
                *a = account.clone();
            } else {
                ensure!(
                    !r.accounts.iter().any(|a| a.client_id == account.client_id),
                    "This ChatGPT registration already exists. Sign in to its saved account."
                );
                r.accounts.push(account.clone());
            }
            Ok(())
        })
        .await
    }

    pub fn all(&self) -> Vec<Account> {
        self.registry().accounts.clone()
    }

    pub fn key(&self, a: &Account) -> String {
        // A tuple of UTF-8 strings always encodes as JSON and Vec has no I/O failure.
        let data =
            serde_json::to_vec(&(&self.host, &a.client_id, &a.subject)).expect("JSON string tuple");
        format!("{:x}", Sha256::digest(data))
    }

    pub fn status(&self) -> Value {
        self.status_at(chrono::Utc::now().timestamp())
    }

    pub(crate) fn status_at(&self, now: i64) -> Value {
        let mut registry = self.registry();
        // A status read stays local. The next ordinary write persists the
        // cleared flag. Until then the saved deadline survives any restart.
        registry.expire_usage_pauses(now);
        let current = registry
            .active
            .as_deref()
            .and_then(|id| registry.account(id).ok());
        let mut value = current.map_or_else(
            || {
                json!({
                    "connected":false, "plan_enabled":false, "usage_limited":false, "usage_resets_at":null,
                    "pending_removal":false, "label":null, "display_name":null
                })
            },
            Account::public,
        );
        value["account"] = json!(registry.active);
        value["accounts"] = json!(
            registry
                .accounts
                .iter()
                .map(Account::public)
                .collect::<Vec<_>>()
        );
        value["usage_url"] = json!(USAGE_URL);
        value["welcome"] =
            json!(!registry.acknowledged && current.is_some_and(|a| a.check_plan().is_ok()));
        value["models"] = current.map_or_else(
            || json!([]),
            |a| Value::Array(a.models.iter().map(Model::public).collect()),
        );
        value["model"] = json!(current.and_then(Account::model));
        let connected = current.filter(|a| a.check_plan().is_ok());
        let model = connected.and_then(Account::astra);
        let efforts = model.map(Model::efforts).unwrap_or_default();
        value["default_effort"] = json!(
            model
                .and_then(|m| m.default_effort.as_deref())
                .filter(|effort| efforts.contains(effort))
        );
        value["effort_levels"] = json!(efforts);
        value["persistent_available"] = json!(model.and_then(Model::persistent_available));
        value["persistent_reason"] = json!(connected.and_then(|a| a.persistent_reason.as_deref()));
        value["limits"] = connected.map_or(Value::Null, |a| a.session.limits.snapshot(&a.id, now));
        value["capabilities"] = json!(
            current
                .map(|a| &a.capabilities)
                .unwrap_or(&Capabilities::default())
        );
        value["notice"] = json!(current.and_then(|a| a.notice.as_deref()));
        value["usage"] = current
            .map(|a| &a.usage)
            .unwrap_or(&Usage::default())
            .display();
        value
    }
}

#[derive(Serialize, Deserialize, ZeroizeOnDrop)]
pub(crate) struct Credentials {
    pub access_token: String,
    pub refresh_token: String,
    pub id_token: String,
    pub scope: String,
    pub expires_at: i64,
    pub earliest_refresh_at: i64,
}

impl Credentials {
    pub fn can_infer(&self) -> bool {
        self.scope.split_ascii_whitespace().any(|s| s == PERMISSION)
    }
}

pub(crate) trait Vault: Send + Sync {
    fn read(&self, key: &str) -> Result<Option<Credentials>>;
    fn replace(&self, key: &str, credentials: &Credentials) -> Result<()>;
    fn remove(&self, key: &str) -> Result<()>;
}

pub(crate) struct Keychain;

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };
    use zeroize::Zeroizing;

    const SERVICE: &str = "Helix ChatGPT";
    const NOT_FOUND: i32 = -25300;

    impl Vault for Keychain {
        fn read(&self, key: &str) -> Result<Option<Credentials>> {
            match get_generic_password(SERVICE, key) {
                Ok(bytes) => serde_json::from_slice(&Zeroizing::new(bytes))
                    .map(Some)
                    .map_err(|_| anyhow!("Invalid ChatGPT Keychain item. Sign in again.")),
                Err(e) if e.code() == NOT_FOUND => Ok(None),
                Err(e) => Err(e).context("Keychain access failed. Unlock your login keychain."),
            }
        }
        fn replace(&self, key: &str, credentials: &Credentials) -> Result<()> {
            let bytes = Zeroizing::new(serde_json::to_vec(credentials)?);
            set_generic_password(SERVICE, key, &bytes)
                .context("Cannot save the ChatGPT session to Keychain.")
        }
        fn remove(&self, key: &str) -> Result<()> {
            match delete_generic_password(SERVICE, key) {
                Ok(()) => Ok(()),
                Err(e) if e.code() == NOT_FOUND => Ok(()),
                Err(e) => {
                    Err(e).context("Sign-out incomplete. Unlock Keychain and sign out again.")
                }
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl Vault for Keychain {
    fn read(&self, _: &str) -> Result<Option<Credentials>> {
        Err(anyhow!("macOS Keychain is required."))
    }
    fn replace(&self, _: &str, _: &Credentials) -> Result<()> {
        Err(anyhow!("macOS Keychain is required."))
    }
    fn remove(&self, _: &str) -> Result<()> {
        Err(anyhow!("macOS Keychain is required."))
    }
}
