//! Normalize screen arguments before authorization and dispatch actions through the broker.
use super::{effects::confirmed, help};
use crate::{
    App, CancellationToken, Context, Duration, Result, Run, Value, bail, ensure, event, json,
    params, policy::Authorized, required, s, sources,
};
use helix_gmail::WriteOutcome;

pub(super) fn selects_option(a: &Value) -> bool {
    a["surface"] == "browser"
        && a["action"] == "select"
        && (!a["element"].is_null() || !a["id"].is_null())
}

pub(super) fn normalize(a: &mut Value) -> Result<()> {
    // A read returns elements[].id. Accept that spelling on input as well
    // so a valid handle never falls back to a click or typing at the cursor.
    if matches!(
        (s(&a["surface"]), s(&a["action"])),
        ("browser" | "personal" | "mac", "click" | "type")
            | ("browser", "key" | "upload" | "select" | "inspect")
            | ("mac", "scroll" | "set_value")
    ) && let Some(fields) = a.as_object_mut()
        && let Some(target) = fields.remove("id").filter(|v| !v.is_null())
    {
        ensure!(!s(&target).trim().is_empty(), "Expected an element ID");
        ensure!(
            fields
                .get("element")
                .is_none_or(|e| e.is_null() || e == &target),
            "Conflicting element and id. Use one ID from the latest read."
        );
        fields.insert("element".into(), target);
    }
    if a["surface"] == "browser" && a["action"] == "inspect" {
        let selector = a["selector"].as_str().is_some_and(|s| !s.trim().is_empty());
        let element = a["element"].as_str().is_some_and(|s| !s.trim().is_empty());
        ensure!(
            (selector && a["element"].is_null()) || (element && a["selector"].is_null()),
            "Pass one CSS selector or a fresh element ID."
        );
    }
    if a["surface"] == "browser" && a["action"] == "hover" {
        a["action"] = json!("move");
    }
    // A two-point drag uses the same WebKit validation as a longer path.
    if a["surface"] == "browser"
        && a["action"] == "drag"
        && a["path"].is_null()
        && let Some(fields) = a.as_object_mut()
        && fields.get("from").is_some_and(Value::is_object)
        && fields.get("to").is_some_and(Value::is_object)
    {
        let path = json!([fields.remove("from"), fields.remove("to")]);
        fields.insert("path".into(), path);
    }
    // A Mac field replacement must never fall back to typing at the cursor.
    // Canonicalize before authorization and the persistent input journal.
    if a["surface"] == "mac" && a["action"] == "set_value" {
        ensure!(
            !s(&a["element"]).trim().is_empty() && a["value"].is_string(),
            "Use set_value with a focused field's element ID and a string value."
        );
        ensure!(
            a["text"].is_null() || a["text"] == a["value"],
            "Conflicting text and value. Supply one value."
        );
        a["action"] = json!("type");
        a["text"] = a["value"].take();
    }
    Ok(())
}

