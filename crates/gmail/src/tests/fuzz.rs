//! Seeded fuzzing of what arrives from Gmail: message JSON, raw MIME and batch
//! replies. A panic prints its seed; `scripts/fuzz.sh` explains how to replay it.
use super::*;
use std::{
    os::unix::fs::FileExt,
    sync::atomic::{AtomicU64, Ordering::SeqCst},
};

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n.max(1) as u64) as usize
    }
    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len())]
    }
}

const HEADERS: &[&str] = &[
    "From: owner@example.invalid",
    "To: recipient@example.invalid",
    "To: group: a@example.invalid, \"b\\\" <c@d>;",
    "Cc: =?utf-8?b?5ryi?= <a@b",
    "Subject: =?utf-8?q?=C3=A9_report?=",
    "Subject: =?x-unknown?b?////?= =?utf-16?b?AA?=",
    "Subject: =?utf-7?q?+2AA-?=",
    "Date: Mon, 99 Foo 99999999999 99:99:99 +9999",
    "Date: 1 Jan 0000 00:00:00 -0000",
    "Message-ID: <a@b>",
    "Message-ID: <>",
    "In-Reply-To: <a@b> <c",
    "References: <a@b>\r\n <c@d>\r\n\t<e@f>",
    "Content-Type: multipart/mixed; boundary=B",
    "Content-Type: multipart/mixed; boundary=\"\"",
    "Content-Type: multipart/alternative; boundary=C",
    "Content-Type: multipart/digest; boundary=B",
    "Content-Type: message/rfc822",
    "Content-Type: message/global",
    "Content-Type: text/plain; charset=utf-16",
    "Content-Type: text/plain; charset=utf-7",
    "Content-Type: text/html; charset=gb18030",
    "Content-Type: text/plain; charset=iso-2022-jp",
    "Content-Type: application/pdf; name*0*=utf-8''%C3; name*1=b",
    "Content-Type: a/b; name*999999999999=x; name*0=y",
    "Content-Type: ;;;=\"",
    "Content-Transfer-Encoding: base64",
    "Content-Transfer-Encoding: quoted-printable",
    "Content-Transfer-Encoding: x-uuencode",
    "Content-Disposition: attachment; filename=\"../../a\\\"b\"",
    "Content-Disposition: attachment; filename*=x''%",
    "Content-Disposition: inline; filename==?utf-8?q?a?=",
    "Content-ID: <item0@helix.invalid>",
    "Content-ID: <response-item1@helix.invalid>",
];
const BODIES: &[&str] = &[
    "plain text\r\n",
    "",
    "SGVsbG8=\r\n",
    "====!!!\r\n",
    "=\r\n=ZZ=4\r\n",
    "+2D3cqQ-+-+A\r\n",
    "\u{1b}$B$3$s\u{1b}(B",
    "<p>a<br>b</p><!-- <script>",
    "<style>x</style><head><a href='&#x110000;&#99999999999;&amp'>&nbsp;",
    "<<<<>>>> < a b=\"",
    "\u{feff}\0\u{202e}ü漢\r",
    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"id\":\"m0\"}",
    "HTTP/1.1 429\r\n\r\n{\"error\":{\"message\":\"\",\"errors\":1}}",
    "HTTP/1.1 999999 ?\n\n[",
];

/// Damaged bytes: cuts, repeats and stray structure.
fn damage(rng: &mut Rng, mut bytes: Vec<u8>) -> Vec<u8> {
    for _ in 0..rng.below(5) {
        let at = rng.below(bytes.len() + 1);
        match rng.below(5) {
            0 => bytes.truncate(at),
            1 => {
                let piece: &[u8] = [
                    &b"\r\n"[..],
                    b"--B",
                    b"--",
                    b"=?",
                    b"<",
                    b"\0",
                    b"\xff",
                    b";",
                ][rng.below(8)];
                bytes.splice(at..at, piece.iter().copied());
            }
            2 => {
                let end = (at + rng.below(200)).min(bytes.len());
                let copy = bytes[at..end].repeat(1 + rng.below(20));
                bytes.splice(at..at, copy);
            }
            3 => {
                if at < bytes.len() {
                    bytes[at] = rng.below(256) as u8;
                }
            }
            _ => {
                let end = (at + rng.below(50)).min(bytes.len());
                bytes.drain(at..end);
            }
        }
    }
    bytes
}

