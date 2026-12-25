//! Find new mail for a schedule. Reads only, and never calls a model. The
//! cursor is opaque to the caller, who stores it together with the arrivals.
use crate::{api::Api, api::Rejected, id, mail, required};
use anyhow::{Context, Result};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

/// Headers are read for this many messages per check. Others are only counted.
const DETAILS: usize = 50;
/// A large backlog continues from its last page on the next check.
const HISTORY_PAGES: usize = 20;
/// The newest 1,000 matches. Mail that just arrived is at the top.
const SEARCH_PAGES: usize = 2;
/// Gmail can list a message in history shortly before search finds it.
const SETTLE: i64 = 300;
const RESYNC_OVERLAP: i64 = 600;
const RESYNC_MESSAGES: usize = 200;
const REMEMBERED: usize = 1000;

#[derive(Debug, Serialize, Deserialize)]
struct Cursor {
    history: String,
    /// Mail received before this moment never starts a run.
    since: i64,
    checked: i64,
    /// Recently reported messages, so a full resync cannot report them again.
    seen: Vec<String>,
    /// New messages the search has not matched yet, with their detection time.
    unsettled: Vec<(String, i64)>,
}

/// New matching messages. `items` has the ID, thread, sender, subject and time
/// of the first ones, oldest first. All text in it comes from the senders.
#[derive(Debug)]
pub struct NewMail {
    pub cursor: Value,
    /// False if storing the new cursor would gain nothing. Saves a disk write
    /// for each check of an idle mailbox.
    pub moved: bool,
    pub count: usize,
    pub items: Vec<Value>,
}

fn line(value: Option<&str>) -> String {
    let text: String = value
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect();
    text.trim().to_owned()
}

fn not_found(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<Rejected>()
        .is_some_and(|rejected| rejected.status == StatusCode::NOT_FOUND)
}

/// Drafts and the account's own sent mail are not arrivals. A message sent to
/// oneself also has the inbox label.
fn received(message: &Value) -> bool {
    let has = |name: &str| {
        message["labelIds"]
            .as_array()
            .is_some_and(|labels| labels.iter().any(|label| label == name))
    };
    !has("DRAFT") && (!has("SENT") || has("INBOX"))
}

