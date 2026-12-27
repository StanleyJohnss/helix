//! Gmail accepts one label mutation for a set of message IDs. Thread and
//! Trash operations have distinct endpoints, so group their HTTP requests.
use super::{Api, Rejected, Reply, kind, selection};
use crate::{id, strings};
use anyhow::{Context, Result, ensure};
use mail_parser::MessageParser;
use reqwest::{Method, RequestBuilder, StatusCode};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt::Write;

const PER_BATCH: usize = 50;

impl Api<'_> {
    pub(super) async fn bulk(&self, action: &str, args: &Value) -> Result<Value> {
        let ids = selection(args, 1000)?;
        let kind = kind(args)?;
        ensure!(
            args["q"].is_null(),
            "Pass message or thread IDs in ids. Use search for a query."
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
        if ids.len() > 1 && kind == "messages" && route == "modify" {
            let mut body = body.context("Missing Gmail label changes.")?;
            body["ids"] = json!(ids);
            self.dispatch(
                self.request(Method::POST, "messages/batchModify")
                    .json(&body),
            )
            .await?;
            // A successful batchModify has an empty body and no per-item IDs.
            return Ok(json!({"batch_accepted":ids,"completed":[],"failed":[],
                             "outcome_unknown":[],"not_attempted":[],"partial":false}));
        }
        let mut report = Report::default();
        if let [item] = ids.as_slice() {
            let mut request = self
                .request(Method::POST, &format!("{kind}/{item}/{route}"))
                .query(&[("fields", "id")]);
            if let Some(body) = &body {
                request = request.json(body);
            }
            ensure!(
                self.fetch(request).await?["id"] == *item,
                "Gmail did not confirm the expected item ID."
            );
            report.done.push(item);
        } else {
            for chunk in ids.chunks(PER_BATCH) {
                let request = self.multipart(kind, route, chunk, body.as_ref());
                match self.dispatch(request).await {
                    Ok(reply) => report.read(chunk, reply, self.token),
                    Err(e) if report.count() == 0 => return Err(e),
                    Err(e) => {
                        for item in chunk {
                            report.error(item, &e);
                        }
                        break;
                    }
                }
                if report.stop {
                    break;
                }
            }
        }
        Ok(report.receipt(&ids))
    }

    fn multipart(
        &self,
        kind: &str,
        route: &str,
        ids: &[&str],
        body: Option<&Value>,
    ) -> RequestBuilder {
        // IDs passed selection() and the only body is a JSON label patch,
        // so nested values cannot introduce a line break or a MIME boundary.
        let payload = body.map(Value::to_string).unwrap_or_default();
        let mut data = String::new();
        // Both writes format only strings and integers into a String. Neither
        // their Display implementations nor the destination can fail.
        for (index, id) in ids.iter().enumerate() {
            write!(
                data,
                "--helix_batch\r\n\
                 Content-Type: application/http\r\n\
                 Content-ID: <item{index}@helix.invalid>\r\n\r\n\
                 POST /gmail/v1/users/me/{kind}/{id}/{route}?fields=id HTTP/1.1\r\n"
            )
            .expect("formatting a batch header");
            if !payload.is_empty() {
                data.push_str("Content-Type: application/json\r\n");
            }
            write!(
                data,
                "Content-Length: {}\r\n\r\n{payload}\r\n",
                payload.len()
            )
            .expect("formatting a batch body");
        }
        data.push_str("--helix_batch--\r\n");
        self.http
            .post("https://gmail.googleapis.com/batch/gmail/v1")
            .bearer_auth(self.token)
            .header("Content-Type", "multipart/mixed; boundary=helix_batch")
            .body(data)
    }
}

#[derive(Default)]
struct Report<'a> {
    done: Vec<&'a str>,
    failed: Vec<Value>,
    unknown: Vec<&'a str>,
    reason: Option<String>,
    stop: bool,
}

impl<'a> Report<'a> {
    fn count(&self) -> usize {
        self.done.len() + self.failed.len() + self.unknown.len()
    }

    fn error(&mut self, id: &'a str, error: &anyhow::Error) {
        if let Some(reject) = error.downcast_ref::<Rejected>()
            && reject.refused()
        {
            self.failed
                .push(json!({"id":id,"error":reject.to_string()}));
            self.stop |= matches!(reject.status.as_u16(), 401 | 403 | 429);
        } else {
            self.reason.get_or_insert_with(|| error.to_string());
            self.unknown.push(id);
            self.stop = true;
        }
    }

    fn read(&mut self, chunk: &[&'a str], reply: Reply, token: &str) {
        let mut raw = format!("Content-Type: {}\r\n\r\n", reply.content_type).into_bytes();
        raw.extend_from_slice(&reply.body);
        let message = MessageParser::default().parse(&raw);
        // Use each part's identity even when a proxy reorders responses.
        // A duplicate receipt cannot confirm either outcome for that ID.
        let mut by_id = HashMap::new();
        for part in message.iter().flat_map(|m| m.parts().skip(1)) {
            if let Some(id) = part.content_id() {
                by_id
                    .entry(id.strip_prefix("response-").unwrap_or(id))
                    .and_modify(|entry| *entry = None)
                    .or_insert(Some(part));
            }
        }
        for (index, &id) in chunk.iter().enumerate() {
            let result = (|| -> Result<()> {
                let part = by_id
                    .get(format!("item{index}@helix.invalid").as_str())
                    .copied()
                    .flatten()
                    .context("Missing or ambiguous Gmail batch item.")?;
                let text = std::str::from_utf8(part.raw_body())?;
                let (headers, body) = text
                    .split_once("\r\n\r\n")
                    .or_else(|| text.split_once("\n\n"))
                    .context("Malformed Gmail batch receipt.")?;
                let mut status = headers
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .split_whitespace();
                ensure!(
                    status.next().is_some_and(|v| v.starts_with("HTTP/")),
                    "Invalid Gmail batch response."
                );
                let status = StatusCode::from_bytes(status.next().unwrap_or_default().as_bytes())?;
                let value: Value = serde_json::from_str(body).unwrap_or_default();
                if !status.is_success() {
                    return Err(Rejected::new(status, &value, token).into());
                }
                ensure!(
                    value["id"] == id,
                    "Gmail did not confirm the expected item ID."
                );
                Ok(())
            })();
            match result {
                Ok(()) => self.done.push(id),
                Err(e) => self.error(id, &e),
            }
        }
    }

    fn receipt(self, ids: &[&str]) -> Value {
        let mut result = json!({
            "completed":self.done,"failed":self.failed,"outcome_unknown":self.unknown,
            "not_attempted":&ids[self.count()..],"partial":self.done.len()!=ids.len(),
        });
        if let Some(reason) = self.reason {
            result["outcome_error"] = json!(reason);
        }
        result
    }
}
