use super::events::{Terminal, consume};
use crate::{Attempts, fuzz::Rng, limits::PlanLimits, tests::credentials};
use anyhow::Result;
use chrono::Utc;
use futures_util::stream;
use openidconnect::http;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::json;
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

fn check_limits(limits: &PlanLimits, rng: &mut Rng) {
    const VALUES: &[&str] = &[
        "0",
        "1",
        "44.5",
        "100",
        "101",
        "-1",
        "300",
        "10080",
        "NaN",
        "1e308",
        "9223372036854775807",
    ];
    let mut headers = HeaderMap::new();
    let mut window = json!({});
    let id = ["codex", "astra", "other"][rng.below(3)];
    for field in ["used-percent", "window-minutes", "reset-after-seconds"] {
        let value = VALUES[rng.below(VALUES.len())];
        let key = HeaderName::try_from(format!("x-{id}-primary-{field}")).unwrap();
        if let Ok(header) = HeaderValue::from_bytes(&rng.mutate(value.as_bytes())) {
            headers.insert(key.clone(), header);
            if rng.below(8) == 0 {
                headers.append(key, HeaderValue::from_static("5"));
            }
        }
        window[field.replace('-', "_")] =
            serde_json::from_str(value).unwrap_or_else(|_| json!(value));
    }
    limits.headers(&headers, Some(MODEL));
    limits.event(
        &json!({"type":"rate_limits","rate_limits":{"secondary":window}}),
        MODEL,
    );
    let now = Utc::now().timestamp();
    let report = limits.snapshot("fixture", now);
    if let Some(windows) = report["windows"].as_array() {
        assert!(windows.len() <= 2);
        for window in windows {
            let used = window["used"].as_f64().unwrap();
            assert!((0.0..=100.0).contains(&used));
            assert_eq!(window["remaining"], 100.0 - used);
            if let Some(reset) = window["resets_at"].as_i64() {
                assert!(reset > now);
            }
        }
    }
}

#[test]
#[ignore]
fn fuzz_sse_and_plan_limits() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    crate::fuzz::run(|seed, rng| {
        let limits = PlanLimits::default();
        let newline = ["\n", "\r\n"][rng.below(2)];
        let bom = ["", "\u{feff}"][rng.below(2)];
        let used = rng.below(101);
        let meter = json!({"type":"codex.rate_limits","rate_limits":{
            "primary":{"used_percent":used,"window_minutes":300}
        }});
        let item = |i| json!({"type":"message","text":format!("λ🧭 {seed}/{i}")});
        let finished =
            |i| json!({"type":"response.output_item.done","output_index":i,"item":item(i)});
        let terminal = json!({"type":"response.completed","response":{"output":[],"usage":{
            "input_tokens":seed,"output_tokens":2
        }}});
        // The provider can send completed items out of order and omit them in the final array.
        let stream = format!(
            "{bom}data: {meter}\n\n: ping\n\ndata: {}\n\ndata: {}\n\ndata: {terminal}\n\n",
            finished(1),
            finished(0)
        )
        .replace('\n', newline);
        let width = 1 + rng.below(96);
        let done = runtime
            .block_on(read(stream.as_bytes(), width, &limits))
            .unwrap();
        assert_eq!(done.event["response"]["output"], json!([item(0), item(1)]));
        assert_eq!(done.usage["input_tokens"], seed);
        let report = limits.snapshot("fixture", Utc::now().timestamp());
        assert_eq!(report["windows"][0]["used"], used as f64);

        let bytes = rng.mutate(stream.as_bytes());
        if let Ok(done) = runtime.block_on(read(&bytes, 1 + rng.below(32), &limits)) {
            assert_eq!(
                done.failure.is_none(),
                done.event["type"] == "response.completed"
            );
            assert_eq!(done.usage, done.event["response"]["usage"]);
        }
        check_limits(&limits, rng);
    });
}
