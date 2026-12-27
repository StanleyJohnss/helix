//! Calendar resets are local. A separate service task reads optional plan balances.
use crate::*;

// During logout the service disconnects the registration before the provider
// finishes revocation. Never start a check from the top-level flag alone.
fn limits_account(provider: &Value) -> Option<&str> {
    let selected = provider["account"].as_str()?;
    let row = provider["accounts"]
        .as_array()?
        .iter()
        .find(|row| row["id"] == selected)?;
    [provider, row]
        .iter()
        .all(|entry| {
            entry["connected"] == true
                && entry["plan_enabled"] == true
                && entry["pending_removal"] != true
        })
        .then_some(selected)
}

// No timer at all for an idle service. Start refreshing a minute before a
// scheduled launch or a chat timer, even if the interface never reconnects.
fn demand(app: &App, at: i64) -> Result<Option<u64>> {
    if app.broker.visible() {
        return Ok(Some(0));
    }
    let db = app.db.lock();
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE status IN ('ready','running'))
             OR EXISTS(SELECT 1 FROM jobs WHERE status IN ('queued','running'))
             OR EXISTS(SELECT 1 FROM calendar_tasks WHERE status='active' AND pending IS NOT NULL)",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(Some(0));
    }
    let timer: Option<i64> = db.query_row(
        "SELECT min(wake_at) FROM runs WHERE status='waiting'",
        [],
        |r| r.get(0),
    )?;
    Ok(helix_calendar::next_due(&db)?
        .into_iter()
        .chain(timer)
        .min()
        .map(|due| due.saturating_sub(at).saturating_sub(60).max(0) as u64))
}

/// Keep the initial reading. Subsequent checks depend on a connected client
/// or work. Calendar resets remain independent of these network reads.
pub async fn monitor(app: App) {
    let Some(provider) = &app.provider else {
        return;
    };
    if !app.updates.wait_for_window(&app.shutdown).await {
        return;
    }
    let mut clock = app.power.subscribe();
    while !app.shutdown.is_cancelled() {
        let account = limits_account(&app.profiles.lock()["provider"]).map(str::to_owned);
        if let Some(account) = account
            && let Ok(_activity) = app.updates.activity()
            && !app.updates.draining()
        {
            // Even a failed GET can supply quota headers. Publish only current
            // provider state, never the potentially stale response to the GET.
            let _ = provider
                .command("limits", json!({"account":account, "if_stale":true}))
                .await;
            refresh_after_request(&app);
        }
        let checked = now();
        loop {
            // Subscribe before reading the database or connection state.
            let moved = app.moved.notified();
            let connected = app.broker.connected.notified();
            let at = now();
            let remaining = 60u64.saturating_sub(checked.abs_diff(at));
            let due = demand(&app, at).unwrap_or(Some(0));
            if due == Some(0) && remaining == 0 {
                break;
            }
            tokio::select! {
                _ = app.shutdown.cancelled() => return,
                _ = clock.changed() => {},
                _ = moved, if due != Some(0) => {},
                _ = connected, if due != Some(0) => {},
                _ = tokio::time::sleep(Duration::from_secs(remaining.max(due.unwrap_or_default()))), if due.is_some() => {},
            }
        }
    }
}

fn earliest(provider: &Value) -> Option<i64> {
    // A scheduled task may belong to a registration other than the selected one.
    std::iter::once(provider)
        .chain(provider["accounts"].as_array().into_iter().flatten())
        .filter(|p| p["usage_limited"] == true && p["connected"] != false)
        .filter_map(|p| p["usage_resets_at"].as_i64())
        .filter(|&at| at > 0)
        .min()
}

pub fn next_reset(app: &App) -> Option<i64> {
    earliest(&app.profiles.lock()["provider"])
}

pub fn refresh_if_due(app: &App) {
    if let Some(provider) = &app.provider {
        refresh(app, Some(now()), || provider.status());
    }
}

pub fn refresh_after_request(app: &App) {
    if let Some(provider) = &app.provider {
        refresh(app, None, || provider.status());
    }
}

fn refresh(app: &App, at: Option<i64>, status: impl FnOnce() -> Value) {
    // Read the provider's in-memory status inside the cache lock. An older
    // observation must not win a race against a new refusal or account change.
    let mut profiles = app.profiles.lock();
    let cached = &mut profiles["provider"];
    if at.is_some_and(|at| earliest(cached).is_none_or(|due| due > at)) {
        return;
    }
    let mut latest = status();
    if latest == *cached {
        return;
    }

    // Only an account command may change the selection or reconnect a profile.
    // Sign-out marks the cached registration disconnected before cancelling work.
    let mut same_selection = cached["account"] == latest["account"];
    let mut accounts = cached["accounts"].clone();
    for account in accounts.as_array_mut().into_iter().flatten() {
        let selected = account["id"] == cached["account"];
        if selected && !same_selection {
            continue;
        }
        let Some(row) = latest["accounts"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|row| row["id"] == account["id"])
        else {
            continue;
        };
        if account["connected"] == false && row["connected"] == true {
            if selected {
                same_selection = false;
            }
            continue;
        }
        *account = row.clone();
    }
    if !same_selection {
        latest = cached.clone();
    }
    latest["accounts"] = accounts;
    if *cached == latest {
        return;
    }
    let reschedule = cached["accounts"] != latest["accounts"]
        || cached["usage_limited"] != latest["usage_limited"]
        || cached["usage_resets_at"] != latest["usage_resets_at"];
    *cached = latest;
    app.changed();
    if reschedule {
        app.schedule.notify_one();
    }
}
