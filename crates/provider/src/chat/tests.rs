use super::events::{Terminal, consume};
use crate::{Attempts, limits::PlanLimits, tests::credentials};
use anyhow::Result;
use futures_util::stream;
use openidconnect::http;
use tokio::sync::mpsc;

const MODEL: &str = "gpt-6.3-astra";

/// Drive the same HTTP body decoder as a live request, down to split UTF-8.
async fn read(data: &[u8], width: usize, limits: &PlanLimits) -> Result<Terminal> {
    let chunks = data
        .chunks(width)
        .map(|chunk| Ok::<_, std::io::Error>(chunk.to_vec()))
        .collect::<Vec<_>>();
    let body = reqwest::Body::wrap_stream(stream::iter(chunks));
    let response = http::Response::new(body).into();
    // Even a damaged stream cannot have more events than bytes.
    let (events, _rx) = mpsc::channel(data.len().max(1));
    consume(
        response,
        &events,
        limits,
        &credentials(),
        MODEL,
        &Attempts::default(),
        0,
    )
    .await
}

#[tokio::test]
async fn an_initial_byte_order_mark_can_span_multiple_chunks() {
    let sse = "\u{feff}data: {\"type\":\"response.completed\",\"response\":{\"output\":[]}}\n\n";
    let done = read(sse.as_bytes(), 1, &PlanLimits::default())
        .await
        .unwrap();
    assert_eq!(done.event["type"], "response.completed");
}