fn part(rng: &mut Rng, depth: usize, out: &mut String) {
    for _ in 0..rng.below(7) {
        out.push_str(rng.pick(HEADERS));
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    if depth < 3 && rng.below(3) == 0 {
        let boundary = rng.pick(&["B", "C", "helix_batch", ""]);
        for _ in 0..rng.below(4) {
            out.push_str(&format!("--{boundary}\r\n"));
            part(rng, depth + 1, out);
        }
        if rng.below(4) != 0 {
            out.push_str(&format!("--{boundary}--\r\n"));
        }
    } else {
        for _ in 0..1 + rng.below(3) {
            out.push_str(rng.pick(BODIES));
        }
    }
}

fn mime(rng: &mut Rng) -> Vec<u8> {
    let mut text = String::new();
    // Deep nesting and very many parts now and then.
    match rng.below(400) {
        0 => text = "Content-Type: message/rfc822\r\n\r\n".repeat(1 + rng.below(4000)),
        1 => {
            for level in 0..1 + rng.below(2000) {
                text.push_str(&format!(
                    "Content-Type: multipart/mixed; boundary=n{level}\r\n\r\n--n{level}\r\n"
                ));
            }
        }
        2 => {
            text = "Content-Type: multipart/mixed; boundary=B\r\n\r\n".to_owned()
                + &"--B\r\n\r\n".repeat(rng.below(5000))
        }
        3 => text = format!("Content-Type: text/html\r\n\r\n{}", "<div>".repeat(20_000)),
        4 => text = format!("Subject: {}\r\n\r\n", "=?utf-8?q?a?= ".repeat(5000)),
        _ => part(rng, 0, &mut text),
    }
    damage(rng, text.into_bytes())
}

/// The `format=full` tree Gmail returns, with wrong types here and there.
fn tree(rng: &mut Rng, depth: usize) -> Value {
    let odd = |rng: &mut Rng, value: Value| match rng.below(8) {
        0 => Value::Null,
        1 => json!(-1),
        2 => json!([]),
        3 => json!("x"),
        4 => json!(u64::MAX),
        _ => value,
    };
    let headers: Vec<Value> = (0..rng.below(5))
        .map(|_| {
            let (name, value) = rng.pick(HEADERS).split_once(": ").unwrap();
            json!({"name": odd(rng, json!(name)), "value": odd(rng, json!(value))})
        })
        .collect();
    let body = mime(rng);
    let data = match rng.below(6) {
        0 => String::from_utf8_lossy(&body).into_owned(),
        _ => URL_SAFE_NO_PAD.encode(&body),
    };
    let size = json!(body.len());
    let mime_type = rng.pick(&[
        "text/plain",
        "text/html",
        "image/png",
        "multipart/x",
        "a/",
        "",
    ]);
    let filename = rng.pick(&["", "a.txt", "../..", "\u{202e}", "ü.....", "   "]);
    let mut node = json!({
        "partId": odd(rng, json!("1")),
        "mimeType": odd(rng, json!(mime_type)),
        "filename": odd(rng, json!(filename)),
        "headers": odd(rng, json!(headers)),
        "body": {"size": odd(rng, size), "data": odd(rng, json!(data))},
    });
    if rng.below(5) == 0 {
        node["body"]["attachmentId"] = odd(rng, json!("a1"));
    }
    if depth < 3 && rng.below(3) == 0 {
        node["parts"] = (0..rng.below(4)).map(|_| tree(rng, depth + 1)).collect();
    }
    odd(rng, node)
}

fn message(rng: &mut Rng) -> Value {
    json!({"id":"m0","threadId":"t","payload":tree(rng, 0),"snippet":"s","labelIds":["SENT"]})
}

async fn call(access: Access, args: Value, responses: Vec<(u16, Value)>) -> Result<Value> {
    let fixture = Fixture {
        calls: Default::default(),
        responses: SyncMutex::new(responses.into()),
    };
    let http = Client::new();
    let (owner, run) = (CancellationToken::new(), CancellationToken::new());
    let begin = || Ok(());
    let write = write::WriteIntent::new(&begin);
    let mut api = Api::new(&http, "fixture").guarded(&owner, &run, &write, Arc::default());
    api.fixture = Some(&fixture);
    write.finish(api.perform(ACCOUNT, access, "op", &args).await)
}

/// Prints the seed of a case that panics.
/// Names the case that is running. A stack overflow or an abort ends the
/// process without a message, so the seed goes to a file before each case. A
/// case that never returns cannot fail the test, so a thread stops the process.
struct Watch {
    began: std::time::Instant,
    file: Option<std::fs::File>,
}

impl Watch {
    fn new() -> Self {
        let began = std::time::Instant::now();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                if began.elapsed().as_secs() > SINCE.load(SeqCst) + 60 {
                    eprintln!("hang: HELIX_FUZZ_START={}", CURRENT.load(SeqCst));
                    std::process::exit(3);
                }
            }
        });
        let file = std::env::var_os("HELIX_FUZZ_SEED_FILE")
            .map(|path| std::fs::File::create(path).expect("seed file"));
        Self { began, file }
    }

    fn case(&self, seed: u64) {
        CURRENT.store(seed, SeqCst);
        SINCE.store(self.began.elapsed().as_secs(), SeqCst);
        if let Some(file) = &self.file {
            file.write_all_at(format!("{seed:<20}\n").as_bytes(), 0)
                .expect("seed file");
        }
    }
}

