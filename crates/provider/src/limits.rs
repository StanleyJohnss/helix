//! Optional plan information on the existing authenticated transport. A
//! missing window is unknown. RPM/TPM, token counts and Retry-After are not
//! measurements of the remaining ChatGPT plan.
use chrono::Utc;
use reqwest::header::HeaderMap;
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Mutex};

const MAX_AGE: i64 = 15 * 60;

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
enum Period {
    FiveHours,
    Weekly,
    Monthly,
}

#[derive(Serialize)]
struct Window {
    period: Period,
    used: f64,
    remaining: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    resets_at: Option<i64>,
    observed_at: i64,
}

/// Each registration session owns its own cache. It is intentionally never
/// serialized. A new sign-in cannot inherit limits from a previous session.
#[derive(Default)]
pub(crate) struct PlanLimits(Mutex<BTreeMap<Period, Window>>);

impl PlanLimits {
    fn observe(&self, minutes: i64, used: f64, resets_at: Option<i64>, now: i64) {
        let period = match minutes {
            300 => Period::FiveHours,
            10_080 => Period::Weekly,
            43_200 => Period::Monthly,
            _ => return,
        };
        if !(0.0..=100.0).contains(&used)
            || resets_at.is_some_and(|s| s <= now || s > now + minutes * 60 + 60)
        {
            return;
        }
        let window = Window {
            period,
            used,
            remaining: 100.0 - used,
            resets_at,
            observed_at: now,
        };
        self.0.lock().expect("plan limits").insert(period, window);
    }

    pub fn headers(&self, headers: &HeaderMap) {
        let now = Utc::now().timestamp();
        for slot in ["primary", "secondary"] {
            let name = |field: &str| format!("x-codex-{slot}-{field}");
            let read = |field: &str| {
                let values = headers.get_all(name(field));
                let mut values = values.iter();
                let value = values.next()?.to_str().ok()?.trim();
                values.next().is_none().then_some(value)
            };
            let Some(minutes) = read("window-minutes").and_then(|s| s.parse().ok()) else {
                continue;
            };
            let Some(used) = read("used-percent").and_then(|s| s.parse().ok()) else {
                continue;
            };
            let reset = read("reset-at").and_then(|s| s.parse().ok());
            if reset.is_none() && headers.contains_key(name("reset-at")) {
                continue;
            }
            self.observe(minutes, used, reset, now);
        }
    }

    /// Accept provider metadata only. Tool arguments and generated content
    /// cannot change what Helix displays as the user's remaining plan.
    pub fn event(&self, event: &Value) {
        let envelope = match event["type"].as_str() {
            Some("codex.rate_limits" | "rate_limits") => event,
            Some("response.completed" | "response.failed" | "response.incomplete") => {
                &event["response"]
            }
            _ => return,
        };
        let limits = &envelope["rate_limits"];
        if !limits.is_object() {
            return;
        }
        for scope in [envelope, limits] {
            if !scope["metered_limit_name"].is_null() && scope["metered_limit_name"] != "codex" {
                return;
            }
        }
        let now = Utc::now().timestamp();
        for slot in ["primary", "secondary"] {
            let w = &limits[slot];
            let Some(minutes) = w["window_minutes"].as_i64() else {
                continue;
            };
            let Some(used) = w["used_percent"].as_f64() else {
                continue;
            };
            let reset = w["reset_at"].as_i64();
            if reset.is_none() && !w["reset_at"].is_null() {
                continue;
            }
            self.observe(minutes, used, reset, now);
        }
    }

    pub fn snapshot(&self, account: &str, now: i64) -> Value {
        let mut windows = self.0.lock().expect("plan limits");
        windows.retain(|_, w| {
            (0..MAX_AGE).contains(&now.saturating_sub(w.observed_at))
                && w.resets_at.is_none_or(|s| s > now)
        });
        let Some(observed) = windows.values().map(|w| w.observed_at).max() else {
            return Value::Null;
        };
        json!({"account":account,"observed_at":observed,"windows":windows.values().collect::<Vec<_>>()})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reset_and_age_expire_each_window_independently() {
        let limits = PlanLimits::default();
        let now = 1_800_000_000;
        limits.observe(300, 0.0, Some(now + 70), now);
        limits.observe(10_080, 99.0, Some(now + 2_000), now + 20);
        limits.observe(43_200, 100.01, None, now);
        limits.observe(60, 40.0, None, now);
        let first = limits.snapshot("fixture", now + 20);
        assert_eq!(first["windows"].as_array().unwrap().len(), 2);
        assert_eq!(first["windows"][0]["remaining"], 100.0);
        let later = limits.snapshot("fixture", now + 70);
        assert_eq!(later["windows"].as_array().unwrap().len(), 1);
        assert_eq!(later["windows"][0]["period"], "weekly");
        assert!(limits.snapshot("fixture", now + 20 + MAX_AGE).is_null());
    }
}
