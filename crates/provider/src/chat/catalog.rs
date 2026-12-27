//! Read the plan catalog and refresh model capabilities for an account.
use super::{
    EXCEEDED,
    failure::{AdmissionRetries, admission},
};
use crate::{
    Provider,
    net::{SHORT, decode, network_error},
    state::{Account, Availability, Capabilities, Model, NO_ASTRA, SpeedTier},
};
use anyhow::{Context, Result};
use serde_json::Value;
use std::time::Duration;
use tokio::time::Instant;

pub(super) fn models(body: &Value) -> Result<Vec<Model>> {
    let mut seen = std::collections::HashSet::new();
    Ok(body["models"]
        .as_array()
        .context("Missing ChatGPT model catalog.")?
        .iter()
        .filter(|m| m["visibility"] == "list")
        .filter_map(|m| {
            let slug = m["slug"].as_str().filter(|s| !s.trim().is_empty())?;
            if !seen.insert(slug) {
                return None;
            }
            // Catalogs may expose the fixed levels as strings or presets.
            // Only retain mode metadata, never provider-supplied instructions.
            let mut advertises_persistent = m["default_reasoning_level"] == "persistent";
            let effort_levels = m["supported_reasoning_levels"].as_array().map(|levels| {
                let mut allowed = Vec::new();
                for item in levels {
                    let Some(level) = item.as_str().or_else(|| item["effort"].as_str()) else {
                        continue;
                    };
                    if level == "persistent" {
                        advertises_persistent = true;
                    }
                    if Model::EFFORTS.contains(&level) && !allowed.iter().any(|s| s == level) {
                        allowed.push(level.to_owned());
                    }
                }
                allowed
            });
            let default_effort = m["default_reasoning_level"]
                .as_str()
                .filter(|level| Model::EFFORTS.contains(level))
                .map(str::to_owned);
            Some(Model {
                effort_levels,
                default_effort,
                advertises_persistent,
                supports_persistent: m["supports_persistent"].as_bool(),
                context_window: m["context_window"].as_u64().filter(|n| *n > 0),
                capabilities: Capabilities::default(),
                persistent_reason: None,
                speed_tiers: speeds(&m["service_tiers"]),
                fast_tier: None,
                slug: slug.into(),
                display_name: m["display_name"]
                    .as_str()
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or(slug)
                    .into(),
            })
        })
        .collect())
}

/// The normal speed is the absence of a tier, so an entry for it is left out.
fn speeds(tiers: &Value) -> Vec<SpeedTier> {
    let mut found: Vec<SpeedTier> = vec![];
    for tier in tiers.as_array().into_iter().flatten() {
        let text = |key: &str| tier[key].as_str().unwrap_or_default().trim().to_owned();
        let id = text("id");
        // Keep the exact wire ID, including legacy Fast IDs. Only fill a
        // missing label for an explicitly listed, recognized tier.
        let name = match text("name") {
            name if !name.is_empty() => name,
            _ if id == "fast" || id == "priority" => "Fast".into(),
            _ if id == "ultrafast" => "Ultrafast".into(),
            _ => continue,
        };
        if id.is_empty()
            || ["auto", "default", "standard"].contains(&id.as_str())
            || found.iter().any(|t| t.id == id)
        {
            continue;
        }
        found.push(SpeedTier {
            id,
            name,
            note: text("description"),
            refused: false,
        });
    }
    found
}

#[derive(PartialEq)]
pub(crate) enum Catalog {
    IfStale,
    Refresh,
    CheckAgain,
    LimitsOnly,
}

impl Provider {
    /// Returns whether this catalog response supplied a usable plan reading.
    pub(crate) async fn catalog(&self, account: &Account, refresh: Catalog) -> Result<bool> {
        let mut last = account.session.catalog.lock().await;
        self.current(account)?;
        if refresh == Catalog::IfStale
            && last.is_some_and(|time| time.elapsed() < Duration::from_secs(900))
        {
            return Ok(false);
        }
        if refresh != Catalog::LimitsOnly {
            *last = None;
        }
        let mut credentials = self.credentials(account).await?;
        let mut retries = AdmissionRetries::default();
        let http = &self.0.http;
        loop {
            self.current(account)?;
            let response = http
                .client
                .get(format!("{}/models", http.resource))
                .bearer_auth(&credentials.access_token)
                .timeout(SHORT)
                .send()
                .await
                .map_err(|e| network_error("ChatGPT model catalog is unreachable.", e))?;
            let mut reported = account.session.limits.headers(response.headers(), None);
            if !response.status().is_success() {
                let (error, _) = admission(response, &credentials).await;
                if let Some(next) = retries.retry(self, account, &error, credentials).await? {
                    credentials = next;
                    continue;
                }
                if error.code == EXCEEDED {
                    self.0
                        .state
                        .update(account, |a| a.pause_usage(error.reset))
                        .await?;
                }
                return Err(error.into());
            }
            let body = decode(response).await?;
            let mut visible = models(&body)?;
            self.current(account)?;
            reported |= account.session.limits.metadata(&body, None);
            // Checking usage must neither lift a pause nor change the user's
            // models, capability checks or the age of the saved catalog.
            if refresh == Catalog::LimitsOnly {
                return Ok(reported);
            }
            self.0
                .state
                .update(account, |a| {
                    if a.display_name.is_none() {
                        a.display_name = credentials.saved_display_name(a);
                    }
                    for model in &mut visible {
                        let Some(previous) = a.models.iter().find(|m| m.slug == model.slug) else {
                            continue;
                        };
                        model.capabilities = previous.capabilities.clone();
                        model.persistent_reason = previous.persistent_reason.clone();
                        if refresh == Catalog::IfStale {
                            for tier in &mut model.speed_tiers {
                                tier.refused = previous
                                    .speed_tiers
                                    .iter()
                                    .any(|t| t.id == tier.id && t.refused);
                            }
                            continue;
                        }
                        if refresh == Catalog::CheckAgain {
                            for feature in [
                                &mut model.capabilities.websocket,
                                &mut model.capabilities.steering,
                                &mut model.capabilities.image_compression,
                            ] {
                                if matches!(feature, Availability::Unavailable) {
                                    *feature = Availability::NotTested;
                                }
                            }
                        }
                        // A catalog refresh allows a fresh attempt. Only an
                        // actual response can verify support for these features.
                        if matches!(model.capabilities.persistent, Availability::Unavailable) {
                            model.capabilities.persistent = Availability::NotTested;
                            model.persistent_reason = None;
                        }
                        if matches!(
                            model.capabilities.prompt_cache_key,
                            Availability::Unavailable
                        ) {
                            model.capabilities.prompt_cache_key = Availability::NotTested;
                        }
                        if matches!(model.capabilities.web_search, Availability::Unavailable) {
                            model.capabilities.web_search = Availability::NotTested;
                        }
                        if matches!(model.capabilities.search_sources, Availability::Unavailable) {
                            model.capabilities.search_sources = Availability::NotTested;
                        }
                        if matches!(
                            model.capabilities.reasoning_summary,
                            Availability::Unavailable
                        ) {
                            model.capabilities.reasoning_summary = Availability::NotTested;
                        }
                    }
                    a.models = visible;
                    if refresh == Catalog::CheckAgain {
                        a.resume_usage();
                    }
                    if a.model().is_none() {
                        a.notice = Some(NO_ASTRA.into());
                    } else if !a.usage_limited {
                        a.notice = None;
                    }
                })
                .await?;
            *last = Some(Instant::now());
            return Ok(reported);
        }
    }
}