static CURRENT: AtomicU64 = AtomicU64::new(0);
static SINCE: AtomicU64 = AtomicU64::new(0);

struct Seed(u64);
impl Drop for Seed {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("HELIX_FUZZ_START={} HELIX_FUZZ_SEEDS=1", self.0);
        }
    }
}

#[tokio::test]
#[ignore = "seeded fuzzing, run by scripts/fuzz.sh"]
async fn fuzz_mime_and_replies() {
    let number = |name, default| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (start, count): (u64, u64) = (
        number("HELIX_FUZZ_START", 0),
        number("HELIX_FUZZ_SEEDS", 2000),
    );
    let started = std::time::Instant::now();
    let (mut read, mut refused, mut slowest) = (0_u64, 0_u64, (0, 0));
    let mut per = [0_u64; 8];
    let watch = Watch::new();
    for seed in start..start.saturating_add(count) {
        watch.case(seed);
        let _seed = Seed(seed);
        let rng = &mut Rng(seed);
        let case = std::time::Instant::now();
        let mut source = mime(rng);
        // Half of the sources carry what a reply or a reviewed draft needs.
        if rng.below(2) == 0 {
            let needed = format!("To: {TARGET}\r\nMessage-ID: <a@b>\r\n");
            source.splice(0..0, needed.into_bytes());
        }
        let raw = URL_SAFE_NO_PAD.encode(source);
        let sent = json!({"id":"new","threadId":"t","message":{"id":"v2","threadId":"t"}});
        let action = rng.below(8);
        let result = match action {
            0 => {
                call(Access::Compose,
                    json!({"action":rng.pick(&["forward","reply"]),"id":"m0","to":[TARGET],"body":"b"}),
                    vec![(200, json!({"id":"m0","threadId":"t","raw":raw})), (200, sent)]).await
            }
            1 => {
                call(Access::Compose,
                    json!({"action":"draft_send","id":"new","version":"v1","to":[TARGET]}),
                    vec![(200, json!({"id":"new","message":{"id":"v1","threadId":"t","raw":raw}})),
                         (200, sent)]).await
            }
            2 => {
                call(Access::Compose,
                    json!({"action":"draft_update","id":"new","version":"v1","to":[TARGET],
                           "cc":[],"bcc":[],"subject":"s","body":"b"}),
                    vec![(200, json!({"id":"new","message":{"id":"v1","threadId":"t","raw":raw}})),
                         (200, sent)]).await
            }
            3 => {
                let reply = String::from_utf8_lossy(&{
                    let mut text = String::new();
                    for item in 0..rng.below(4) {
                        text.push_str(&format!(
                            "--reply_fixture\r\nContent-Type: application/http\r\nContent-ID: <response-item{item}@helix.invalid>\r\n\r\n{}\r\n",
                            rng.pick(BODIES)
                        ));
                    }
                    text.push_str("--reply_fixture--\r\n");
                    damage(rng, text.into_bytes())
                })
                .into_owned();
                call(Access::Modify, json!({"action":"trash","ids":["m0","m1","m2"]}),
                    vec![(200, json!(reply))]).await
            }
            4 => {
                let body = tree(rng, 0);
                call(Access::Readonly,
                    json!({"action":"attachment","id":"m0",
                           "attachment_id":rng.pick(&["a1","inline:1","inline:"]),
                           "offset":rng.below(3),"limit":1 + rng.below(100)}),
                    vec![(200, message(rng)), (200, body["body"].clone())]).await
            }
            5 => {
                call(Access::Readonly,
                    json!({"action":"thread","id":"t","offset":rng.below(50),"limit":1 + rng.below(500)}),
                    vec![(200, json!({"id":"t","messages":[message(rng), message(rng)]}))]).await
            }
            _ => {
                call(Access::Readonly,
                    json!({"action":"message","id":"m0","headers_only":rng.below(6) == 0,
                           "offset":rng.below(50),"limit":1 + rng.below(500)}),
                    vec![(200, message(rng))]).await
            }
        };
        if result.is_ok() {
            read += 1;
            per[action] += 1;
        } else {
            refused += 1;
        }
        let time = case.elapsed().as_millis();
        assert!(time < 10_000, "slow case: {time} ms");
        slowest = slowest.max((time, seed));
    }
    eprintln!(
        "gmail: {count} seeds from {start}, {read} accepted, {refused} refused, accepted by action {per:?}, slowest {} ms (seed {}), {:.0} s",
        slowest.0,
        slowest.1,
        started.elapsed().as_secs_f64()
    );
}
