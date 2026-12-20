//! Authenticated Gmail REST operations. Query text and response bodies are
//! deliberately excluded from transport errors.
use crate::{Access, access_for, id, mail, required, strings};
#[cfg(not(test))]
use anyhow::anyhow;
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, Method, RequestBuilder, StatusCode, Url};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fmt;
use tokio_util::sync::CancellationToken;

const BASE: &str = "https://gmail.googleapis.com/gmail/v1/users/me/";
const MAX_RESPONSE: usize = 48 * 1024 * 1024;

pub(crate) struct Api<'a> {
    http: &'a Client,
    token: &'a str,
    guards: Option<(&'a CancellationToken, &'a CancellationToken)>,
    #[cfg(test)]
    pub fixture: Option<&'a crate::tests::Fixture>,
}

#[derive(Debug)]
pub(crate) struct Rejected(pub StatusCode);

impl std::error::Error for Rejected {}
impl fmt::Display for Rejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            StatusCode::UNAUTHORIZED => {
                f.write_str("Gmail authorization expired. Reconnect the account.")
            }
            StatusCode::FORBIDDEN => {
                f.write_str("Gmail denied access. Check app permissions and account policy.")
            }
            StatusCode::NOT_FOUND => f.write_str("The Gmail item was not found."),
            StatusCode::TOO_MANY_REQUESTS => f.write_str("Gmail rate limit reached."),
            other => write!(f, "Gmail returned HTTP {other}."),
        }
    }
}

impl<'a> Api<'a> {
    pub fn new(http: &'a Client, token: &'a str) -> Self {
        Self {
            http,
            token,
            guards: None,
            #[cfg(test)]
            fixture: None,
        }
    }

    pub fn guarded(mut self, owner: &'a CancellationToken, run: &'a CancellationToken) -> Self {
        self.guards = Some((owner, run));
        self
    }

    pub async fn fetch(&self, request: RequestBuilder) -> Result<Value> {
        // A cancellation can arrive while a large MIME message is being built.
        // Check again at each dispatch, including each item of a bulk change.
        if let Some((owner, run)) = self.guards {
            ensure!(
                !owner.is_cancelled() && !run.is_cancelled(),
                "Gmail operation cancelled."
            );
        }
        self.transport(request).await
    }

