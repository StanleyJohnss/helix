//! Requests to a protected MCP server's metadata and its authorization server.
//! https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{
    Client, RequestBuilder, Response, Url,
    header::{ACCEPT, HeaderMap, HeaderValue, WWW_AUTHENTICATE},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

/// The Bearer part of `WWW-Authenticate`.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Challenge {
    pub metadata: Option<String>,
    pub scope: Option<String>,
    pub insufficient: bool,
}

pub fn challenge(headers: &HeaderMap) -> Option<Challenge> {
    let mut found: Option<Challenge> = None;
    for header in headers.get_all(WWW_AUTHENTICATE) {
        let Ok(header) = header.to_str() else {
            continue;
        };
        let mut bearer = false;
        for part in split(header) {
            let (name, value) = part.split_once('=').unwrap_or((part, ""));
            // "Bearer realm=x" and a lone "Bearer" start a new challenge.
            let name = match name.trim().rsplit_once(char::is_whitespace) {
                Some((scheme, name)) => {
                    bearer = scheme.trim().eq_ignore_ascii_case("bearer");
                    name
                }
                None if value.is_empty() => {
                    bearer = name.trim().eq_ignore_ascii_case("bearer");
                    ""
                }
                None => name.trim(),
            };
            if !bearer {
                continue;
            }
            let challenge = found.get_or_insert_default();
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .map_or_else(|| value.to_owned(), |v| v.replace('\\', ""));
            match name.to_ascii_lowercase().as_str() {
                "resource_metadata" => challenge.metadata = Some(value),
                "scope" => challenge.scope = Some(value).filter(|s| !s.trim().is_empty()),
                "error" => challenge.insufficient = value == "insufficient_scope",
                _ => (),
            }
        }
    }
    found
}

// Split at commas outside quoted strings.
fn split(header: &str) -> Vec<&str> {
    let (mut parts, mut start) = (vec![], 0);
    let (mut quoted, mut escaped) = (false, false);
    for (index, c) in header.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ',' if !quoted => {
                parts.push(header[start..index].trim());
                start = index + 1;
            }
            _ => (),
        }
    }
    parts.push(header[start..].trim());
    parts.retain(|part| !part.is_empty());
    parts
}

fn loopback(url: &Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

/// Credentials travel over HTTPS. Plain HTTP is for an MCP server on this Mac,
/// and only such a server may point at another address on this Mac.
pub fn secure(address: &str, server: &Url) -> Result<Url> {
    let url =
        Url::parse(address).map_err(|_| anyhow!("Sign-in details hold an invalid address."))?;
    ensure!(
        url.scheme() == "https" && (!loopback(&url) || loopback(server))
            || url.scheme() == "http" && loopback(&url) && loopback(server),
        "Sign-in needs HTTPS. {} is not a secure address.",
        url.origin().ascii_serialization()
    );
    ensure!(
        url.username().is_empty() && url.password().is_none() && url.fragment().is_none(),
        "Sign-in details hold an invalid address."
    );
    Ok(url)
}

fn client(url: &Url) -> Result<Client> {
    let builder = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30));
    Ok(crate::http::route(builder, url).build()?)
}

async fn send(request: RequestBuilder, url: &Url) -> Result<Response> {
    request
        .header(ACCEPT, HeaderValue::from_static("application/json"))
        .send()
        .await
        .map_err(|_| anyhow!("Could not reach {}.", url.origin().ascii_serialization()))
}

async fn body(mut response: Response) -> Option<Value> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > 1024 * 1024 {
            return None;
        }
    }
    serde_json::from_slice(&bytes).ok()
}

async fn document<T: DeserializeOwned>(url: &Url) -> Result<Option<T>> {
    let request = client(url)?
        .get(url.clone())
        .header("mcp-protocol-version", crate::wire::MODERN);
    let response = send(request, url).await?;
    if !response.status().is_success() {
        return Ok(None);
    }
    Ok(body(response)
        .await
        .and_then(|value| serde_json::from_value(value).ok()))
}

