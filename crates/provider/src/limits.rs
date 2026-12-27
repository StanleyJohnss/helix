//! Optional plan information on the existing authenticated transport. A
//! missing window is unknown. RPM/TPM, token counts and Retry-After are not
//! measurements of the remaining ChatGPT plan.
use chrono::Utc;
use reqwest::header::HeaderMap;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard, PoisonError},
};

const FRESH_FOR: i64 = 15 * 60;
const MAX_MINUTES: i64 = 366 * 24 * 60;
const SLOTS: [&str; 2] = ["primary", "secondary"];
const CLOCK_SKEW: i64 = 5;

fn matches_model(name: &str, model: &str) -> bool {
    let astra = |label: &str| {
        label
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|part| part.eq_ignore_ascii_case("astra"))
    };
    name.replace(' ', "-").eq_ignore_ascii_case(model) || (astra(model) && astra(name))
}

fn header(headers: &HeaderMap, name: String) -> Option<&str> {
    let values = headers.get_all(name);
    let mut values = values.iter();
    let value = values.next()?.to_str().ok()?.trim();
    values.next().is_none().then_some(value)
}

// Only an inference request identifies a model. An ambiguous set of meters
// must not let header iteration order decide which balance to display.
fn model_meter<'a>(headers: &'a HeaderMap, model: &str) -> Option<&'a str> {
    let mut selected = None;
    for key in headers.keys() {
        let key = key.as_str();
        let Some(id) = key
            .strip_suffix("-primary-used-percent")
            .or_else(|| key.strip_suffix("-secondary-used-percent"))
            .and_then(|prefix| prefix.strip_prefix("x-"))
        else {
            continue;
        };
        if id == "codex" || id.is_empty() {
            continue;
        }
        let name = format!("x-{id}-limit-name");
        let label = if headers.contains_key(&name) {
            header(headers, name)
        } else {
            Some(id.strip_prefix("codex-").unwrap_or(id))
        };
        if label.is_some_and(|label| matches_model(label, model)) {
            if selected.is_some_and(|other| other != id) {
                return None;
            }
            selected = Some(id);
        }
    }
    selected
}

/// Only structured provider fields can establish a quota reset. A rejection
/// may have crossed its own deadline by the time it reaches this Mac.
pub(crate) fn reset_time(fields: &Value, now: i64) -> Option<i64> {
    let number = |v: &Value| v.as_i64().or_else(|| v.as_str()?.parse().ok());
    let reset = number(&fields["resets_at"])
        .or_else(|| number(&fields["reset_at"]))
        .or_else(|| now.checked_add(number(&fields["reset_after_seconds"]).filter(|s| *s >= 0)?))?;
    (reset > 0 && reset.abs_diff(now) <= (MAX_MINUTES * 60 + 60) as u64).then_some(reset)
}

#[derive(Serialize)]
struct Window {
    #[serde(skip)]
    plan_or_model: bool,
    period: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_minutes: Option<i64>,
    used: f64,
    remaining: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    resets_at: Option<i64>,
    observed_at: i64,
}

impl Window {
    fn expires_at(&self) -> i64 {
        self.resets_at.unwrap_or(self.observed_at + FRESH_FOR)
    }
}

