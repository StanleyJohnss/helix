//! Outgoing mail is always constructed for the specified recipients. A reply's
//! recipients are never inferred from untrusted From or Reply-To headers.
use crate::{
    api::{Api, Rejected, link},
    id,
    mail::{Attachment, MAX_ATTACHMENT, decode, filename, header, mime_type},
    mailbox, optional, required, strings,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use mail_builder::{MessageBuilder, headers::address::Address};
use mail_parser::{Message, MessageParser, html_to_text};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const MAX_RAW: usize = 32 * 1024 * 1024;
const MAX_FILES: usize = 100;

fn message_id(account: &str, operation_id: &str) -> String {
    let digest = Sha256::new()
        .chain_update(account)
        .chain_update([0])
        .chain_update(operation_id)
        .finalize();
    format!("hx.{}@helix.invalid", URL_SAFE_NO_PAD.encode(digest))
}

/// Compare delivery intents within a single mailbox, including records
/// created before display names and optional null fields were supported.
/// Keep recipient roles separate and never rewrite the actual MIME envelope.
pub fn delivery_key(args: &Value) -> String {
    let address = |v: &Value| match v.as_str().and_then(|s| mailbox(s).ok()) {
        Some(email) => email.to_ascii_lowercase(),
        None => v.to_string(),
    };
    let recipients = |key: &str| {
        let mut list: Vec<_> = args[key]
            .as_array()
            .into_iter()
            .flatten()
            .map(address)
            .collect();
        list.sort_unstable();
        list.dedup();
        list
    };
    let attachments: Vec<_> = args["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|file| {
            file.as_object()
                .into_iter()
                .flatten()
                .filter(|(_, v)| !v.is_null())
                .collect::<BTreeMap<_, _>>()
        })
        .collect();
    let action = &args["action"];
    let fields = (
        action,
        address(optional(args, "from").unwrap_or(&args["account"])),
        recipients("to"),
        recipients("cc"),
        recipients("bcc"),
        (action != "send").then_some(&args["id"]),
        (action == "draft_send").then_some(&args["version"]),
        (action == "send").then_some(&args["subject"]),
        &args["body"],
        attachments,
    );
    let mut digest = Sha256::new();
    // All values are already JSON or strings, the maps have string keys,
    // and the digest writer performs no fallible I/O.
    serde_json::to_writer(&mut digest, &fields).expect("Serializing Gmail JSON into a digest");
    format!("{:x}", digest.finalize())
}

#[derive(Clone, Copy, serde::Serialize)]
#[serde(transparent)]
struct Recipient<'a> {
    email: &'a str,
    #[serde(skip)]
    name: Option<&'a str>,
}

impl<'a> Recipient<'a> {
    fn parse(value: &'a str) -> Result<Self> {
        let email = mailbox(value)?;
        let name = value
            .split_once('<')
            .map(|(name, _)| name.trim().trim_matches('"'))
            .filter(|name| !name.is_empty());
        Ok(Self { email, name })
    }
}

impl<'a> From<Recipient<'a>> for Address<'a> {
    fn from(recipient: Recipient<'a>) -> Self {
        Self::new_address(recipient.name, recipient.email)
    }
}

struct Envelope<'a> {
    from: Recipient<'a>,
    to: Vec<Recipient<'a>>,
    cc: Vec<Recipient<'a>>,
    bcc: Vec<Recipient<'a>>,
}

impl<'a> Envelope<'a> {
    fn new(account: &'a str, args: &'a Value, draft: bool) -> Result<Self> {
        let from = Recipient::parse(match optional(args, "from") {
            Some(_) => required(args, "from")?,
            None => account,
        })?;
        let addresses = |key| {
            strings(args, key)?
                .into_iter()
                .map(Recipient::parse)
                .collect::<Result<Vec<_>>>()
        };
        let result = Self {
            from,
            to: addresses("to")?,
            cc: addresses("cc")?,
            bcc: addresses("bcc")?,
        };
        let count = result.to.len() + result.cc.len() + result.bcc.len();
        ensure!(count <= 500, "Too many Gmail recipients.");
        ensure!(draft || count > 0, "Specify the recipients before sending.");
        Ok(result)
    }

