//! Authenticated Gmail REST operations. Keep diagnostics separate from request
//! URLs, authorization headers and raw response bodies.
use crate::{Access, access_for, id, mail, optional, required, strings, write::WriteIntent};
use anyhow::{Context, Result, anyhow, bail, ensure};
use futures_util::{StreamExt, stream};
use reqwest::{Client, Method, Request, RequestBuilder, StatusCode, Url};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

mod batch;

const BASE: &str = "https://gmail.googleapis.com/gmail/v1/users/me/";
const MAX_RESPONSE: usize = 48 * 1024 * 1024;

pub(crate) struct Reply {
    pub status: StatusCode,
    pub retry_after: Option<Duration>,
    pub content_type: String,
    pub body: Vec<u8>,
}

pub(crate) struct Api<'a> {
    http: &'a Client,
    token: &'a str,
    guards: Option<(&'a CancellationToken, &'a CancellationToken)>,
    intent: Option<&'a WriteIntent<'a>>,
    pub attachments: Arc<mail::AttachmentCache>,
    #[cfg(test)]
    pub fixture: Option<&'a crate::tests::Fixture>,
}

#[derive(Debug)]
pub(crate) struct Rejected {
    pub status: StatusCode,
    detail: String,
    retry_after: Option<Duration>,
}

#[cfg(not(test))]
fn retry_after(value: &str) -> Option<Duration> {
    if let Ok(seconds) = value.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    date.signed_duration_since(chrono::Utc::now()).to_std().ok()
}

impl Rejected {
    /// Whether the reply proves that a write was not applied.
    pub fn refused(&self) -> bool {
        self.status.is_client_error() && self.status != StatusCode::REQUEST_TIMEOUT
    }

    fn new(status: StatusCode, body: &Value, token: &str) -> Self {
        let error = body.get("error").unwrap_or(body);
        // Google reports both quota and permission failures as HTTP 403.
        // Prefer a specific reason to the more general status name.
        let reason = [
            &error["errors"][0]["reason"],
            &error["details"][0]["reason"],
            &error["reason"],
            &error["status"],
        ]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
                && !s.contains(token)
        });
        let message = error["message"]
            .as_str()
            .or_else(|| error["errors"][0]["message"].as_str())
            .unwrap_or_default();
        let lower = message.to_ascii_lowercase();
        let end = ["authorization:", "bearer "]
            .iter()
            .filter_map(|key| lower.find(key))
            .min()
            .unwrap_or(message.len());
        // Preserve Google's project-specific setup links and the instructions
        // that follow. A URL carrying credentials keeps only its base path.
        let mut message = message[..end]
            .split_whitespace()
            .map(|word| {
                if let Some((base, query)) = word.split_once(['?', '#'])
                    && query
                        .split(['&', '#'])
                        .filter_map(|p| p.split_once('='))
                        .any(|(key, _)| {
                            matches!(
                                key.to_ascii_lowercase().as_str(),
                                "token"
                                    | "access_token"
                                    | "refresh_token"
                                    | "id_token"
                                    | "code"
                                    | "client_secret"
                                    | "key"
                            )
                        })
                {
                    return base;
                }
                word
            })
            .collect::<Vec<_>>()
            .join(" ")
            .replace(token, "[redacted]");
        message.truncate(message.floor_char_boundary(512));
        let detail = match reason {
            Some(code) if !message.is_empty() => format!("{code} · {message}"),
            Some(code) => code.to_owned(),
            None => message,
        };
        Self {
            status,
            detail,
            retry_after: None,
        }
    }
}

impl std::error::Error for Rejected {}
impl fmt::Display for Rejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Gmail HTTP {}. ", self.status)?;
        if !self.detail.is_empty() {
            return f.write_str(&self.detail);
        }
        match self.status {
            StatusCode::UNAUTHORIZED => {
                f.write_str("Gmail authorization expired. Reconnect the account.")
            }
            StatusCode::FORBIDDEN => {
                f.write_str("Gmail denied access. Check app permissions and account policy.")
            }
            StatusCode::NOT_FOUND => f.write_str("The Gmail item was not found."),
            StatusCode::TOO_MANY_REQUESTS => f.write_str("Gmail rate limit reached."),
            _ => f.write_str("The request failed."),
        }
    }
}

impl<'a> Api<'a> {
    pub fn new(http: &'a Client, token: &'a str) -> Self {
        Self {
            http,
            token,
            guards: None,
            intent: None,
            attachments: Arc::default(),
            #[cfg(test)]
            fixture: None,
        }
    }

    pub fn guarded(
        mut self,
        owner: &'a CancellationToken,
        run: &'a CancellationToken,
        intent: &'a WriteIntent<'a>,
        attachments: Arc<mail::AttachmentCache>,
    ) -> Self {
        self.guards = Some((owner, run));
        self.intent = Some(intent);
        self.attachments = attachments;
        self
    }

