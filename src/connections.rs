//! Settings commands for sign-in to the owner's remote MCP servers. The
//! model has no way to reach them.
use crate::*;

const LOGIN: &str = "mcp";

pub async fn command(app: &App, op: &str, a: &Value) -> Result<Value> {
    let retired = match op {
        "status" => return app.sign_ins.status().await,
        "cancel_login" => {
            if let Some(cancel) = app.login.lock().remove(LOGIN) {
                cancel.cancel();
            }
            return app.sign_ins.status().await;
        }
        "login" => {
            let server = required(a, "server")?;
            let token = app.shutdown.child_token();
            {
                let mut logins = app.login.lock();
                ensure!(!logins.contains_key(LOGIN), "Sign-in already in progress");
                logins.insert(LOGIN.to_owned(), token.clone());
            }
            let result = tokio::select! {
                _ = token.cancelled() => Err(anyhow::anyhow!("Sign-in cancelled.")),
                result = app.sign_ins.login(server) => result,
            };
            app.login.lock().remove(LOGIN);
            result?
        }
        "logout" => app.sign_ins.logout(required(a, "server")?).await?,
        _ => bail!("Unknown MCP connection command"),
    };
    let server = required(a, "server")?;
    let closing = app.extensions.lock().release_server(server);
    // Sessions of this sign-in can no longer be used. Do not hold up Settings
    // for a server that is slow to say goodbye.
    let _ = tokio::time::timeout(Duration::from_secs(3), closing).await;
    let revoked = retired.revoke().await;
    let mut status = app.sign_ins.status().await?;
    if op == "logout" && revoked == Some(false) {
        status["warning"] = json!(format!(
            "Signed out on this Mac. {server} did not confirm that it ended the sign-in. You can check connected apps in your account there."
        ));
    }
    Ok(status)
}