    fn begin(&self, identifier: String) -> MessageBuilder<'a> {
        let mut builder = MessageBuilder::new().from(self.from).message_id(identifier);
        if !self.to.is_empty() {
            builder = builder.to(self.to.clone());
        }
        if !self.cc.is_empty() {
            builder = builder.cc(self.cc.clone());
        }
        if !self.bcc.is_empty() {
            builder = builder.bcc(self.bcc.clone());
        }
        builder
    }

    fn verify(&self, draft: &Message<'_>, allow_missing_from: bool) -> Result<()> {
        for (key, stored, expected) in [
            ("From", draft.from(), &[self.from][..]),
            ("To", draft.to(), &self.to),
            ("Cc", draft.cc(), &self.cc),
            ("Bcc", draft.bcc(), &self.bcc),
        ] {
            // Gmail's web composer may defer From until send. The outgoing
            // message must still carry the account or a verified alias.
            let count = draft.headers().all(key).count();
            if allow_missing_from && key == "From" && count == 0 {
                continue;
            }
            let current = stored
                .into_iter()
                .flat_map(|list| list.mailboxes())
                .map(|address| address.address().context("Invalid draft recipient."))
                .collect::<Result<Vec<_>>>()?;
            ensure!(
                count <= 1
                    && current.len() == expected.len()
                    && current
                        .iter()
                        .zip(expected)
                        .all(|(a, b)| a.eq_ignore_ascii_case(b.email)),
                "Draft sender or recipients changed. Review the draft again."
            );
        }
        Ok(())
    }
}

/// Whether an identifier can be written into a header as it is.
fn safe_id(identifier: &str) -> bool {
    identifier.len() <= 768
        && identifier.contains('@')
        && identifier
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'<' | b'>'))
}

/// Link a message to its thread. Old or broken mailers write identifiers that
/// are not valid. Leave those out, because Gmail also gets the thread itself.
fn thread_headers<'a>(
    mut builder: MessageBuilder<'a>,
    original: &Message<'_>,
    replying: bool,
) -> MessageBuilder<'a> {
    let mut references = original
        .references()
        .into_iter()
        .flat_map(|v| v.iter())
        .filter(|item| safe_id(item))
        .map(String::from)
        .collect::<Vec<_>>();
    let parents = if replying {
        let parent = original.message_id().filter(|item| safe_id(item));
        references.extend(parent.map(String::from));
        parent.into_iter().map(String::from).collect::<Vec<_>>()
    } else {
        original
            .in_reply_to()
            .into_iter()
            .flat_map(|v| v.iter())
            .filter(|item| safe_id(item))
            .map(String::from)
            .collect()
    };
    if !references.is_empty() {
        builder = builder.references(references);
    }
    if !parents.is_empty() {
        builder = builder.in_reply_to(parents);
    }
    builder
}

fn retain_files(message: &Message<'_>, files: &mut Vec<Attachment>) -> Result<()> {
    for part in message.attachments() {
        let (data, problems) = part.decoded_checked();
        ensure!(
            problems.is_empty(),
            "The source contains a damaged attachment."
        );
        let mime = part
            .content_type()
            .map(|ct| format!("{}/{}", ct.ctype(), ct.subtype().unwrap_or_default()))
            .unwrap_or_default();
        let file = Attachment {
            filename: filename(part.attachment_name().unwrap_or("attachment.bin")),
            mime: mime_type(&mime),
            data: data.into_owned(),
        };
        append(files, file)?;
    }
    Ok(())
}

fn append(files: &mut Vec<Attachment>, file: Attachment) -> Result<()> {
    ensure!(
        files.len() < MAX_FILES
            && files.iter().map(|f| f.data.len()).sum::<usize>() + file.data.len()
                <= MAX_ATTACHMENT,
        "Gmail supports up to 100 attachments totaling 16 MiB in Helix."
    );
    files.push(file);
    Ok(())
}

fn subject(value: &str) -> Result<String> {
    ensure!(
        value.len() <= 8192 && !value.chars().any(char::is_control),
        "Invalid Gmail subject."
    );
    Ok(value.to_string())
}

fn serialize(builder: MessageBuilder<'_>, body: String, files: Vec<Attachment>) -> Result<Vec<u8>> {
    let mut message = builder.text_body(body);
    for file in files {
        message = message.attachment(file.mime, file.filename, file.data);
    }
    Ok(message.write_to_vec()?)
}