    async fn dispatch(&self, request: RequestBuilder) -> Result<Reply> {
        let request = request
            .build()
            .map_err(|_| anyhow!("Could not build the Gmail request."))?;
        let reply = if let Some((owner, run)) = self.guards {
            ensure!(
                !owner.is_cancelled() && !run.is_cancelled(),
                "Gmail operation cancelled."
            );
            if request.method() != Method::GET {
                self.intent
                    .context("Gmail write intent missing.")?
                    .begin()?;
            }
            tokio::select! {
                biased;
                _ = owner.cancelled() => bail!("Gmail disconnected."),
                _ = run.cancelled() => bail!("Gmail operation cancelled."),
                result = self.transport(request) => result?,
            }
        } else {
            ensure!(
                request.method() == Method::GET,
                "Gmail write intent missing."
            );
            self.transport(request).await?
        };
        if !reply.status.is_success() {
            let body = serde_json::from_slice(&reply.body).unwrap_or_default();
            let mut rejected = Rejected::new(reply.status, &body, self.token);
            rejected.retry_after = reply.retry_after;
            return Err(rejected.into());
        }
        Ok(reply)
    }

    pub async fn fetch(&self, request: RequestBuilder) -> Result<Value> {
        let reply = self.dispatch(request).await?;
        serde_json::from_slice(&reply.body).map_err(|_| anyhow!("Unreadable Gmail response."))
    }

    pub fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{BASE}{path}"))
            .bearer_auth(self.token)
    }

    #[cfg(test)]
    async fn transport(&self, request: Request) -> Result<Reply> {
        self.fixture
            .expect("test attempted a live Gmail request")
            .reply(request)
            .await
    }

    #[cfg(not(test))]
    async fn transport(&self, request: Request) -> Result<Reply> {
        let response = self.http.execute(request).await.map_err(|e| {
            if e.is_timeout() {
                anyhow!("Gmail request timed out.")
            } else if e.is_connect() {
                anyhow!("Could not connect to Gmail.")
            } else {
                anyhow!("Gmail request failed. {}", e.without_url())
            }
        })?;
        let status = response.status();
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(retry_after);
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        // A malformed or interrupted error body must not erase the HTTP
        // rejection. Mutation recovery depends on keeping its status.
        let body = if status.is_success() {
            Self::body(response, MAX_RESPONSE).await?
        } else {
            Self::body(response, 64 * 1024).await.unwrap_or_default()
        };
        Ok(Reply {
            status,
            retry_after,
            content_type,
            body,
        })
    }

    #[cfg(not(test))]
    async fn body(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow!("Gmail response interrupted."))?
        {
            ensure!(
                bytes.len() + chunk.len() <= limit,
                "Gmail response exceeded the size limit."
            );
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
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
        if let Some(q) = optional(args, "q") {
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
        let one = !args["id"].is_null();
        let ids = if one {
            ensure!(args["ids"].is_null(), "Choose id or ids.");
            vec![id(required(args, "id")?)?]
        } else {
            selection(args, 50)?
        };
        let mut items = vec![Value::Null; ids.len()];
        let mut bytes = 0;
        let mut reads = stream::iter(0..ids.len())
            .map(|index| {
                let read = self.read_item(account, action, ids[index], args);
                async move { (index, read.await) }
            })
            .buffer_unordered(8);
        loop {
            // Drop all pending GETs and retry timers on cancellation. A cancelled
            // batch must not look like a successful read with per-item errors.
            let next = if let Some((owner, run)) = self.guards {
                tokio::select! {
                    biased;
                    _ = owner.cancelled() => bail!("Gmail disconnected."),
                    _ = run.cancelled() => bail!("Gmail operation cancelled."),
                    next = reads.next() => next,
                }
            } else {
                reads.next().await
            };
            let Some((index, entry)) = next else {
                break;
            };
            if one {
                return entry;
            }
            let entry = entry.unwrap_or_else(|e| json!({"id":ids[index], "error": e.to_string()}));
            bytes += serde_json::to_vec(&entry)?.len();
            ensure!(bytes <= MAX_RESPONSE, "Reduce the Gmail batch size.");
            items[index] = entry;
        }
        let mut result = json!({});
        result["items"] = Value::Array(items);
        Ok(result)
    }

    async fn read_item(
        &self,
        account: &str,
        action: &str,
        item: &str,
        args: &Value,
    ) -> Result<Value> {
        let format = if args["headers_only"] == true {
            "metadata"
        } else {
            "full"
        };
        let path = format!("{action}s/{item}");
        let fetch = || {
            self.fetch(
                self.request(Method::GET, &path)
                    .query(&[("format", format)]),
            )
        };
        let mut response = fetch().await;
        // Retry only a refused read. Never repeat a write or a whole batch.
        for seconds in [1, 2] {
            let Some(error) = response
                .as_ref()
                .err()
                .and_then(|e| e.downcast_ref::<Rejected>())
            else {
                break;
            };
            if error.status != StatusCode::TOO_MANY_REQUESTS {
                break;
            }
            let delay = Duration::from_secs(seconds).max(error.retry_after.unwrap_or_default());
            if delay > Duration::from_secs(45) {
                // A longer quota pause outlasts the client's request timeout.
                break;
            }
            tokio::time::sleep(delay).await;
            response = fetch().await;
        }
        let v = response?;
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
    }

    async fn label_change(&self, action: &str, args: &Value) -> Result<Value> {
        let mut body = json!({});
        if !args["color"].is_null() || action == "label_color" {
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
}

fn kind(args: &Value) -> Result<&'static str> {
    match optional(args, "kind") {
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
    let Some(value) = optional(args, key) else {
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
