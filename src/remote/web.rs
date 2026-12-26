//! A small, same-origin HTTP surface. No proxy headers, cross-origin replies,
//! files on disk, access logs or routes to the raw service socket.
use super::*;
use futures_util::stream;
use http_body_util::{BodyExt, Full, Limited, StreamBody, combinators::UnsyncBoxBody};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Frame, Incoming},
    header::{self, HeaderMap, HeaderValue},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{
    convert::Infallible,
    sync::{LazyLock, Weak},
};
use tokio::io::{AsyncRead, AsyncWrite};

const HTML: &str = include_str!("app.html");
const MANIFEST: &str = r##"{"name":"Helix Remote","short_name":"Helix","id":"/","start_url":"/","scope":"/","display":"standalone","background_color":"#f8f9fb","theme_color":"#1c427c","icons":[{"src":"/coil.svg","sizes":"any","type":"image/svg+xml"}]}"##;
const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#1c427c"/><path d="M12 17C12 7 52 9 52 19S12 25 12 34S52 36 52 45S20 56 13 51" stroke="#fff" stroke-width="7.5" stroke-linecap="round" fill="none"/></svg>"##;

static CSP: LazyLock<HeaderValue> = LazyLock::new(|| {
    let script = HTML
        .split_once("<script>")
        .and_then(|(_, rest)| rest.split_once("</script>"))
        .map_or("", |(js, _)| js);
    let hash = STANDARD.encode(Sha256::digest(script));
    HeaderValue::from_str(&format!(
        "default-src 'none'; script-src 'sha256-{hash}'; style-src 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; manifest-src 'self'; frame-ancestors 'none'; form-action 'none'; base-uri 'none'"
    )).expect("Base64 script digest")
});

type Body = UnsyncBoxBody<Bytes, Infallible>;
type Reply = Response<Body>;

pub(super) async fn serve(
    app: Weak<Service>,
    connection: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
    origin: String,
) {
    let service = service_fn(move |request| {
        let app = app.clone();
        let origin = origin.clone();
        async move {
            let mut reply = route(app, &origin, request).await;
            let headers = reply.headers_mut();
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            headers.insert(
                header::REFERRER_POLICY,
                HeaderValue::from_static("same-origin"),
            );
            headers.insert(
                "x-content-type-options",
                HeaderValue::from_static("nosniff"),
            );
            headers.insert(
                "cross-origin-resource-policy",
                HeaderValue::from_static("same-origin"),
            );
            headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
            headers.insert(header::CONTENT_SECURITY_POLICY, CSP.clone());
            Ok::<_, Infallible>(reply)
        }
    });
    let _ = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(10))
        .serve_connection(TokioIo::new(connection), service)
        .await;
}

fn reply(status: StatusCode, mime: &'static str, body: impl Into<Bytes>) -> Reply {
    let mut response = Response::new(Full::new(body.into()).boxed_unsync());
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    response
}

fn json(status: StatusCode, value: Value) -> Reply {
    reply(status, "application/json; charset=utf-8", value.to_string())
}

fn error(status: StatusCode, message: &str) -> Reply {
    json(status, json!({"error":message}))
}

fn header<'a>(headers: &'a HeaderMap, key: &'static str) -> Option<&'a str> {
    let mut values = headers.get_all(key).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn cookie_name(origin: &str) -> &'static str {
    if origin.starts_with("https://") {
        "__Host-HelixRemote"
    } else {
        "HelixRemote"
    }
}

fn session<'a>(headers: &'a HeaderMap, origin: &str) -> Option<&'a str> {
    let mut cookies = header(headers, "cookie")?
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .filter_map(|(k, v)| (k == cookie_name(origin)).then_some(v));
    let cookie = cookies.next()?;
    (cookie.len() == 43 && cookies.next().is_none()).then_some(cookie)
}

async fn body(request: Incoming, max: usize) -> Result<Value> {
    let bytes = tokio::time::timeout(
        Duration::from_secs(10),
        Limited::new(request, max).collect(),
    )
    .await?
    .map_err(|_| anyhow::anyhow!("Invalid request body"))?
    .to_bytes();
    Ok(serde_json::from_slice(&bytes)?)
}

