//! Fixed HTTPS origins. No provider endpoint or credential comes from a
//! project, model request, environment variable or command-line argument.
use anyhow::{Context, Result, anyhow, ensure};
use reqwest::{Client, Response, Url, redirect::Policy};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{error::Error, time::Duration};
use zeroize::Zeroizing;

pub(crate) const ISSUER: &str = "https://auth.openai.com";
pub(crate) const RESOURCE: &str = "https://api.openai.com/v1";
pub(crate) const SHORT: Duration = Duration::from_secs(25);

pub(crate) struct Http {
    pub client: Client,
    pub issuer: String,
    pub resource: String,
}

impl Http {
    pub fn production() -> Result<Self> {
        Ok(Self {
            client: Client::builder()
                .user_agent(concat!("Helix/", env!("CARGO_PKG_VERSION")))
                .https_only(true)
                .redirect(Policy::none())
                .retry(reqwest::retry::never())
                .connect_timeout(Duration::from_secs(15))
                .read_timeout(Duration::from_secs(15 * 60))
                .build()?,
            issuer: ISSUER.into(),
            resource: RESOURCE.into(),
        })
    }

    /// Discovery cannot redirect a refresh token or a key lookup off origin.
    pub async fn endpoint(&self, name: &str) -> Result<Url> {
        let response = self
            .client
            .get(format!("{}/.well-known/openid-configuration", self.issuer))
            .timeout(SHORT)
            .send()
            .await
            .map_err(|e| network_error("OpenAI sign-in discovery is unavailable.", e))?;
        ensure!(
            response.status().is_success(),
            "OpenAI sign-in discovery failed."
        );
        let config: Value = decode(response).await?;
        let issuer = Url::parse(&self.issuer)?;
        ensure!(config["issuer"] == self.issuer, "Unexpected OpenAI issuer.");
        let url = Url::parse(
            config[name]
                .as_str()
                .context("Missing OpenAI discovery endpoint.")?,
        )?;
        ensure!(
            url.origin() == issuer.origin()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "Unexpected OpenAI discovery endpoint."
        );
        Ok(url)
    }
}

/// Strip reflected credentials and links from transport diagnostics only.
/// Preserve the provider's wording and whitespace around the removed fields.
pub(crate) fn diagnostic(message: &str, secrets: &[&str]) -> String {
    let mut result = String::new();
    let mut skip_credential = false;
    for part in message.split_inclusive(char::is_whitespace) {
        let word = part.trim_end();
        if skip_credential && word.is_empty() {
            continue;
        }
        let lower = word.to_ascii_lowercase();
        if lower.contains("authorization:") || lower == "bearer" {
            skip_credential = true;
            continue;
        }
        if std::mem::take(&mut skip_credential)
            || lower.contains("://")
            || secrets.iter().any(|s| !s.is_empty() && word.contains(s))
        {
            continue;
        }
        result.push_str(part);
    }
    result.trim().to_owned()
}

/// Include the complete transport cause (e.g. the underlying OS or TLS
/// error). URL parameters and request bodies have no place in diagnostics.
pub(crate) fn network_error(context: &str, error: reqwest::Error) -> anyhow::Error {
    let error = error.without_url();
    let mut current: Option<&dyn Error> = Some(&error);
    let mut causes = Vec::new();
    while let Some(cause) = current {
        let text = diagnostic(&cause.to_string(), &[]);
        if !text.is_empty() && causes.last() != Some(&text) {
            causes.push(text);
        }
        current = cause.source();
    }
    anyhow!("{context} {}", causes.join(" — "))
}

pub(crate) async fn body_bytes(mut response: Response) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| network_error("OpenAI connection interrupted.", e))?
    {
        ensure!(
            bytes.len() + chunk.len() <= 8 * 1024 * 1024,
            "OpenAI metadata response is too large."
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(crate) async fn decode<T: DeserializeOwned>(response: Response) -> Result<T> {
    let bytes = body_bytes(response).await?;
    serde_json::from_slice(&bytes).map_err(|_| anyhow!("Unexpected OpenAI response format."))
}

pub(crate) async fn backoff(n: u32) {
    tokio::time::sleep(Duration::from_secs(1 << n.min(3))).await;
}

pub(crate) fn identifier(s: Option<&str>) -> Option<&str> {
    s.filter(|v| {
        !v.is_empty()
            && v.len() <= 128
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-[]".contains(&b))
    })
}