/// Send the reviewed bytes, not whichever message might occupy the draft ID
/// later. Rebuild the envelope from the requested addresses. Only MIME headers
/// and body bytes are copied from the source.
fn reviewed_draft(
    envelope: &Envelope<'_>,
    identifier: String,
    original: &Message<'_>,
) -> Result<Vec<u8>> {
    envelope.verify(original, true)?;
    let builder = thread_headers(envelope.begin(identifier), original, false)
        .subject(subject(original.subject().unwrap_or_default())?);
    let mut body = vec![];
    for name in [
        "Content-Type",
        "Content-Transfer-Encoding",
        "Content-Disposition",
        "Content-ID",
        "Content-Description",
    ] {
        let mut fields = original.headers().all(name);
        if let Some(field) = fields.next() {
            ensure!(fields.next().is_none(), "Ambiguous draft MIME headers.");
            body.extend_from_slice(name.as_bytes());
            body.push(b':');
            let value = std::str::from_utf8(field.raw_value())?;
            for (i, line) in value.lines().enumerate() {
                ensure!(
                    (i == 0 || line.starts_with([' ', '\t'])) && !line.contains(['\r', '\0']),
                    "Invalid MIME header in draft."
                );
                body.extend_from_slice(line.as_bytes());
                body.extend_from_slice(b"\r\n");
            }
        }
    }
    body.extend_from_slice(b"\r\n");
    body.extend_from_slice(original.root_part().raw_body());
    Ok(builder
        .body(mail_builder::mime::MimePart::raw(body))
        .write_to_vec()?)
}

fn forward_text(original: &Message<'_>) -> String {
    let from = original
        .from()
        .and_then(|v| v.first())
        .and_then(|a| a.address())
        .unwrap_or_default();
    let date = original.date().map(|d| d.to_rfc3339()).unwrap_or_default();
    let subject = original.subject().unwrap_or_default();
    let mut text = format!(
        "\n\n---------- Forwarded message ----------\nFrom: {from}\nDate: {date}\nSubject: {subject}\n"
    );
    // Some senders leave the plain version blank and write only the HTML one.
    // Parts outside an alternative are in both lists.
    let blank = original
        .text_body()
        .any(|part| !part.in_html_body() && part.text().is_none_or(|text| text.trim().is_empty()));
    let parts: Vec<_> = if blank {
        original.html_body().collect()
    } else {
        original.text_body().collect()
    };
    for part in parts {
        let Some(content) = part.text() else { continue };
        text.push('\n');
        if matches!(part.kind(), mail_parser::PartKind::Html) {
            text.push_str(&html_to_text(&content));
        } else {
            text.push_str(&content);
        }
    }
    text
}

