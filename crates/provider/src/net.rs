//! Fixed HTTPS origins. No provider endpoint or credential comes from a
//! project, model request, environment variable or command-line argument.
use anyhow::{Context, Result, anyhow, ensure};
use reqwest::{Client, Response, Url, redirect::Policy};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::time::Duration;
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
            .map_err(|_| anyhow!("OpenAI sign-in discovery is unavailable."))?;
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

pub(crate) async fn decode<T: DeserializeOwned>(mut response: Response) -> Result<T> {
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow!("OpenAI connection interrupted."))?
    {
        ensure!(
            bytes.len() + chunk.len() <= 8 * 1024 * 1024,
            "OpenAI metadata response is too large."
        );
        bytes.extend_from_slice(&chunk);
    }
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