    pub fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{BASE}{path}"))
            .bearer_auth(self.token)
    }

    #[cfg(test)]
    async fn transport(&self, request: RequestBuilder) -> Result<Value> {
        self.fixture
            .expect("test attempted a live Gmail request")
            .reply(request.build()?)
    }

    #[cfg(not(test))]
    async fn transport(&self, request: RequestBuilder) -> Result<Value> {
        let mut response = request
            .send()
            .await
            .map_err(|_| anyhow!("Gmail did not confirm the request."))?;
        if !response.status().is_success() {
            return Err(Rejected(response.status()).into());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow!("Gmail response interrupted."))?
        {
            ensure!(
                bytes.len() + chunk.len() <= MAX_RESPONSE,
                "Gmail response exceeded the size limit."
            );
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| anyhow!("Unreadable Gmail response."))
    }

    pub async fn get(&self, path: &str) -> Result<Value> {
        self.fetch(self.request(Method::GET, path)).await
    }

    pub async fn perform(
        &self,
        account: &str,
        access: Access,
        operation_id: &str,
        args: &Value,
    ) -> Result<Value> {
        let action = required(args, "action")?;
        let needed = access_for(action)?;
        ensure!(
            needed == Access::Readonly || access == Access::Modify || needed == access,
            "The connected Gmail account does not have this access level."
        );
        match action {
            "profile" => {
                let profile = self.get("profile").await?;
                ensure!(
                    profile["emailAddress"]
                        .as_str()
                        .is_some_and(|a| a.eq_ignore_ascii_case(account)),
                    "Gmail account changed."
                );
                Ok(profile)
            }
            "aliases" => self.aliases().await,
            "search" | "drafts" => self.search(account, action, args).await,
            "message" | "thread" => self.read(account, action, args).await,
            "attachment" => self.attachment(args).await,
            "labels" => self.get("labels").await,
            "label" => {
                self.get(&format!("labels/{}", id(required(args, "id")?)?))
                    .await
            }
            "label_create" | "label_color" => self.label_change(action, args).await,
            "modify" | "archive" | "trash" => self.bulk(action, args).await,
            "draft" => {
                let selected = id(required(args, "id")?)?;
                let draft = self.get(&format!("drafts/{selected}")).await?;
                ensure!(draft["id"] == selected, "Gmail returned a different draft.");
                Ok(json!({
                    "id": draft["id"],
                    "version": draft["message"]["id"],
                    "message": mail::summary(account, &draft["message"], args)?,
                }))
            }
            "reconcile" => self.reconcile(account, args).await,
            "send" | "reply" | "forward" | "draft_create" | "draft_update" | "draft_send" => {
                self.compose(account, operation_id, action, args).await
            }
            _ => bail!("Unknown Gmail action."),
        }
    }

    pub async fn aliases(&self) -> Result<Value> {
        let response = self.get("settings/sendAs").await?;
        let aliases: Vec<_> = response["sendAs"]
            .as_array()
            .context("Gmail sender list unavailable.")?
            .iter()
            .map(|a| {
                json!({
                    "email": a["sendAsEmail"], "display_name": a["displayName"],
                    "primary": a["isPrimary"] == true, "default": a["isDefault"] == true,
                    "verified": a["verificationStatus"] == "accepted" || a["isPrimary"] == true,
                })
            })
            .collect();
        Ok(json!({"aliases": aliases}))
    }

    async fn search(&self, account: &str, action: &str, args: &Value) -> Result<Value> {
        let path = if action == "drafts" {
            "drafts"
        } else {
            kind(args)?
        };
        let n = number(args, "max_results", 50, 1, 500)?;
        let mut request = self.request(Method::GET, path).query(&[("maxResults", n)]);
        if let Some(q) = args.get("q") {
            let query = q.as_str().context("Use a text Gmail query.")?;
            request = request.query(&[("q", query)]);
        }
        if let Some(token) = args["page_token"].as_str() {
            request = request.query(&[("pageToken", token)]);
        }
        if args["include_spam_trash"] == true {
            request = request.query(&[("includeSpamTrash", "true")]);
        }
        for label in strings(args, "label_ids")? {
            ensure!(path != "drafts", "Use q to filter drafts.");
            request = request.query(&[("labelIds", id(label)?)]);
        }
        let mut response = self.fetch(request).await?;
        if let Some(items) = response[path].as_array_mut() {
            for item in items {
                let thread = match path {
                    "threads" => &item["id"],
                    "drafts" => &item["message"]["threadId"],
                    _ => &item["threadId"],
                };
                if let Some(tid) = thread.as_str() {
                    item["url"] = json!(link(account, tid)?);
                }
            }
        }
        Ok(response)
    }

    async fn read(&self, account: &str, action: &str, args: &Value) -> Result<Value> {
        let one = args.get("id").is_some();
        let ids = if one {
            ensure!(args.get("ids").is_none(), "Choose id or ids.");
            vec![id(required(args, "id")?)?]
        } else {
            selection(args, 50)?
        };
        let mut items = vec![];
        let mut bytes = 0;
        for item in ids {
            let format = if args["headers_only"] == true {
                "metadata"
            } else {
                "full"
            };
            let request = self
                .request(Method::GET, &format!("{action}s/{item}"))
                .query(&[("format", format)]);
            let response = self.fetch(request).await;
            let entry = response.and_then(|v| -> Result<Value> {
                ensure!(v["id"] == item, "Gmail returned a different item.");
                if action == "message" {
                    mail::summary(account, &v, args)
                } else {
                    let messages = v["messages"]
                        .as_array()
                        .context("Gmail thread unavailable.")?
                        .iter()
                        .map(|message| mail::summary(account, message, args))
                        .collect::<Result<Vec<_>>>()?;
                    Ok(json!({"id":item, "url":link(account, item)?, "messages":messages}))
                }
            });
            if one {
                return entry;
            }
            let entry = entry.unwrap_or_else(|e| json!({"id":item, "error": e.to_string()}));
            bytes += serde_json::to_vec(&entry)?.len();
            ensure!(bytes <= MAX_RESPONSE, "Reduce the Gmail batch size.");
            items.push(entry);
        }
        Ok(json!({"items": items}))
    }

    async fn label_change(&self, action: &str, args: &Value) -> Result<Value> {
        let mut body = json!({});
        if args.get("color").is_some() || action == "label_color" {
            let color = &args["color"];
            let hex = |key| -> Result<&str> {
                let text = required(color, key)?;
                ensure!(
                    text.len() == 7
                        && text.starts_with('#')
                        && text[1..].bytes().all(|b| b.is_ascii_hexdigit()),
                    "Choose a Gmail palette color."
                );
                Ok(text)
            };
            body["color"] =
                json!({"textColor":hex("textColor")?, "backgroundColor":hex("backgroundColor")?});
        }
        let request = if action == "label_create" {
            body["name"] = json!(required(args, "name")?);
            self.request(Method::POST, "labels")
        } else {
            self.request(
                Method::PATCH,
                &format!("labels/{}", id(required(args, "id")?)?),
            )
        };
        self.fetch(request.json(&body)).await
    }

    async fn bulk(&self, action: &str, args: &Value) -> Result<Value> {
        let ids = selection(args, 1000)?;
        let kind = kind(args)?;
        ensure!(
            args.get("q").is_none(),
            "Use search first, then pass the matching message or thread IDs without q."
        );
        let (route, body) = match action {
            "trash" => ("trash", None),
            "archive" => ("modify", Some(json!({"removeLabelIds":["INBOX"]}))),
            _ => {
                let add = strings(args, "add")?;
                let remove = strings(args, "remove")?;
                ensure!(
                    !add.is_empty() || !remove.is_empty(),
                    "Select labels to add or remove."
                );
                ensure!(
                    add.len() <= 100 && remove.len() <= 100,
                    "Select at most 100 labels per change."
                );
                for label in add.iter().chain(&remove) {
                    id(label)?;
                }
                ensure!(
                    add.iter().all(|label| !remove.contains(label)),
                    "Conflicting label changes."
                );
                (
                    "modify",
                    Some(json!({"addLabelIds":add, "removeLabelIds":remove})),
                )
            }
        };
        // A batchModify success has no per-item results. Use the individual
        // endpoint against the frozen selection to report partial completion.
        let mut done = vec![];
        let mut failed = vec![];
        let mut unknown = vec![];
        let mut pending = ids.iter().copied();
        for item in &mut pending {
            let mut request = self
                .request(Method::POST, &format!("{kind}/{item}/{route}"))
                .query(&[("fields", "id")]);
            if let Some(body) = &body {
                request = request.json(body);
            }
            match self.fetch(request).await {
                Ok(reply) if reply["id"] == item => done.push(item),
                Err(e)
                    if e.downcast_ref::<Rejected>()
                        .is_some_and(|s| s.0.is_client_error()) =>
                {
                    failed.push(json!({"id":item, "error":e.to_string()}));
                    if e.downcast_ref::<Rejected>()
                        .is_some_and(|s| matches!(s.0.as_u16(), 401 | 403 | 429))
                    {
                        break;
                    }
                }
                _ => {
                    unknown.push(item);
                    break;
                }
            }
        }
        Ok(json!({
            "completed":done, "failed":failed, "outcome_unknown":unknown, "not_attempted":pending.collect::<Vec<_>>(),
            "partial":done.len()!=ids.len(),
        }))
    }
}