/// Build a separate read so the service can confirm the action first. Never
/// pass the input payload, element or coordinates on to the observation.
fn screen_observation(args: &Value) -> Result<Option<Value>> {
    let action = s(&args["action"]);
    let surface = s(&args["surface"]);
    let settle = args.get("settle_ms").filter(|v| !v.is_null());
    if let Some(ms) = settle {
        // Check before dispatching a click or a form edit, even though the
        // delay only applies to the separate observation.
        ensure!(
            surface == "browser"
                && (!args["observe"].is_null() || matches!(action, "read" | "snapshot" | "sample"))
                && ms.as_f64().is_some_and(|v| (0.0..120_000.0).contains(&v)),
            "Use settle_ms from 0 to under 120000 with a Helix browser read, snapshot, sample or observe."
        );
    }
    let Some(observe) = args.get("observe").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let supported = matches!(
        (surface, action),
        ("browser" | "mac", "click" | "type" | "key" | "scroll")
            | (
                "browser",
                "open"
                    | "navigate"
                    | "reload"
                    | "select"
                    | "status"
                    | "viewport"
                    | "fill"
                    | "move"
                    | "drag"
            )
            | ("mac", "focus" | "activate" | "fill")
    );
    ensure!(
        supported && matches!(s(observe), "read" | "snapshot"),
        "Use observe:'read' or 'snapshot' with Helix browser navigation, viewport or status, Mac focus or input on either surface."
    );
    let mut request = json!({"surface":surface,"action":observe});
    if let Some(ms) = settle {
        request["settle_ms"] = ms.clone();
    }
    if surface == "mac" {
        request["bundle"] = args["bundle"].clone();
    } else if action != "open" {
        request["tab"] = args["tab"].clone();
    }
    if observe == "snapshot" {
        if surface == "browser"
            && matches!(
                action,
                "open" | "navigate" | "reload" | "click" | "move" | "drag"
            )
            && args["rect"].is_null()
            && args["compare"].is_null()
        {
            request["empty_fields"] = json!(true);
        }
        ensure!(
            args["format"].is_null() || matches!(s(&args["format"]), "png" | "jpeg"),
            "Use png or jpeg for the snapshot format."
        );
        if !args["resolution"].is_null() {
            ensure!(
                surface == "browser" && matches!(s(&args["resolution"]), "native" | "points"),
                "Use resolution:'points' or 'native' for Helix browser snapshots."
            );
            request["resolution"] = args["resolution"].clone();
        }
        for key in ["rect", "compare", "format"] {
            if !args[key].is_null() {
                request[key] = args[key].clone();
            }
        }
    }
    Ok(Some(request))
}

async fn screen_action(
    app: &App,
    r: &Run,
    operation: Option<&str>,
    request: Value,
    cancel: &CancellationToken,
) -> Result<Value> {
    let result = app.broker.execute(r, request, operation, cancel, app).await;
    let Some(id) = operation else { return result };
    let outcome = match &result {
        Ok(data) if data["outcome_unknown"] == true => WriteOutcome::Unknown,
        Ok(data) if data["ok"] == true => WriteOutcome::Confirmed,
        Ok(data) if data["ok"] == false => WriteOutcome::Rejected,
        _ => WriteOutcome::Unknown,
    };
    confirmed(app, r, id, outcome, result)
}

/// A form has one model call but each edit gets its own durable receipt.
/// Only pass type actions to the UI. Submitting the form is a separate step.
async fn fill_form(
    app: &App,
    r: &Run,
    id: &str,
    mut args: Value,
    cancel: &CancellationToken,
) -> Result<Value> {
    #[derive(serde::Deserialize)]
    struct Field {
        #[serde(alias = "id")]
        element: String,
        #[serde(alias = "value")]
        text: String,
    }
    let target = match s(&args["surface"]) {
        "browser" => "tab",
        "mac" => "bundle",
        _ => bail!("Use fill in the Helix browser or a Mac app."),
    };
    let fields: Vec<Field> = serde_json::from_value(args["fields"].take())
        .context("Pass fields as an array of {element, text} pairs.")?;
    let destination = required(&args, target)?;
    let mut seen = std::collections::HashSet::new();
    ensure!(
        !fields.is_empty()
            && fields
                .iter()
                .all(|f| !f.element.trim().is_empty() && seen.insert(&f.element)),
        "Pass a different element ID for each field."
    );
    for (i, field) in fields.iter().enumerate() {
        let operation = format!("{id}:field:{i}");
        let mut edit = json!({"surface":args["surface"],"action":"type",(target):destination,
                              "element":field.element,"text":field.text});
        if target == "bundle" {
            edit["focus_field"] = json!(true);
        }
        let mut data = screen_action(app, r, Some(&operation), edit, cancel)
            .await
            .map_err(|error| {
                anyhow::anyhow!("{i} fields matched. {error:#} Check the form before retrying.")
            })?;
        ensure!(
            data.is_object(),
            "Missing field result. Check the form before retrying."
        );
        if data["ok"] != true || data["matches"] != true {
            let error = data["error"].as_str().unwrap_or("The value did not match.");
            let message = format!("Field {}: {error} Check the form before retrying.", i + 1);
            data["partial"] = json!(i > 0 || data["ok"] == true);
            data["ok"] = json!(false);
            data["filled"] = json!(i);
            data["error"] = json!(message);
            return Ok(data);
        }
    }
    Ok(json!({"ok":true,"filled":fields.len()}))
}

