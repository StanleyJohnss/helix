//! ChatGPT-plan-only provider. All operations except interactive account
//! selection are pinned to a local registration and its current session.
#[cfg(test)]
#[path = "../../../scripts/fuzz.rs"]
mod fuzz;

mod chat;
mod limits;
mod net;
mod oauth;
mod state;

use anyhow::{Context, Result, anyhow, bail, ensure};
#[cfg(feature = "fixture")]
pub use chat::wire;
pub use chat::{
    Interruption, interruption, prompt_cache_key, rejected_media, rejected_working_note,
};
use chrono::Utc;
use net::Http;
pub use net::lost_connection;
use oauth::{Attempt, OAuthError};
use serde_json::Value;
pub use state::Attempts;
use state::{Account, Credentials, Keychain, State, Vault};
use std::{
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

pub use chat::too_long;
pub use chat::ws::{Steer, Steering};
use tokio::sync::{Mutex as AsyncMutex, mpsc};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct Provider(Arc<Inner>);

struct Inner {
    state: Arc<State>,
    http: Http,
    vault: Arc<dyn Vault>,
    account_change: AsyncMutex<()>,
    pending: Mutex<Option<CancellationToken>>,
}

const REVOCATION_UNKNOWN: &str = "Signed out locally. Remote revocation was not confirmed. Disconnect Helix in ChatGPT settings.";

impl Provider {
    pub fn new(root: &Path) -> Result<Self> {
        Self::open(root, Http::production()?, Arc::new(Keychain))
    }

    fn open(root: &Path, http: Http, vault: Arc<dyn Vault>) -> Result<Self> {
        let mut state = State::open(root)?;
        for account in state.all().iter().filter(|a| a.pending_removal) {
            // If the service stopped mid sign-out, never resume the old session.
            if vault.remove(&state.key(account)).is_ok() {
                state.finish_removal(account, REVOCATION_UNKNOWN)?;
            }
        }
        Ok(Self(Arc::new(Inner {
            state: Arc::new(state),
            http,
            vault,
            account_change: AsyncMutex::default(),
            pending: Mutex::default(),
        })))
    }

    /// Cached and credential-free. Does not contact a provider, use a model or
    /// trigger a Keychain prompt.
    pub fn status(&self) -> Value {
        self.0.state.status()
    }

    /// Scheduled and running work can belong to a different registration
    /// from the one currently displayed in Settings.
    pub fn model_status(&self, account: &str, model: Option<&str>) -> Result<Value> {
        let account = self.0.state.get(account)?;
        account.check_plan()?;
        Ok(account.resolve_model(model)?.public())
    }

    pub async fn command(&self, cmd: &str, args: Value) -> Result<Value> {
        let state = &self.0.state;
        match cmd {
            "status" => (),
            "login" => {
                let _guard = self
                    .0
                    .account_change
                    .try_lock()
                    .context("Another account change is in progress.")?;
                let selected = match args.get("account") {
                    None | Some(Value::Null) => None,
                    Some(id) => Some(state.get(id.as_str().context("Invalid ChatGPT account.")?)?),
                };
                let cancel = CancellationToken::new();
                *self.pending_login() = Some(cancel.clone());
                let result = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => Err(anyhow!("ChatGPT sign-in cancelled.")),
                    result = tokio::time::timeout(Duration::from_secs(420),self.authorize(selected.as_ref())) => {
                        result.context("ChatGPT sign-in timed out. Try again.").and_then(|r|r)
                    },
                };
                self.pending_login().take();
                let (account, credentials) = result?;
                let account = self.connect(account, credentials).await?;
                drop(_guard);
                self.refresh_models(&account).await?;
            }
            "cancel_login" => self.cancel_login(),
            "select" => {
                let account = state.selected(&args)?;
                let _guard = self
                    .0
                    .account_change
                    .try_lock()
                    .context("Another account change is in progress.")?;
                state.select(&account).await?;
                drop(_guard);
                self.refresh_models(&account).await?;
            }
            "models" => {
                self.catalog(&state.selected(&args)?, chat::Catalog::CheckAgain)
                    .await?;
            }
            "limits" => {
                let account = state.selected(&Value::Null)?;
                ensure!(args["account"] == account.id, "ChatGPT account changed.");
                // Opening Usage can coincide with the service poll. Share even an
                // empty result, but let an explicit check always request new data.
                let mut last = account.session.last_limits_check.lock().await;
                self.current(&account)?;
                let reported = if args["if_stale"] == true
                    && let Some((at, reported)) = *last
                    && at.elapsed() < Duration::from_secs(10)
                {
                    reported
                } else {
                    *last = None;
                    let reported = self.catalog(&account, chat::Catalog::LimitsOnly).await?;
                    *last = Some((tokio::time::Instant::now(), reported));
                    reported
                };
                let mut status = self.status();
                ensure!(status["account"] == account.id, "ChatGPT account changed.");
                status["limits_reported"] = reported.into();
                return Ok(status);
            }
            // The picker asks each time it opens. A plan can change at any
            // moment, and a recent catalog answers without a request.
            "refresh" => {
                self.catalog(&state.selected(&args)?, chat::Catalog::IfStale)
                    .await?;
            }
            "acknowledge" => state.acknowledge().await?,
            "resume" => {
                let account = state.selected(&args)?;
                account.check_plan()?;
                state.update(&account, Account::resume_usage).await?;
            }
            "logout" => {
                let account = state.selected(&args)?;
                self.cancel_login();
                let provider = self.clone();
                // Finish deletion even if the UI closes during revocation.
                tokio::spawn(async move { provider.logout(&account).await }).await??;
            }
            _ => bail!("Unknown ChatGPT command."),
        }
        Ok(self.status())
    }

    /// Forward streaming updates and failures. A completed response is returned
    /// only as the result. Drain the receiver concurrently and keep internal
    /// reasoning items out of user-facing logs.
    pub async fn respond(
        &self,
        account: &str,
        request: Value,
        events: mpsc::Sender<Value>,
        cancel: CancellationToken,
    ) -> Result<Value> {
        self.respond_tracked(account, request, events, cancel, Attempts::default())
            .await
    }

    /// Pass a clone to retain the attempt counts after failure or cancellation.
    pub async fn respond_tracked(
        &self,
        account: &str,
        request: Value,
        events: mpsc::Sender<Value>,
        cancel: CancellationToken,
        attempts: Attempts,
    ) -> Result<Value> {
        let selected = self.0.state.get(account)?;
        self.stream(&selected, request, events, cancel, attempts, None)
            .await
    }

    /// Prefer a connection-local continuation for a run. Drain events while
    /// this future runs, including the acceptance handshake documented on Steer.
    pub async fn respond_steered(
        &self,
        account: &str,
        request: Value,
        events: mpsc::Sender<Value>,
        cancel: CancellationToken,
        attempts: Attempts,
        steering: Steering,
    ) -> Result<Value> {
        let selected = self.0.state.get(account)?;
        self.stream(&selected, request, events, cancel, attempts, Some(steering))
            .await
    }

    fn pending_login(&self) -> MutexGuard<'_, Option<CancellationToken>> {
        // The slot holds only a cancellation token. A failed wake must not
        // prevent another cancellation or the next sign-in.
        self.0
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn cancel_login(&self) {
        if let Some(token) = self.pending_login().as_ref() {
            token.cancel();
        }
    }

    async fn read(&self, account: &Account) -> Result<Option<Credentials>> {
        let key = self.0.state.key(account);
        let vault = self.0.vault.clone();
        tokio::task::spawn_blocking(move || vault.read(&key)).await?
    }

    async fn store(&self, account: &Account, credentials: Credentials) -> Result<Credentials> {
        let key = self.0.state.key(account);
        let vault = self.0.vault.clone();
        tokio::task::spawn_blocking(move || {
            vault.replace(&key, &credentials)?;
            Ok(credentials)
        })
        .await?
    }

    async fn authorize(&self, selected: Option<&Account>) -> Result<(Account, Credentials)> {
        let state = &self.0.state;
        let current = match selected {
            Some(a) if a.connected => self.read(a).await?,
            Some(a) if a.pending_removal => bail!("Finish signing out of this account first."),
            _ => None,
        };
        let mut client = selected.map(|a| a.client_id.clone());
        let mut retried = false;
        let (attempt, grant, credentials) = loop {
            let attempt = Attempt::begin(
                &state.host,
                client.as_deref(),
                current.as_ref().map(|c| c.id_token.as_str()),
                selected.is_some_and(|a| a.connected && !a.plan_enabled),
            )
            .await?;
            attempt.launch()?;
            let grant = attempt.callback().await?;
            if selected.is_none() {
                ensure!(
                    !state.all().iter().any(|a| a.client_id == grant.client),
                    "This ChatGPT registration already exists. Sign in to its saved account."
                );
            }
            match attempt.exchange(&self.0.http, &grant).await {
                Ok(credentials) => break (attempt, grant, credentials),
                Err(e)
                    if !retried
                        && e.downcast_ref::<OAuthError>()
                            .is_some_and(|e| e.code == "invalid_grant") =>
                {
                    // A code is single-use. Reauthorize once with the issued
                    // registration and fresh state, nonce and PKCE values.
                    client = Some(grant.client);
                    retried = true;
                }
                Err(e) => return Err(e),
            }
        };
        let account = self
            .0
            .http
            .validate_identity(&credentials, &grant.client, &attempt.nonce, selected)
            .await?;
        Ok((account, credentials))
    }

    async fn connect(&self, mut account: Account, credentials: Credentials) -> Result<Account> {
        let old = account.session.clone();
        let _guard = old.renew.lock().await;
        let enabled = credentials.can_infer();
        self.store(&account, credentials).await?;
        old.end.cancel();
        account.connected = true;
        account.plan_enabled = enabled;
        if !enabled {
            account.models.clear();
            account.capabilities = state::Capabilities::default();
            account.persistent_reason = None;
        }
        account.resume_usage();
        account.pending_removal = false;
        account.session = Arc::default();
        account.notice = (!enabled)
            .then(|| "ChatGPT plan usage is disabled. Sign in again to grant access.".into());
        self.0.state.connect(&mut account).await?;
        Ok(account)
    }

    async fn refresh_models(&self, account: &Account) -> Result<()> {
        if account.connected
            && account.plan_enabled
            && let Err(err) = self.catalog(account, chat::Catalog::Refresh).await
        {
            // A temporary catalog outage does not invalidate an OAuth grant.
            self.0
                .state
                .update(account, |a| {
                    if !a.usage_limited {
                        a.notice = Some(err.to_string());
                    }
                })
                .await?;
        }
        Ok(())
    }

    async fn disable(&self, account: &Account) -> Result<()> {
        account.session.end.cancel();
        self.0
            .state
            .update(account, |a| {
                a.connected = false;
                a.plan_enabled = false;
                a.pending_removal = true;
                a.resume_usage();
                a.models.clear();
                a.capabilities = state::Capabilities::default();
                a.persistent_reason = None;
                a.notice = Some("Sign-out incomplete. Unlock Keychain and sign out again.".into());
            })
            .await
    }

    async fn remove(&self, account: &Account, notice: Option<String>) -> Result<()> {
        let key = self.0.state.key(account);
        let vault = self.0.vault.clone();
        tokio::task::spawn_blocking(move || vault.remove(&key)).await??;
        self.0
            .state
            .update(account, |a| {
                a.pending_removal = false;
                a.notice = notice;
            })
            .await
    }

    async fn logout(&self, account: &Account) -> Result<()> {
        let _guard = self.0.account_change.lock().await;
        self.disable(account).await?;
        let _session = account.session.renew.lock().await;
        let confirmed = match self.read(account).await {
            Ok(Some(credentials)) => self.0.http.revoke(account, &credentials).await,
            _ => false,
        };
        self.remove(account, (!confirmed).then(|| REVOCATION_UNKNOWN.into()))
            .await
    }

    fn current(&self, account: &Account) -> Result<Account> {
        let latest = self.0.state.get(&account.id)?;
        ensure!(
            Arc::ptr_eq(&latest.session, &account.session),
            "ChatGPT session has changed."
        );
        latest.check_plan()?;
        Ok(latest)
    }

    async fn credentials(&self, account: &Account) -> Result<Credentials> {
        self.credentials_after(account, None).await
    }

    async fn credentials_after(
        &self,
        account: &Account,
        rejected: Option<Credentials>,
    ) -> Result<Credentials> {
        let provider = self.clone();
        let account = account.clone();
        // Never interrupt an in-flight rotation between grant consumption and
        // storage of the replacement, even when a caller cancels its run.
        tokio::spawn(async move {
            let _guard = account.session.renew.lock().await;
            provider.current(&account)?;
            let Some(old) = provider.read(&account).await? else {
                provider.disable(&account).await?;
                provider
                    .remove(
                        &account,
                        Some("ChatGPT session missing. Sign in again.".into()),
                    )
                    .await?;
                bail!("ChatGPT session missing. Sign in again.");
            };
            ensure!(
                old.can_infer(),
                "ChatGPT plan usage requires permission. Sign in again."
            );
            let now = Utc::now().timestamp();
            let renew_early = now + 60 >= old.expires_at
                && now >= old.earliest_refresh_at
                && !old.refresh_token.is_empty();
            // A concurrent caller may already have rotated the rejected pair
            // while we waited for the per-registration refresh lock.
            let rejected_here = rejected.is_some_and(|previous| {
                old.access_token == previous.access_token
                    && old.refresh_token == previous.refresh_token
            });
            if now < old.expires_at && !renew_early && !rejected_here {
                return Ok(old);
            }
            let new = match provider.0.http.refresh(&account, &old).await {
                Ok(new) => new,
                Err(e)
                    if old.refresh_token.is_empty()
                        || e.downcast_ref::<OAuthError>()
                            .is_some_and(OAuthError::expired) =>
                {
                    provider.disable(&account).await?;
                    provider
                        .remove(
                            &account,
                            Some("ChatGPT session expired. Sign in again.".into()),
                        )
                        .await?;
                    return Err(e.context("ChatGPT session expired. Sign in again."));
                }
                // The saved token works until it expires. The next request
                // tries the renewal again.
                Err(e) if now < old.expires_at && !rejected_here && interruption(&e).is_some() => {
                    return Ok(old);
                }
                Err(e) => return Err(e),
            };
            let replacement = match provider.store(&account, new).await {
                Ok(credentials) => credentials,
                Err(e) => {
                    // The issuer has consumed the old refresh token. Disable it
                    // before another waiter acquires this registration's lock.
                    let notice =
                        "Keychain could not save the renewed ChatGPT session. Sign in again.";
                    provider.disable(&account).await?;
                    provider.remove(&account, Some(notice.into())).await?;
                    return Err(e.context(notice));
                }
            };
            if !replacement.can_infer() {
                provider
                    .0
                    .state
                    .update(&account, |a| {
                        a.plan_enabled = false;
                        a.notice =
                            Some("ChatGPT plan usage requires permission. Sign in again.".into());
                    })
                    .await?;
                bail!("ChatGPT plan usage requires permission. Sign in again.");
            }
            Ok(replacement)
        })
        .await?
    }
}

#[cfg(test)]
mod tests;
