//! Optional plan information on the existing authenticated transport. A
//! missing window is unknown. RPM/TPM, token counts and Retry-After are not
//! measurements of the remaining ChatGPT plan.
use chrono::Utc;
use reqwest::header::HeaderMap;
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Mutex};

const FRESH_FOR: i64 = 15 * 60;
const MAX_MINUTES: i64 = 366 * 24 * 60;
const SLOTS: [&str; 2] = ["primary", "secondary"];

#[derive(Serialize)]
struct Window {
    period: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_minutes: Option<i64>,
    used: f64,
    remaining: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    resets_at: Option<i64>,
    observed_at: i64,
}

/// Each registration session owns its own cache. It is intentionally never
/// serialized. A new sign-in cannot inherit limits from a previous session.
#[derive(Default)]
pub(crate) struct PlanLimits(Mutex<BTreeMap<&'static str, Window>>);

impl PlanLimits {
    fn observe(
        &self,
        slot: &'static str,
        minutes: Option<i64>,
        used: f64,
        resets_at: Option<i64>,
        now: i64,
    ) {
        // Window length and reset are optional. An empty slot can carry a
        // zero placeholder. Reject impossible dates and unbounded durations.
        if !(0.0..=100.0).contains(&used)
            || (used == 0.0 && minutes.is_none() && resets_at.is_none())
            || minutes.is_some_and(|m| !(1..=MAX_MINUTES).contains(&m))
            || resets_at
                .is_some_and(|s| s <= now || s > now + minutes.unwrap_or(MAX_MINUTES) * 60 + 60)
        {
            return;
        }
        let period = match minutes {
            Some(300) => "fiveHours",
            Some(10_080) => "weekly",
            Some(43_200) => "monthly",
            _ => slot,
        };
        let window = Window {
            period,
            window_minutes: minutes,
            used,
            remaining: 100.0 - used,
            resets_at,
            observed_at: now,
        };
        let mut windows = self.0.lock().expect("plan limits");
        // The same period can move between slots on a plan change.
        windows.retain(|_, w| w.period != period);
        windows.insert(slot, window);
    }

    pub fn headers(&self, headers: &HeaderMap) {
        let now = Utc::now().timestamp();
        for slot in SLOTS {
            let name = |field: &str| format!("x-codex-{slot}-{field}");
            let read = |field: &str| {
                let values = headers.get_all(name(field));
                let mut values = values.iter();
                let value = values.next()?.to_str().ok()?.trim();
                values.next().is_none().then_some(value)
            };
            let Some(used) = read("used-percent").and_then(|s| s.parse().ok()) else {
                continue;
            };
            let minutes = read("window-minutes").and_then(|s| s.parse().ok());
            let reset = read("reset-at").and_then(|s| s.parse().ok());
            if (minutes.is_none() && headers.contains_key(name("window-minutes")))
                || (reset.is_none() && headers.contains_key(name("reset-at")))
            {
                continue;
            }
            self.observe(slot, minutes, used, reset, now);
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
            let meter = if scope["metered_limit_name"].is_null() {
                &scope["limit_name"]
            } else {
                &scope["metered_limit_name"]
            };
            if !meter.is_null()
                && !meter
                    .as_str()
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case("codex"))
            {
                return;
            }
        }
        let now = Utc::now().timestamp();
        for slot in SLOTS {
            let w = &limits[slot];
            let Some(used) = w["used_percent"].as_f64() else {
                continue;
            };
            let minutes = w["window_minutes"].as_i64();
            let reset = w["reset_at"].as_i64();
            if (minutes.is_none() && !w["window_minutes"].is_null())
                || (reset.is_none() && !w["reset_at"].is_null())
            {
                continue;
            }
            self.observe(slot, minutes, used, reset, now);
        }
    }

    pub fn snapshot(&self, account: &str, now: i64) -> Value {
        let mut windows = self.0.lock().expect("plan limits");
        // After 15 minutes only a dated, explicitly historical reading is
        // useful. Preserve its original timestamp until the reported reset.
        windows.retain(|_, w| {
            now >= w.observed_at && now < w.resets_at.unwrap_or(w.observed_at + FRESH_FOR)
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
    fn report_optional_window_lengths_without_inventing_a_period() {
        let limits = PlanLimits::default();
        let mut headers = HeaderMap::new();
        headers.insert("x-codex-primary-used-percent", "35".parse().unwrap());
        headers.insert("x-codex-primary-window-minutes", "60".parse().unwrap());
        limits.headers(&headers);
        limits.event(&json!({"type":"codex.rate_limits","rate_limits":{
            "secondary":{"used_percent":8.5}
        }}));
        let report = limits.snapshot("fixture", Utc::now().timestamp());
        let windows = &report["windows"];
        assert_eq!(windows[0]["period"], "primary");
        assert_eq!(windows[0]["window_minutes"], 60);
        assert_eq!(windows[0]["remaining"], 65.0);
        assert_eq!(windows[1]["period"], "secondary");
        assert!(windows[1]["window_minutes"].is_null());
        assert_eq!(windows[1]["remaining"], 91.5);
        let expiry = report["observed_at"].as_i64().unwrap() + FRESH_FOR;
        assert!(limits.snapshot("fixture", expiry).is_null());
    }

    #[test]
    fn reset_and_age_expire_each_window_independently() {
        let limits = PlanLimits::default();
        let now = 1_800_000_000;
        limits.observe("primary", Some(300), 0.0, Some(now + 70), now);
        limits.observe("secondary", Some(10_080), 99.0, Some(now + 2_000), now + 20);
        limits.observe("primary", Some(43_200), 100.01, None, now);
        limits.observe("primary", Some(i64::MAX), 40.0, None, now);
        let first = limits.snapshot("fixture", now + 20);
        assert_eq!(first["windows"].as_array().unwrap().len(), 2);
        assert_eq!(first["windows"][0]["remaining"], 100.0);
        let later = limits.snapshot("fixture", now + 70);
        assert_eq!(later["windows"].as_array().unwrap().len(), 1);
        assert_eq!(later["windows"][0]["period"], "weekly");
        let stale = limits.snapshot("fixture", now + 20 + FRESH_FOR);
        assert_eq!(stale["windows"][0]["observed_at"], now + 20);
        assert!(limits.snapshot("fixture", now + 2_000).is_null());
    }
}