/// Each registration session owns its own cache. It is intentionally never
/// serialized. A new sign-in cannot inherit limits from a previous session.
#[derive(Default)]
pub(crate) struct PlanLimits(Mutex<BTreeMap<&'static str, Window>>);

impl PlanLimits {
    fn windows(&self) -> MutexGuard<'_, BTreeMap<&'static str, Window>> {
        // Each window is validated before insertion. A partial cache is
        // still useful and missing windows remain unknown.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn observe(
        &self,
        slot: &'static str,
        minutes: Option<i64>,
        used: f64,
        resets_at: Option<i64>,
        now: i64,
        plan_or_model: bool,
    ) -> bool {
        // Window length and reset are optional. An empty slot can carry a
        // zero placeholder. Reject impossible dates and unbounded durations.
        if !(0.0..=100.0).contains(&used)
            || (used == 0.0 && minutes.is_none() && resets_at.is_none())
            || minutes.is_some_and(|m| !(1..=MAX_MINUTES).contains(&m))
            || resets_at
                .is_some_and(|s| s <= now || s > now + minutes.unwrap_or(MAX_MINUTES) * 60 + 60)
        {
            return false;
        }
        let period = match minutes {
            Some(300) => "fiveHours",
            Some(10_080) => "weekly",
            Some(43_200) => "monthly",
            _ => slot,
        };
        let window = Window {
            plan_or_model,
            period,
            window_minutes: minutes,
            used,
            remaining: 100.0 - used,
            resets_at,
            observed_at: now,
        };
        let mut windows = self.windows();
        // An additional meter can be useful on its own, but must not overwrite
        // a current plan or selected-model balance for the same slot or period.
        if !plan_or_model
            && windows.iter().any(|(key, other)| {
                (*key == slot || other.period == period)
                    && other.plan_or_model
                    && now < other.expires_at()
            })
        {
            return false;
        }
        // The same period can move between slots on a plan change.
        windows.retain(|_, w| w.period != period);
        windows.insert(slot, window);
        true
    }

    /// An explicit check needs to distinguish a fresh reading from a snapshot
    /// retained from an earlier request, even within the same second.
    pub fn headers(&self, headers: &HeaderMap, model: Option<&str>) -> bool {
        let now = Utc::now().timestamp();
        // Keep the default plan when present. Slots from different meters
        // on the same response need not refer to the same periods.
        self.header_windows(headers, "codex", now)
            || model
                .and_then(|model| model_meter(headers, model))
                .is_some_and(|id| self.header_windows(headers, id, now))
    }

    fn header_windows(&self, headers: &HeaderMap, id: &str, now: i64) -> bool {
        let mut reported = false;
        for slot in SLOTS {
            let name = |field: &str| format!("x-{id}-{slot}-{field}");
            let read = |field: &str| header(headers, name(field));
            let Some(used) = read("used-percent").and_then(|s| s.parse().ok()) else {
                continue;
            };
            let minutes = read("window-minutes").and_then(|s| s.parse().ok());
            let reset = if headers.contains_key(name("reset-at")) {
                read("reset-at").and_then(|s| s.parse().ok())
            } else {
                read("reset-after-seconds").and_then(|s| now.checked_add(s.parse().ok()?))
            };
            if (minutes.is_none() && headers.contains_key(name("window-minutes")))
                || (reset.is_none()
                    && (headers.contains_key(name("reset-at"))
                        || headers.contains_key(name("reset-after-seconds"))))
            {
                continue;
            }
            reported |= self.observe(slot, minutes, used, reset, now, true);
        }
        reported
    }

    /// Accept provider metadata only. Tool arguments and generated content
    /// cannot change what Helix displays as the user's remaining plan.
    pub fn event(&self, event: &Value, model: &str) {
        let envelope = match event["type"].as_str() {
            Some("codex.rate_limits" | "rate_limits") => event,
            Some("response.completed" | "response.failed" | "response.incomplete") => {
                &event["response"]
            }
            _ => return,
        };
        self.metadata(envelope, Some(model));
    }

    pub fn metadata(&self, envelope: &Value, model: Option<&str>) -> bool {
        let limits = &envelope["rate_limits"];
        if !limits.is_object() {
            return false;
        }
        let mut named = false;
        let mut selected = false;
        for scope in [envelope, limits] {
            for field in ["metered_limit_name", "limit_name"] {
                if let Some(name) = scope[field]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    named = true;
                    selected |= name.eq_ignore_ascii_case("codex")
                        || model.is_some_and(|model| matches_model(name, model));
                }
            }
        }
        let now = Utc::now().timestamp();
        let mut reported = false;
        for slot in SLOTS {
            let w = &limits[slot];
            let Some(used) = w["used_percent"].as_f64() else {
                continue;
            };
            let minutes = w["window_minutes"].as_i64();
            let reset = reset_time(w, now);
            if (minutes.is_none() && !w["window_minutes"].is_null())
                || (reset.is_none()
                    && ["reset_at", "resets_at", "reset_after_seconds"]
                        .iter()
                        .any(|key| !w[key].is_null()))
            {
                continue;
            }
            reported |= self.observe(slot, minutes, used, reset, now, !named || selected);
        }
        reported
    }

    /// Called only after an explicit plan-usage refusal. A nonempty window
    /// cannot identify the reset time of the limit that blocked the request.
    pub fn exhausted_until(&self, now: i64) -> Option<i64> {
        let windows = self.windows();
        let mut latest = None;
        for w in windows.values().filter(|w| {
            w.plan_or_model
                && w.remaining == 0.0
                && w.observed_at <= now + CLOCK_SKEW
                && now < w.expires_at()
        }) {
            let reset = w.resets_at?;
            latest = Some(reset.max(latest.unwrap_or(reset)));
        }
        latest
    }

    pub fn snapshot(&self, account: &str, now: i64) -> Value {
        let mut windows = self.windows();
        // After 15 minutes only a dated, explicitly historical reading is
        // useful. Preserve its original timestamp until the reported reset.
        windows.retain(|_, w| now < w.expires_at());
        let visible = windows
            .values()
            .filter(|w| w.observed_at <= now + CLOCK_SKEW)
            .collect::<Vec<_>>();
        let Some(observed) = visible.iter().map(|w| w.observed_at).max() else {
            return Value::Null;
        };
        json!({"account":account,"observed_at":observed,"windows":visible})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relative_resets_survive_a_one_second_clock_correction() {
        let limits = PlanLimits::default();
        let mut headers = HeaderMap::new();
        headers.insert("x-codex-primary-used-percent", "48".parse().unwrap());
        headers.insert(
            "x-codex-primary-reset-after-seconds",
            "150".parse().unwrap(),
        );
        limits.headers(&headers, None);
        let report = limits.snapshot("fixture", Utc::now().timestamp());
        let observed = report["observed_at"].as_i64().unwrap();
        assert_eq!(report["windows"][0]["resets_at"], observed + 150);
        assert_eq!(limits.snapshot("fixture", observed - 1), report);
        assert_eq!(limits.snapshot("fixture", observed), report);
        assert!(limits.snapshot("fixture", observed + 150).is_null());
    }

    #[test]
    fn a_named_astra_event_can_update_the_default_headers() {
        let limits = PlanLimits::default();
        let mut headers = HeaderMap::new();
        headers.insert("x-codex-primary-used-percent", "35".parse().unwrap());
        headers.insert("x-codex-primary-window-minutes", "300".parse().unwrap());
        headers.insert("x-astra-primary-used-percent", "98".parse().unwrap());
        limits.headers(&headers, Some("gpt-6.3-astra"));
        let report = limits.snapshot("fixture", Utc::now().timestamp());
        assert_eq!(report["windows"][0]["remaining"], 65.0);
        limits.event(
            &json!({"type":"codex.rate_limits","limit_name":"GPT-6.3 Astra","rate_limits":{
            "metered_limit_name":"astra","primary":{"used_percent":41,"window_minutes":300}}}),
            "gpt-6.3-astra",
        );
        let report = limits.snapshot("fixture", Utc::now().timestamp());
        assert_eq!(report["windows"][0]["remaining"], 59.0);
        limits.event(
            &json!({"type":"codex.rate_limits","limit_name":"GPT-6.3 Astra","rate_limits":{
            "primary":{"used_percent":99,"window_minutes":300}}}),
            "fixture-mini",
        );
        let report = limits.snapshot("fixture", Utc::now().timestamp());
        assert_eq!(report["windows"][0]["remaining"], 59.0);
    }

    #[test]
    fn report_optional_window_lengths_without_inventing_a_period() {
        let limits = PlanLimits::default();
        let mut headers = HeaderMap::new();
        headers.insert("x-codex-primary-used-percent", "35".parse().unwrap());
        headers.insert("x-codex-primary-window-minutes", "60".parse().unwrap());
        limits.headers(&headers, None);
        limits.event(
            &json!({"type":"codex.rate_limits","rate_limits":{
                "secondary":{"used_percent":8.5}
            }}),
            "gpt-6.3-astra",
        );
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
        limits.observe("primary", Some(300), 0.0, Some(now + 70), now, true);
        limits.observe(
            "secondary",
            Some(10_080),
            99.0,
            Some(now + 2_000),
            now + 20,
            true,
        );
        limits.observe("primary", Some(43_200), 100.01, None, now, true);
        limits.observe("primary", Some(i64::MAX), 40.0, None, now, true);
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