fn kind(args: &Value) -> Result<&'static str> {
    match args.get("kind") {
        Some(v) if v == "threads" => Ok("threads"),
        Some(v) if v != "messages" => bail!("Choose messages or threads."),
        _ => Ok("messages"),
    }
}

fn selection(args: &Value, max: usize) -> Result<Vec<&str>> {
    let values = strings(args, "ids")?;
    ensure!(
        !values.is_empty() && values.len() <= max,
        "Choose between 1 and {max} Gmail IDs."
    );
    let mut seen = HashSet::new();
    for &value in &values {
        ensure!(seen.insert(id(value)?), "Duplicate Gmail ID in selection.");
    }
    Ok(values)
}

pub(crate) fn number(
    args: &Value,
    key: &str,
    default: usize,
    min: usize,
    max: usize,
) -> Result<usize> {
    let Some(value) = args.get(key) else {
        return Ok(default);
    };
    let number: usize = value
        .as_u64()
        .and_then(|n| n.try_into().ok())
        .with_context(|| format!("Invalid number for {key}."))?;
    ensure!(
        (min..=max).contains(&number),
        "Gmail {key} must be between {min} and {max}."
    );
    Ok(number)
}

pub(crate) fn link(account: &str, thread: &str) -> Result<String> {
    let mut url = Url::parse("https://mail.google.com/mail/")?;
    url.query_pairs_mut().append_pair("authuser", account);
    url.set_fragment(Some(&format!("all/{}", id(thread)?)));
    Ok(url.to_string())
}