pub(super) async fn execute(
    app: &App,
    r: &Run,
    id: &str,
    auth: Authorized,
    cancel: &CancellationToken,
) -> Result<Value> {
    let a = auth.into_args();
    let surface = required(&a, "surface")?;
    ensure!(
        matches!(surface, "browser" | "mac" | "personal"),
        "Unknown control surface"
    );
    let action = required(&a, "action")?;
    ensure!(
        surface != "mac" || action != "type" || a["focus_field"].is_null(),
        "Use fill with explicit field IDs to move focus. Plain type requires the focused field."
    );
    if action == "help" {
        let mut help = help::screen(&a["surface"])?;
        help["ok"] = json!(true);
        return Ok(help);
    }
    if surface == "browser" && matches!(action, "keydown" | "keyup" | "key_down" | "key_up") {
        bail!(
            "Use action:'key' with key or simultaneous keys and duration_ms. Helix releases them automatically."
        );
    }
    if matches!(surface, "browser" | "personal") && action == "click" && !a["element"].is_null() {
        // Both web adapters activate an element with a DOM click, ignoring pointer options.
        let modifiers = &a["modifiers"];
        ensure!(
            (a["button"].is_null() || a["button"] == "left")
                && (modifiers.is_null() || modifiers.as_array().is_some_and(Vec::is_empty))
                && (a["count"].is_null() || a["count"].as_f64() == Some(1.0))
                && (a["duration_ms"].is_null() || a["duration_ms"].as_f64() == Some(0.0)),
            "An element ID supports only a single plain left click. For a right click, modifiers or a hold, use x,y without an ID in the Helix browser."
        );
    }
    let observation = screen_observation(&a)?;
    let may_submit = matches!(action, "click" | "key");
    let tab_status = surface == "browser" && action == "status";
    let viewport = surface == "browser" && action == "viewport";
    if !app.broker.available()
        && app.transaction(|db| {
            r.check_effect(db)?;
            if !app.broker.arm_wait() {
                return Ok(false);
            }
            if r.job.is_some() {
                // Share the reconnect signal without replacing the chat's wait.
                db.execute(
                    "INSERT OR IGNORE INTO interface_waits VALUES(?,?,?)",
                    params![r.id, r.revision, id],
                )?;
                return Ok(true);
            }
            db.execute(
                "INSERT OR REPLACE INTO interface_waits VALUES(?,?,?)",
                params![r.id, r.revision, id],
            )?;
            db.execute("UPDATE runs SET wait_for='interface' WHERE id=?", [&r.id])?;
            event(
                db,
                &r.id,
                "status",
                "Waiting for the Helix interface",
                json!({"tool":"screen"}),
            )?;
            Ok(true)
        })?
    {
        return Ok(json!({"waiting_for":"interface","executed":false}));
    }
    let mutating = matches!(
        action,
        "type"
            | "click"
            | "move"
            | "drag"
            | "upload"
            | "close"
            | "open"
            | "navigate"
            | "reload"
            | "key"
            | "scroll"
            | "activate"
            | "focus"
            | "js"
    ) || selects_option(&a)
        || viewport
        || (surface == "browser" && matches!(action, "console" | "network") && a["clear"] == true);
    let mut data = if action == "fill" {
        fill_form(app, r, id, a, cancel).await?
    } else {
        screen_action(app, r, mutating.then_some(id), a, cancel).await?
    };
    if let Some(mut request) = observation {
        if data["ok"] != true || data["loading"] == true || data["download"] == true {
            return Ok(data);
        }
        // A passive status query can address an unselected tab. Never
        // select it or dispatch a capture against the current tab instead.
        if tab_status && data["selected"] != true {
            data["observation_error"] = json!("Select this tab before requesting a view.");
            return Ok(data);
        }
        if request["surface"] == "browser" && request["tab"].is_null() {
            request["tab"] = data["tab"].clone();
        }
        if may_submit && request["settle_ms"].is_null() {
            // An explicit delay runs in WebKit so hidden pages keep animating.
            // Give asynchronous form responses and short transitions a chance
            // to land. The input is already recorded and the broker is free.
            tokio::select! {
                _ = cancel.cancelled() => return Ok(data),
                _ = tokio::time::sleep(Duration::from_millis(180)) => {}
            }
        }
        // Recheck the live task and selected tab or foreground app on a
        // separate dispatch. A lost focus must never trigger reactivation.
        let view: Result<()> = async {
            let mut view = app.broker.execute(r, request, None, cancel, app).await?;
            ensure!(
                view["ok"] == true,
                "{}",
                view["error"].as_str().unwrap_or("Check the view again.")
            );
            sources::screen(app, r, id, &mut view).await?;
            // A snapshot's width and height describe image pixels. Preserve
            // the viewport in points even on Retina or for a cropped image.
            if viewport && view["width"].is_number() {
                data["viewport"] = json!({"width":data["width"], "height":data["height"]});
            }
            if let Value::Object(fields) = view {
                for (key, value) in fields {
                    if key != "ok" {
                        data[key] = value;
                    }
                }
            }
            Ok(())
        }
        .await;
        if let Err(error) = view {
            data["observation_error"] = json!(error.to_string());
        }
    } else {
        sources::screen(app, r, id, &mut data).await?;
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{find, tests::setup, tools, uuid};

    #[tokio::test]
    async fn viewport_points_survive_an_observed_retina_snapshot() -> Result<()> {
        let (_tmp, app, run) = setup().await?;
        app.broker.arrived(&app, &uuid())?;
        let cancel = CancellationToken::new();
        let id = uuid();
        let resize = tools::execute(
            &app,
            &run,
            &id,
            "screen",
            json!({"surface":"browser","tab":"site","action":"viewport","preset":"mobile","observe":"snapshot"}),
            &cancel,
        );
        let interface = async {
            let first = app.broker.next(&app, Some(1000)).await;
            assert_eq!(first["request"]["action"], "viewport");
            app.broker.reply(json!({"id":first["id"],"result":{"ok":true,"width":390,"height":844,"preset":"mobile"}}))?;
            let next = app.broker.next(&app, Some(1000)).await;
            assert_eq!(
                next["request"],
                json!({"surface":"browser","tab":"site","action":"snapshot","owner":run.id})
            );
            app.broker
                .reply(json!({"id":next["id"],"result":{"ok":true,"width":780,"height":1688}}))?;
            Ok::<_, anyhow::Error>(())
        };
        let (result, ()) = tokio::try_join!(resize, interface)?;
        assert_eq!(result["width"], 780);
        assert_eq!(result["viewport"], json!({"width":390,"height":844}));
        Ok(())
    }

    #[tokio::test]
    async fn browser_diagnostics_preserve_filters_and_record_only_state_changes() -> Result<()> {
        let (_tmp, app, run) = setup().await?;
        app.broker.arrived(&app, &uuid())?;
        let cancel = CancellationToken::new();
        for (mut args, changes_state) in [
            (
                json!({"action":"network","status":404,"url_contains":"missing"}),
                false,
            ),
            (json!({"action":"console","level":"warn","limit":2}), false),
            (json!({"action":"inspect","id":"button"}), false),
            (json!({"action":"console","clear":true}), true),
            (json!({"action":"network","clear":true}), true),
            (json!({"action":"viewport","preset":"mobile"}), true),
        ] {
            let id = uuid();
            args["surface"] = json!("browser");
            args["tab"] = json!("page");
            let mut expected = args.clone();
            expected["owner"] = json!(run.id);
            if args["action"] == "inspect" {
                expected.as_object_mut().unwrap().remove("id");
                expected["element"] = json!("button");
            }
            let action = tools::execute(&app, &run, &id, "screen", args, &cancel);
            let interface = async {
                let dispatch = app.broker.next(&app, Some(1000)).await;
                assert_eq!(dispatch["request"], expected);
                app.broker
                    .reply(json!({"id":dispatch["id"],"result":{"ok":true}}))?;
                Ok::<_, anyhow::Error>(())
            };
            let (result, ()) = tokio::try_join!(action, interface)?;
            assert_eq!(result["ok"], true);
            let receipt = find(
                &app.db.lock(),
                "SELECT status FROM effects WHERE id=?",
                [&id],
            )?;
            assert_eq!(receipt.as_deref(), changes_state.then_some("confirmed"));
        }
        Ok(())
    }
}