impl Api<'_> {
    async fn source(
        &self,
        selected: &str,
        version: Option<&str>,
    ) -> Result<(Message<'static>, String)> {
        let path = if version.is_some() {
            "drafts"
        } else {
            "messages"
        };
        let response = self
            .fetch(
                self.request(Method::GET, &format!("{path}/{}", id(selected)?))
                    .query(&[("format", "raw")]),
            )
            .await?;
        ensure!(
            response["id"] == selected,
            "Gmail selected a different source."
        );
        let message = if let Some(expected) = version {
            ensure!(
                response["message"]["id"] == expected,
                "Draft changed. Review the current version."
            );
            &response["message"]
        } else {
            &response
        };
        let raw = decode(required(message, "raw")?, MAX_RAW)?;
        let parsed = MessageParser::default()
            .parse_owned(raw)
            .context("The Gmail source has invalid MIME content.")?;
        Ok((parsed, id(required(message, "threadId")?)?.to_owned()))
    }

    async fn attachments(&self, args: &Value, files: &mut Vec<Attachment>) -> Result<()> {
        let Some(values) = optional(args, "attachments") else {
            return Ok(());
        };
        for value in values.as_array().context("Pass attachments as a list.")? {
            let file = if !value["message_id"].is_null() {
                ensure!(
                    value["data_base64"].is_null(),
                    "Choose one attachment source."
                );
                self.load_attachment(
                    required(value, "message_id")?,
                    required(value, "attachment_id")?,
                )
                .await?
            } else {
                let encoded = required(value, "data_base64")?;
                ensure!(
                    encoded.len() <= MAX_ATTACHMENT.div_ceil(3) * 4,
                    "Attachment exceeds the size limit."
                );
                Attachment {
                    filename: filename(required(value, "filename")?),
                    mime: mime_type(value["mime"].as_str().unwrap_or_default()),
                    data: STANDARD
                        .decode(encoded)
                        .map_err(|_| anyhow!("Invalid base64 attachment."))?,
                }
            };
            append(files, file)?;
        }
        Ok(())
    }

    pub async fn compose(
        &self,
        account: &str,
        operation_id: &str,
        action: &str,
        args: &Value,
    ) -> Result<Value> {
        let draft = matches!(action, "draft_create" | "draft_update");
        let envelope = Envelope::new(account, args, draft)?;
        if !envelope.from.email.eq_ignore_ascii_case(account) {
            let aliases = self.aliases().await?;
            ensure!(
                aliases["aliases"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|row| row["verified"] == true
                        && row["email"]
                            .as_str()
                            .is_some_and(|email| email.eq_ignore_ascii_case(envelope.from.email)))),
                "Choose a verified Gmail sender."
            );
        }
        let identifier = message_id(account, operation_id);
        let mut thread = None;
        let mut draft_id = None;
        let raw = if action == "draft_send" {
            ensure!(
                [
                    "body",
                    "subject",
                    "attachments",
                    "reply_to_id",
                    "forward_id"
                ]
                .iter()
                .all(|k| args[*k].is_null()),
                "Apply changes with draft_update, then use draft_send with the saved version."
            );
            let selected = id(required(args, "id")?)?;
            let (source, tid) = self
                .source(selected, Some(required(args, "version")?))
                .await?;
            thread = Some(tid);
            draft_id = Some(selected);
            reviewed_draft(&envelope, identifier.clone(), &source)?
        } else {
            let mut files = vec![];
            let mut body = args["body"]
                .as_str()
                .context("Provide a plain text Gmail body.")?
                .to_string();
            ensure!(
                body.len() <= MAX_ATTACHMENT,
                "Gmail body exceeds the size limit."
            );
            let mut builder = envelope.begin(identifier.clone());
            let reply = if action == "reply" {
                Some(required(args, "id")?)
            } else {
                args["reply_to_id"].as_str()
            };
            let forward = if action == "forward" {
                Some(required(args, "id")?)
            } else {
                args["forward_id"].as_str()
            };
            ensure!(
                action == "draft_create"
                    || (args["reply_to_id"].is_null() && args["forward_id"].is_null()),
                "Use reply_to_id or forward_id only when creating a draft."
            );
            ensure!(
                reply.is_none() || forward.is_none(),
                "Choose reply or forward."
            );
            if let Some(selected) = reply.or(forward) {
                let (source, tid) = self.source(selected, None).await?;
                let original_subject = subject(source.subject().unwrap_or_default())?;
                if reply.is_some() {
                    thread = Some(tid);
                    builder = thread_headers(builder, &source, true).subject(original_subject);
                } else {
                    body.push_str(&forward_text(&source));
                    retain_files(&source, &mut files)?;
                    builder = builder.subject(format!("Fwd: {original_subject}"));
                }
            } else {
                let text = subject(
                    args["subject"]
                        .as_str()
                        .context("Provide a Gmail subject.")?,
                )?;
                if action == "draft_update" {
                    let selected = id(required(args, "id")?)?;
                    let (source, tid) = self
                        .source(selected, Some(required(args, "version")?))
                        .await?;
                    for (name, present) in [
                        ("to", source.to().is_some()),
                        ("cc", source.cc().is_some()),
                        ("bcc", source.bcc().is_some()),
                    ] {
                        ensure!(
                            !present || !args[name].is_null(),
                            "Include the existing {name} recipients or an explicit empty list."
                        );
                    }
                    if args["replace_attachments"] != true {
                        retain_files(&source, &mut files)?;
                    }
                    let same = source.subject().unwrap_or_default() == text;
                    ensure!(
                        same || source.in_reply_to().is_none(),
                        "Keep the reply subject or start a new draft."
                    );
                    // A reply to a message without a usable identifier has no
                    // In-Reply-To. Only its thread and subject connect it.
                    if same {
                        builder = thread_headers(builder, &source, false);
                        thread = Some(tid);
                    }
                    draft_id = Some(selected);
                }
                builder = builder.subject(text);
            }
            self.attachments(args, &mut files).await?;
            serialize(builder, body, files)?
        };
        ensure!(
            raw.len() <= MAX_RAW,
            "Gmail message exceeds the size limit."
        );
        let parsed = MessageParser::default()
            .parse(&raw)
            .context("Could not verify outgoing message.")?;
        envelope.verify(&parsed, false)?;
        ensure!(
            parsed.attachments().count() <= MAX_FILES
                && parsed
                    .attachments()
                    .map(|part| part.decoded_len())
                    .sum::<usize>()
                    <= MAX_ATTACHMENT,
            "Gmail supports up to 100 attachments totaling 16 MiB in Helix."
        );
        let attachments = parsed.attachments().map(|part| json!({
            "filename":filename(part.attachment_name().unwrap_or_default()), "size":part.decoded_len()
        })).collect::<Vec<_>>();
        let mut result = json!({
            "operation_id": operation_id, "message_id": identifier, "account": account,
            "from": envelope.from, "to":envelope.to, "cc":envelope.cc, "bcc":envelope.bcc,
            "subject":parsed.subject().unwrap_or_default(), "attachments":attachments,
        });
        let mut message = json!({"raw":URL_SAFE_NO_PAD.encode(&raw)});
        if let Some(tid) = thread {
            message["threadId"] = json!(tid);
        }
        let request = match action {
            "draft_create" => self
                .request(Method::POST, "drafts")
                .json(&json!({"message":message})),
            "draft_update" => self
                .request(
                    Method::PUT,
                    &format!("drafts/{}", draft_id.context("Missing draft ID.")?),
                )
                .json(&json!({"id":draft_id, "message":message})),
            "draft_send" => self
                .request(Method::POST, "drafts/send")
                .json(&json!({"id":draft_id,"message":message})),
            "send" | "reply" | "forward" => {
                self.request(Method::POST, "messages/send").json(&message)
            }
            _ => bail!("Unknown Gmail compose action."),
        };
        let response = self.fetch(request).await?;
        let item = if draft {
            &response["message"]
        } else {
            &response
        };
        ensure!(
            response["id"].is_string() && item["id"].is_string(),
            "Gmail did not confirm a message ID."
        );
        result["id"] = response["id"].clone();
        if draft {
            result["version"] = item["id"].clone();
            result["state"] = json!("draft");
        } else {
            result["state"] = json!("sent");
        }
        if let Some(tid) = item["threadId"].as_str() {
            result["thread_id"] = json!(tid);
            result["url"] = json!(link(account, tid)?);
        }
        Ok(result)
    }

    /// Only a sent message with this operation's exact RFC Message-ID confirms
    /// delivery to Gmail. Search can lag, and a missing draft is not proof.
    pub async fn reconcile(&self, account: &str, args: &Value) -> Result<Value> {
        let identifier = message_id(account, required(args, "operation_id")?);
        let query = format!("in:sent rfc822msgid:<{identifier}>");
        let search = self
            .fetch(self.request(Method::GET, "messages").query(&[("q", query)]))
            .await?;
        let mut candidates = vec![];
        for item in search["messages"].as_array().into_iter().flatten().take(10) {
            let path = format!("messages/{}", id(required(item, "id")?)?);
            candidates.push(
                self.fetch(
                    self.request(Method::GET, &path)
                        .query(&[("format", "metadata"), ("metadataHeaders", "Message-ID")]),
                )
                .await?,
            );
        }
        if let Some(tid) = args["thread_id"].as_str() {
            let path = format!("threads/{}", id(tid)?);
            let thread = self
                .fetch(
                    self.request(Method::GET, &path)
                        .query(&[("format", "metadata"), ("metadataHeaders", "Message-ID")]),
                )
                .await?;
            candidates.extend(thread["messages"].as_array().into_iter().flatten().cloned());
        }
        let mut state =
            json!({"state":"outcome_unknown","message_id":identifier,"retry_allowed":false});
        for candidate in &candidates {
            if candidate["labelIds"]
                .as_array()
                .is_some_and(|labels| labels.iter().any(|l| l == "SENT"))
                && header(&candidate["payload"], "Message-ID")
                    .is_some_and(|v| v.trim() == format!("<{identifier}>"))
            {
                state["state"] = json!("sent");
                state["id"] = candidate["id"].clone();
                state["thread_id"] = candidate["threadId"].clone();
                break;
            }
        }
        if let Some(selected) = args["draft_id"].as_str() {
            let path = format!("drafts/{}", id(selected)?);
            state["draft"] = match self
                .fetch(
                    self.request(Method::GET, &path)
                        .query(&[("format", "minimal")]),
                )
                .await
            {
                Ok(v) => json!({"state":"present", "version":v["message"]["id"]}),
                Err(e)
                    if e.downcast_ref::<Rejected>()
                        .is_some_and(|r| r.status == StatusCode::NOT_FOUND) =>
                {
                    json!({"state":"absent"})
                }
                Err(e) => json!({"state":"unknown","error":e.to_string()}),
            };
        }
        Ok(state)
    }
}