#[derive(Deserialize)]
pub struct Resource {
    pub resource: String,
    #[serde(default)]
    pub authorization_servers: Vec<String>,
    #[serde(default)]
    pub scopes_supported: Vec<String>,
}

fn well_known(base: &Url, name: &str, path: &str) -> Url {
    let mut url = base.clone();
    url.set_query(None);
    url.set_path(&format!("/.well-known/{name}{path}"));
    url
}

/// Protected resource metadata, RFC 9728.
pub async fn resource(server: &Url, advertised: Option<&str>) -> Result<Option<Resource>> {
    let mut places = vec![];
    if let Some(address) = advertised {
        places.push(secure(address, server)?);
    }
    let path = server.path().trim_end_matches('/');
    if !path.is_empty() {
        places.push(well_known(server, "oauth-protected-resource", path));
    }
    places.push(well_known(server, "oauth-protected-resource", ""));
    for place in places {
        if let Some(found) = document::<Resource>(&place).await? {
            ensure!(
                covers(&found.resource, server),
                "The server’s sign-in details are for a different address."
            );
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// Many servers register their origin or a parent path as the resource.
/// A token for any other address must never be requested on their word.
fn covers(resource: &str, server: &Url) -> bool {
    let Ok(resource) = Url::parse(resource) else {
        return false;
    };
    let folder = |url: &Url| format!("{}/", url.path().trim_end_matches('/'));
    resource.origin() == server.origin()
        && folder(server).starts_with(&folder(&resource))
        && resource.fragment().is_none()
        && (resource.query().is_none() || resource.query() == server.query())
}

/// The canonical address of a server without resource metadata.
pub fn canonical(server: &Url) -> String {
    let mut server = server.clone();
    server.set_fragment(None);
    let text = server.to_string();
    match server.path() {
        "/" if server.query().is_none() => text.trim_end_matches('/').to_owned(),
        _ => text,
    }
}

#[derive(Deserialize)]
pub struct Issuer {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_endpoint: Option<String>,
    pub revocation_endpoint: Option<String>,
    #[serde(default)]
    code_challenge_methods_supported: Vec<String>,
    #[serde(default)]
    pub token_endpoint_auth_methods_supported: Vec<String>,
    #[serde(default)]
    pub scopes_supported: Vec<String>,
    #[serde(default)]
    pub authorization_response_iss_parameter_supported: bool,
}

/// Authorization server metadata, RFC 8414 or OpenID Connect Discovery.
pub async fn issuer(address: &str, server: &Url) -> Result<Option<Issuer>> {
    let base = secure(address, server)?;
    let path = base.path().trim_end_matches('/');
    let mut places = vec![
        well_known(&base, "oauth-authorization-server", path),
        well_known(&base, "openid-configuration", path),
    ];
    if !path.is_empty() {
        let mut appended = base.clone();
        appended.set_path(&format!("{path}/.well-known/openid-configuration"));
        places.push(appended);
    }
    let mut foreign = false;
    for place in places {
        let Some(found) = document::<Issuer>(&place).await? else {
            continue;
        };
        if found.issuer != address {
            foreign = true;
            continue;
        }
        for endpoint in [&found.authorization_endpoint, &found.token_endpoint]
            .into_iter()
            .chain(&found.registration_endpoint)
            .chain(&found.revocation_endpoint)
        {
            secure(endpoint, server)?;
        }
        ensure!(
            found
                .code_challenge_methods_supported
                .iter()
                .any(|method| method == "S256"),
            "The authorization server does not support PKCE with S256, which MCP sign-in requires."
        );
        return Ok(Some(found));
    }
    ensure!(
        !foreign,
        "The authorization server’s details name a different issuer."
    );
    Ok(None)
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Method {
    None,
    ClientSecretBasic,
    ClientSecretPost,
}

/// How Helix is known to one authorization server.
#[derive(Clone, Serialize, Deserialize)]
pub struct Registration {
    pub id: String,
    secret: Option<String>,
    method: Method,
}

impl Registration {
    fn new(id: String, secret: Option<String>, named: Option<&str>, issuer: &Issuer) -> Self {
        // Some servers return a secret to a client that must not send one.
        let secret = secret.filter(|secret| !secret.is_empty() && named != Some("none"));
        let offered = &issuer.token_endpoint_auth_methods_supported;
        let post = named.map_or_else(
            || {
                offered.iter().any(|m| m == "client_secret_post")
                    && !offered.iter().any(|m| m == "client_secret_basic")
            },
            |named| named == "client_secret_post",
        );
        let method = match (&secret, post) {
            (None, _) => Method::None,
            (Some(_), true) => Method::ClientSecretPost,
            (Some(_), false) => Method::ClientSecretBasic,
        };
        Self { id, secret, method }
    }

    pub fn configured(id: String, secret: Option<String>, issuer: &Issuer) -> Self {
        Self::new(id, secret, None, issuer)
    }

    /// Dynamic client registration, RFC 7591.
    pub async fn request(issuer: &Issuer, redirect: &str, scope: Option<&str>) -> Result<Self> {
        let endpoint = issuer.registration_endpoint.as_deref().context(
            "This server does not register apps by itself. Create a client there and set oauth.client_id for the server in mcp.json.",
        )?;
        let url = Url::parse(endpoint)?;
        let offered = &issuer.token_endpoint_auth_methods_supported;
        let method = ["none", "client_secret_basic", "client_secret_post"]
            .into_iter()
            .find(|method| offered.iter().any(|m| m == method))
            .unwrap_or("none");
        let mut request = json!({
            "client_name":"Helix", "application_type":"native", "redirect_uris":[redirect],
            "grant_types":["authorization_code","refresh_token"], "response_types":["code"],
            "token_endpoint_auth_method":method
        });
        if let Some(scope) = scope {
            request["scope"] = json!(scope);
        }
        let response = send(client(&url)?.post(url.clone()).json(&request), &url).await?;
        let status = response.status();
        let reply = body(response).await.unwrap_or_default();
        ensure!(
            status.is_success(),
            "The authorization server refused to register Helix ({status}, {}).",
            known_error(reply["error"].as_str().unwrap_or_default())
        );
        let id = reply["client_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .context("The authorization server returned no client ID.")?;
        Ok(Self::new(
            id.to_owned(),
            reply["client_secret"].as_str().map(str::to_owned),
            reply["token_endpoint_auth_method"].as_str(),
            issuer,
        ))
    }

    fn post(&self, url: &Url, fields: &[(&str, &str)]) -> Result<RequestBuilder> {
        let request = client(url)?.post(url.clone());
        let mut fields = fields.to_vec();
        let secret = self.secret.as_deref().unwrap_or_default();
        if self.method == Method::ClientSecretBasic {
            // RFC 6749 encodes both halves before joining them.
            let encode = |value: &str| -> String {
                let pair = reqwest::Url::parse_with_params("http://x/", [("", value)])
                    .map(|url| url.query().unwrap_or_default().to_owned());
                pair.unwrap_or_default().trim_start_matches('=').to_owned()
            };
            let pair = STANDARD.encode(format!("{}:{}", encode(&self.id), encode(secret)));
            let mut value = HeaderValue::from_str(&format!("Basic {pair}"))?;
            value.set_sensitive(true);
            return Ok(request
                .header(reqwest::header::AUTHORIZATION, value)
                .form(&fields));
        }
        fields.push(("client_id", &self.id));
        if self.method == Method::ClientSecretPost {
            fields.push(("client_secret", secret));
        }
        Ok(request.form(&fields))
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
    pub expires: Option<u64>,
    /// When to renew: a minute before expiry, or halfway through a short life.
    pub renew: Option<u64>,
}

pub enum Failure {
    /// The authorization server no longer accepts this grant or client.
    Rejected(String),
    /// A definite answer that does not end the grant. The same request would
    /// be refused again.
    Refused(anyhow::Error),
    /// Unreachable, overloaded or unclear. The grant may still be good.
    Other(anyhow::Error),
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        Self::Other(error)
    }
}

impl From<Failure> for anyhow::Error {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Rejected(code) => {
                anyhow!("The authorization server refused sign-in ({code}).")
            }
            Failure::Refused(error) | Failure::Other(error) => error,
        }
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub async fn tokens(
    endpoint: &str,
    registration: &Registration,
    fields: &[(&str, &str)],
) -> Result<Tokens, Failure> {
    let url = Url::parse(endpoint).map_err(anyhow::Error::from)?;
    let response = send(registration.post(&url, fields)?, &url).await?;
    let status = response.status();
    let reply = body(response).await.unwrap_or_default();
    // Some servers report an error with status 200.
    if !status.is_success() || reply.get("error").is_some() {
        let code = known_error(reply["error"].as_str().unwrap_or_default());
        if matches!(
            code,
            "invalid_grant" | "invalid_client" | "unauthorized_client" | "bad_refresh_token"
        ) || status == reqwest::StatusCode::UNAUTHORIZED
        {
            return Err(Failure::Rejected(code.to_owned()));
        }
        let error = anyhow!("The authorization server returned {status} ({code}).");
        let later = status.is_server_error()
            || matches!(status.as_u16(), 408 | 425 | 429)
            || matches!(code, "server_error" | "temporarily_unavailable");
        return Err(if later {
            Failure::Other(error)
        } else {
            Failure::Refused(error)
        });
    }
    #[derive(Deserialize)]
    struct Reply {
        access_token: String,
        token_type: String,
        refresh_token: Option<String>,
        expires_in: Option<Value>,
    }
    let reply: Reply = serde_json::from_value(reply)
        .map_err(|_| anyhow!("The authorization server returned incomplete credentials."))?;
    if !reply.token_type.eq_ignore_ascii_case("bearer")
        || reply.access_token.is_empty()
        || bearer(&reply.access_token).is_err()
    {
        return Err(anyhow!("The authorization server did not return a bearer token.").into());
    }
    let lifetime = reply
        .expires_in
        .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()));
    Ok(Tokens {
        access: reply.access_token,
        refresh: reply.refresh_token.filter(|token| !token.is_empty()),
        expires: lifetime.map(|seconds| now().saturating_add(seconds)),
        renew: lifetime.map(|seconds| now().saturating_add(seconds - (seconds / 2).min(60))),
    })
}

/// Token revocation, RFC 7009. A server also ends the grant's access tokens.
pub async fn revoke(endpoint: &str, registration: &Registration, tokens: &Tokens) -> Result<()> {
    let url = Url::parse(endpoint)?;
    let (token, kind) = match &tokens.refresh {
        Some(token) => (token, "refresh_token"),
        None => (&tokens.access, "access_token"),
    };
    let request = registration
        .post(&url, &[("token", token), ("token_type_hint", kind)])?
        .timeout(Duration::from_secs(10));
    if !send(request, &url).await?.status().is_success() {
        bail!("The authorization server did not confirm sign-out.");
    }
    Ok(())
}

pub fn bearer(token: &str) -> Result<HeaderValue> {
    let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|_| anyhow!("Invalid access token."))?;
    value.set_sensitive(true);
    Ok(value)
}

/// Server text can repeat a credential. Show only codes defined by OAuth.
pub fn known_error(code: &str) -> &'static str {
    [
        "invalid_request",
        "invalid_client",
        "invalid_grant",
        "bad_refresh_token",
        "unauthorized_client",
        "unsupported_grant_type",
        "unsupported_response_type",
        "invalid_scope",
        "invalid_target",
        "access_denied",
        "server_error",
        "temporarily_unavailable",
        "invalid_redirect_uri",
        "invalid_client_metadata",
        "invalid_software_statement",
        "unapproved_software_statement",
        "login_required",
        "consent_required",
        "interaction_required",
    ]
    .into_iter()
    .find(|known| *known == code)
    .unwrap_or("no known error code")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(values: &[&'static str]) -> Option<Challenge> {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(WWW_AUTHENTICATE, HeaderValue::from_static(value));
        }
        challenge(&headers)
    }

    #[test]
    fn only_a_bearer_challenge_asks_for_sign_in() {
        assert_eq!(parse(&[]), None);
        assert_eq!(parse(&[r#"Basic realm="Bearer, scope=x""#]), None);
        assert_eq!(parse(&["Bearer"]), Some(Challenge::default()));
        let full = Challenge {
            metadata: Some("https://a.example/meta?x=1,2".into()),
            scope: Some("files:read files:write".into()),
            insufficient: true,
        };
        let text = r#"bearer error="insufficient_scope", resource_metadata="https://a.example/meta?x=1,2", scope="files:read files:write""#;
        assert_eq!(parse(&[text]), Some(full.clone()));
        assert_eq!(parse(&[r#"Basic realm="x""#, text]), Some(full.clone()));
        assert_eq!(
            parse(&[
                r#"Bearer realm="a", error=insufficient_scope, scope="files:read files:write", resource_metadata="https://a.example/meta?x=1,2", Basic realm="b", scope="other""#
            ]),
            Some(full)
        );
    }

    #[test]
    fn a_client_named_public_sends_no_secret() -> Result<()> {
        let issuer: Issuer = serde_json::from_value(json!({
            "issuer":"https://a.example", "authorization_endpoint":"https://a.example/a",
            "token_endpoint":"https://a.example/t"
        }))?;
        for (named, method) in [
            (Some("none"), Method::None),
            (Some("client_secret_post"), Method::ClientSecretPost),
            (None, Method::ClientSecretBasic),
        ] {
            let client = Registration::new("id".into(), Some("s".into()), named, &issuer);
            assert!(client.method == method, "{named:?}");
        }
        Ok(())
    }

    #[test]
    fn a_resource_must_cover_the_server_address() -> Result<()> {
        let server = Url::parse("https://mcp.example/team/mcp")?;
        for good in [
            "https://mcp.example/team/mcp",
            "https://MCP.example/team/",
            "https://mcp.example",
        ] {
            assert!(covers(good, &server), "{good}");
        }
        for bad in [
            "https://mcp.example/team/mcp/admin",
            "https://mcp.example/tea",
            "https://other.example/team/mcp",
            "http://mcp.example/team/mcp",
            "https://mcp.example:8443/team/mcp",
            "https://mcp.example/#x",
            "mcp.example",
        ] {
            assert!(!covers(bad, &server), "{bad}");
        }
        assert_eq!(
            canonical(&Url::parse("https://mcp.example")?),
            "https://mcp.example"
        );
        Ok(())
    }

    #[test]
    fn credentials_never_travel_in_the_clear_or_into_this_mac() -> Result<()> {
        let remote = Url::parse("https://mcp.example/mcp")?;
        let local = Url::parse("http://127.0.0.1:9000/mcp")?;
        assert!(secure("https://login.example/token", &remote).is_ok());
        assert!(secure("http://localhost:9001/token", &local).is_ok());
        for address in [
            "http://login.example/token",
            "http://127.0.0.1:631/",
            "https://localhost/",
            "file:///etc/hosts",
            "https://user:pass@login.example/",
        ] {
            assert!(secure(address, &remote).is_err(), "{address}");
        }
        assert!(secure("http://login.example/token", &local).is_err());
        Ok(())
    }
}