async fn route(app: Weak<Service>, origin: &str, request: Request<Incoming>) -> Reply {
    let (parts, incoming) = request.into_parts();
    let headers = &parts.headers;
    let path = parts.uri.path();
    let host = origin.split_once("://").map(|(_, host)| host);
    if header(headers, "host") != host || parts.uri.authority().is_some() {
        return error(StatusCode::FORBIDDEN, "Use the address in Helix Settings.");
    }
    if parts.method == Method::GET {
        match path {
            "/" => return reply(StatusCode::OK, "text/html; charset=utf-8", HTML),
            "/coil.svg" => return reply(StatusCode::OK, "image/svg+xml", ICON),
            "/manifest.webmanifest" => {
                return reply(StatusCode::OK, "application/manifest+json", MANIFEST);
            }
            _ => {}
        }
    }
    let post = parts.method == Method::POST;
    if (post || headers.contains_key("origin")) && header(headers, "origin") != Some(origin)
        || headers.contains_key("sec-fetch-site")
            && header(headers, "sec-fetch-site") != Some("same-origin")
    {
        return error(StatusCode::FORBIDDEN, "Open Helix Remote directly.");
    }
    if post
        && !header(headers, "content-type").is_some_and(|s| {
            s.split(';')
                .next()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"))
        })
    {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Send a JSON request.");
    }
    let Some(app) = app.upgrade() else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "Helix is restarting.");
    };
    if !app.updates.wait_for_window(&app.shutdown).await {
        return error(StatusCode::SERVICE_UNAVAILABLE, "Helix is restarting.");
    }
    if post && path == "/api/pair" {
        let Ok(pair) = body(incoming, 4096).await else {
            return error(StatusCode::BAD_REQUEST, "Enter a code and a device name.");
        };
        let exchange =
            app.remote
                .0
                .lock()
                .await
                .exchange(&app, origin, s(&pair["token"]), s(&pair["name"]));
        return match exchange {
            Ok(secret) => {
                let mut response = json(StatusCode::OK, json!({}));
                let name = cookie_name(origin);
                let scope = if origin.starts_with("https://") {
                    "Path=/; Secure"
                } else {
                    "Path=/api/"
                };
                let cookie = format!(
                    "{name}={secret}; {scope}; Max-Age={DEVICE_LIFETIME}; HttpOnly; SameSite=Strict"
                );
                if let Ok(value) = HeaderValue::from_str(&cookie) {
                    response.headers_mut().insert(header::SET_COOKIE, value);
                }
                response
            }
            Err(e) => error(StatusCode::UNAUTHORIZED, &e.to_string()),
        };
    }
    let unauthorized = || error(StatusCode::UNAUTHORIZED, "Pair this device with your Mac.");
    let Some(cookie) = session(headers, origin) else {
        return unauthorized();
    };
    let expires = app.remote.0.lock().await.expires(origin, cookie);
    let Some(expires) = expires else {
        return unauthorized();
    };
    let result = match (parts.method, path) {
        (Method::GET, "/api/events") => return events(app, expires),
        (Method::GET, "/api/snapshot" | "/api/history" | "/api/changes") => {
            api::read(&app, path, parts.uri.query().unwrap_or("")).await
        }
        (Method::POST, "/api/action") => {
            // Use the local socket's request limit. Recheck the cookie after
            // waiting for a body so a slow client cannot outlive revocation.
            let Ok(request) = body(incoming, 16 * 1024 * 1024).await else {
                return error(StatusCode::BAD_REQUEST, "Invalid message.");
            };
            if app.remote.0.lock().await.expires(origin, cookie).is_none() {
                return unauthorized();
            }
            api::action(&app, request).await
        }
        _ => return error(StatusCode::NOT_FOUND, "Unknown request."),
    };
    match result {
        Ok(data) => json(StatusCode::OK, data),
        Err(e) => error(StatusCode::BAD_REQUEST, &clip(&e.to_string(), 2048)),
    }
}

/// Stream a cursor, never an unbounded transcript. A reconnect sees the
/// current cursor immediately. The browser reuses windowed event deltas.
fn events(app: App, expires: i64) -> Reply {
    let stream = stream::unfold((app, None), move |(app, previous)| async move {
        if let Some(cursor) = previous {
            // A streaming response can change many times per frame.
            tokio::time::sleep(Duration::from_millis(125)).await;
            let wait = commands::dispatch(
                &app,
                "snapshot.wait",
                json!({"cursor":cursor}),
                "remote-stream",
            );
            tokio::time::timeout(
                Duration::from_secs(expires.saturating_sub(now()).max(0) as u64),
                wait,
            )
            .await
            .ok()?
            .ok()?;
        }
        if expires <= now() || app.shutdown.is_cancelled() {
            return None;
        }
        if previous == Some(app.cursor.load(Ordering::Acquire)) {
            // The native window may be closed. An expiring approval still
            // needs to wake the task and disappear from the phone.
            approvals::sweep(&app).ok()?;
        }
        let cursor = app.cursor.load(Ordering::Acquire);
        let data = if Some(cursor) == previous {
            ": keep-alive\n\n".to_string()
        } else {
            format!("data: {{\"cursor\":{cursor}}}\n\n")
        };
        Some((
            Ok::<_, Infallible>(Frame::data(Bytes::from(data))),
            (app, Some(cursor)),
        ))
    });
    let mut response = Response::new(StreamBody::new(stream).boxed_unsync());
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    response
}