impl Api<'_> {
    pub(crate) async fn watch(
        &self,
        account: &str,
        query: &str,
        cursor: Option<&Value>,
        now: i64,
    ) -> Result<NewMail> {
        let Some(cursor) = cursor else {
            // Mail already in the mailbox stays out of the first run.
            let cursor = Cursor {
                history: self.position(account).await?,
                since: now,
                checked: now,
                seen: vec![],
                unsettled: vec![],
            };
            return Ok(NewMail {
                cursor: serde_json::to_value(cursor)?,
                moved: true,
                count: 0,
                items: vec![],
            });
        };
        let mut cursor: Cursor = serde_json::from_value(cursor.clone())?;
        let before = (cursor.history.clone(), cursor.unsettled.len());
        let stale = (now - cursor.checked).abs() >= 3600;
        let (count, items) = match self.added(&cursor.history).await {
            Ok((history, added)) => {
                cursor.history = history;
                self.match_added(query, &mut cursor, added, now).await?
            }
            Err(error) if not_found(&error) => {
                // Take the position first. Mail arriving during the search is
                // then in both, and `seen` keeps it to one report.
                let history = self.position(account).await?;
                let found = self.resync(query, &mut cursor).await?;
                cursor.history = history;
                cursor.unsettled.clear();
                found
            }
            Err(error) => return Err(error),
        };
        cursor.checked = now;
        let extra = cursor.seen.len().saturating_sub(REMEMBERED);
        cursor.seen.drain(..extra);
        Ok(NewMail {
            moved: stale || count > 0 || before != (cursor.history.clone(), cursor.unsettled.len()),
            cursor: serde_json::to_value(cursor)?,
            count,
            items,
        })
    }

    async fn position(&self, account: &str) -> Result<String> {
        let profile = self
            .perform(
                account,
                crate::Access::Readonly,
                "watch",
                &json!({"action":"profile"}),
            )
            .await?;
        Ok(required(&profile, "historyId")?.to_owned())
    }

    /// Message IDs added after a history position, and the next position.
    async fn added(&self, start: &str) -> Result<(String, Vec<String>)> {
        let mut added = vec![];
        let mut known = HashSet::new();
        let mut page: Option<String> = None;
        let mut last = start.to_owned();
        for _ in 0..HISTORY_PAGES {
            let mut request = self.request(Method::GET, "history").query(&[
                ("startHistoryId", start),
                ("historyTypes", "messageAdded"),
                ("maxResults", "500"),
            ]);
            if let Some(page) = &page {
                request = request.query(&[("pageToken", page)]);
            }
            let reply = self.fetch(request).await?;
            for record in reply["history"].as_array().into_iter().flatten() {
                last = required(record, "id")?.to_owned();
                for entry in record["messagesAdded"].as_array().into_iter().flatten() {
                    let message = id(required(&entry["message"], "id")?)?;
                    if known.insert(message.to_owned()) {
                        added.push(message.to_owned());
                    }
                }
            }
            page = reply["nextPageToken"].as_str().map(str::to_owned);
            if page.is_none() {
                return Ok((required(&reply, "historyId")?.to_owned(), added));
            }
        }
        Ok((last, added))
    }

    async fn match_added(
        &self,
        query: &str,
        cursor: &mut Cursor,
        added: Vec<String>,
        now: i64,
    ) -> Result<(usize, Vec<Value>)> {
        let mut candidates = std::mem::take(&mut cursor.unsettled);
        for message in added {
            if !cursor.seen.contains(&message)
                && !candidates.iter().any(|(known, _)| *known == message)
            {
                candidates.push((message, now));
            }
        }
        if candidates.is_empty() {
            return Ok((0, vec![]));
        }
        let mut wanted: HashSet<&str> = candidates.iter().map(|(id, _)| id.as_str()).collect();
        let mut matched = HashSet::new();
        let mut page = None;
        for _ in 0..SEARCH_PAGES {
            let (ids, next) = self.matches(query, page.as_deref()).await?;
            matched.extend(ids.into_iter().filter(|id| wanted.remove(id.as_str())));
            page = next;
            if wanted.is_empty() || page.is_none() {
                break;
            }
        }
        let (found, rest): (Vec<_>, Vec<_>) = candidates
            .into_iter()
            .partition(|(id, _)| matched.contains(id));
        cursor.unsettled = rest
            .into_iter()
            .filter(|(_, at)| (0..SETTLE).contains(&(now - at)))
            .collect();
        let mut items = vec![];
        let mut count = 0;
        for (index, (message, _)) in found.into_iter().enumerate() {
            if index >= DETAILS {
                count += 1;
            } else if let Some(details) = self.headers(&message).await?
                && received(&details)
            {
                count += 1;
                items.push(describe(&details));
            }
            cursor.seen.push(message);
        }
        Ok((count, items))
    }

    /// The history position expired. Look through the newest matches instead.
    async fn resync(&self, query: &str, cursor: &mut Cursor) -> Result<(usize, Vec<Value>)> {
        let floor = cursor.since.max(cursor.checked - RESYNC_OVERLAP) * 1000;
        let (ids, _) = self.matches(query, None).await?;
        let mut items = vec![];
        for message in ids.into_iter().take(RESYNC_MESSAGES) {
            if cursor.seen.contains(&message) {
                continue;
            }
            let Some(details) = self.headers(&message).await? else {
                continue;
            };
            if internal_ms(&details) < floor {
                break;
            }
            if received(&details) {
                items.push(describe(&details));
            }
            cursor.seen.push(message);
        }
        items.reverse();
        let count = items.len();
        items.truncate(DETAILS);
        Ok((count, items))
    }

    async fn matches(
        &self,
        query: &str,
        page: Option<&str>,
    ) -> Result<(Vec<String>, Option<String>)> {
        let mut request = self
            .request(Method::GET, "messages")
            .query(&[("maxResults", "500"), ("q", query)]);
        if let Some(page) = page {
            request = request.query(&[("pageToken", page)]);
        }
        let reply = self.fetch(request).await?;
        let ids = reply["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|message| Ok(id(required(message, "id")?)?.to_owned()))
            .collect::<Result<_>>()?;
        Ok((ids, reply["nextPageToken"].as_str().map(str::to_owned)))
    }

    /// None if the message was deleted in the meantime.
    async fn headers(&self, message: &str) -> Result<Option<Value>> {
        let request = self
            .request(Method::GET, &format!("messages/{}", id(message)?))
            .query(&[
                ("format", "metadata"),
                ("metadataHeaders", "From"),
                ("metadataHeaders", "Subject"),
            ]);
        match self.fetch(request).await {
            Ok(details) => {
                anyhow::ensure!(
                    details["id"] == message,
                    "Gmail returned a different message."
                );
                Ok(Some(details))
            }
            Err(error) if not_found(&error) => Ok(None),
            Err(error) => Err(error).context("Could not read a new message."),
        }
    }
}

fn internal_ms(message: &Value) -> i64 {
    message["internalDate"]
        .as_str()
        .and_then(|text| text.parse().ok())
        .unwrap_or_default()
}

fn describe(message: &Value) -> Value {
    let header = |name| line(mail::header(&message["payload"], name));
    json!({
        "id": message["id"], "thread": message["threadId"], "from": header("From"),
        "subject": header("Subject"), "received": internal_ms(message) / 1000,
    })
}
