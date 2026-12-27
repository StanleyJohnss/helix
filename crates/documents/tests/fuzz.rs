//! Seeded fuzzing of document parsing and editing: damaged containers, XML with
//! moved, repeated and out-of-range parts, and hostile formulas. A failure names
//! its seed; `scripts/fuzz.sh` explains how to replay it.
use helix_documents::{Change, compare, create, edit, open, read, search};
use serde_json::{Value, json};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    io::{Cursor, Read, Write},
    os::unix::fs::FileExt,
    path::Path,
    sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst},
    time::Instant,
};

/// Counts what is allocated, to catch a small input that needs a lot of memory.
struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
// SAFETY: all allocations belong to System. Accounting uses only
// non-allocating, non-panicking atomic operations, including on failure.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: forward the caller's valid nonzero layout unchanged.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            let live = LIVE
                .fetch_add(layout.size(), SeqCst)
                .saturating_add(layout.size());
            PEAK.fetch_max(live, SeqCst);
        }
        pointer
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), SeqCst);
        // SAFETY: this is the same System pointer and layout returned by alloc.
        unsafe { System.dealloc(pointer, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;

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

const NUMBERS: &[&str] = &[
    "0",
    "-1",
    "1",
    "2147483647",
    "4294967296",
    "18446744073709551615",
    "1e308",
    "-1e308",
    "NaN",
    "inf",
    "",
    "abc",
    "1048576",
    "16385",
    "0.5",
];
const REFERENCES: &[&str] = &[
    "A1:XFD1048576",
    "XFD1048576",
    "ZZZZZZ9",
    "A0",
    "B2:A1",
    "1:1",
    "A:XFD",
    "#REF!",
    "A1 B2",
];
const FORMULAS: &[&str] = &[
    "A1",
    "SUM(A:XFD)",
    "REPT(REPT(\"x\",32767),32767)",
    "OFFSET(A1,0,0,1048576,16384)",
    "SUMPRODUCT(A:A*B:B)",
    "A1:XFD1048576+1",
    "SEQUENCE(1048576,16384)",
    "FACT(1E9)",
    "ROUND(1E300,-400)",
    "DATE(9999,99999,99999)",
    "EDATE(1,1E9)",
    "WORKDAY(1,1E9)",
    "MID(\"a\",1E18,1E18)",
    "INDEX(A:A,1E18)",
    "TEXTJOIN(\",\",TRUE,A:XFD)",
    "SORT(A:XFD)",
    "LAMBDA(f,f(f))(LAMBDA(f,f(f)))",
    "MAKEARRAY(1048576,16384,LAMBDA(r,c,r*c))",
    "((((((((((",
    "Main!A1+'No sheet'!B2",
];

fn no_images(_: &str) -> anyhow::Result<Vec<u8>> {
    anyhow::bail!("no images")
}

/// One ordinary file of each format, made by the crate itself.
fn corpus() -> Vec<(&'static str, Vec<u8>)> {
    let markdown = "# Title\n\nText **bold** [link](https://example.invalid).\n\n- one\n  - two\n\n\
                    | a | b |\n|---|---|\n| 1 | 2 |\n\n```\ncode\n```\n\n## Next\n\nLast.";
    let sheets = json!({"sheets": [
        {"name": "Main", "rows": [["Item", "Cost", "When"], ["a", 1.5, "2027-01-02"],
            ["b", 3, "=B2*2"], ["Total", "=SUM(B2:B3)", true]]},
        {"name": "Two words", "rows": [["=Main!B2+1", "=VLOOKUP(\"a\",Main!A:B,2,FALSE)"]]}]});
    [
        ("a.docx", json!(markdown)),
        (
            "a.pptx",
            json!({"slides": [
            {"title": "One", "body": "- point\n  - deeper **bold**", "notes": "Say this"},
            {"title": "Two", "table": [["a", "b"], ["North", 5]]},
            {"title": "Three", "body": markdown}]}),
        ),
        ("a.xlsx", sheets.clone()),
        (
            "a.csv",
            json!({"sheets": [{"rows": [["a", "b"], ["x,\"y\"", "=A1"]]}]}),
        ),
        ("a.md", json!(markdown)),
    ]
    .into_iter()
    .map(|(name, content)| {
        let bytes = create(Path::new(name), &content, &no_images).expect(name);
        (name, bytes)
    })
    .collect()
}

fn unpack(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..zip.len())
        .map(|index| {
            let mut file = zip.by_index(index).unwrap();
            let mut data = vec![];
            file.read_to_end(&mut data).unwrap();
            (file.name().unwrap().into_owned(), data)
        })
        .collect()
}

fn pack(parts: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, data) in parts {
        zip.start_file(name.as_str(), options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn tags(xml: &str) -> Vec<(usize, usize)> {
    let mut found = vec![];
    let mut at = 0;
    while let Some(open) = xml[at..].find('<') {
        let start = at + open;
        let Some(end) = xml[start..].find('>') else {
            break;
        };
        at = start + end + 1;
        found.push((start, at));
    }
    found
}

/// The element opened by tag `index`, to its closing tag.
fn element(xml: &str, tags: &[(usize, usize)], index: usize) -> Option<(usize, usize)> {
    let tag = &xml[tags[index].0..tags[index].1];
    if tag.starts_with("</") || tag.starts_with("<?") {
        return None;
    }
    let mut depth = 0;
    for &(start, end) in &tags[index..] {
        let tag = &xml[start..end];
        if tag.starts_with("</") {
            depth -= 1;
        } else if !tag.ends_with("/>") {
            depth += 1;
        }
        if depth == 0 {
            return Some((tags[index].0, end));
        }
    }
    None
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn damage_xml(rng: &mut Rng, xml: &mut String) {
    let tags = tags(xml);
    if tags.is_empty() {
        return;
    }
    let index = rng.below(tags.len());
    let (start, end) = tags[index];
    let found = element(xml, &tags, index).filter(|(a, b)| b - a < 100_000);
    match rng.below(7) {
        0 => {
            if let Some((a, b)) = found {
                xml.replace_range(a..b, "");
            }
        }
        1 => {
            if let Some((a, b)) = found {
                let times = 1 + rng.below(if b - a < 200 { 1500 } else { 3 });
                let copy = xml[a..b].repeat(times);
                xml.insert_str(b, &copy);
            }
        }
        2 => {
            // Move a copy somewhere it does not belong.
            if let Some((a, b)) = found {
                let copy = xml[a..b].to_owned();
                xml.insert_str(tags[rng.below(tags.len())].0, &copy);
            }
        }
        3 | 4 => {
            let quotes: Vec<_> = xml[start..end].match_indices('"').map(|m| m.0).collect();
            if quotes.len() >= 2 {
                let pair = rng.below(quotes.len() / 2) * 2;
                let value = match rng.below(5) {
                    0 => rng.pick(REFERENCES).to_owned(),
                    1 => "x".repeat(5000),
                    2 => String::new(),
                    _ => rng.pick(NUMBERS).to_owned(),
                };
                xml.replace_range(start + quotes[pair] + 1..start + quotes[pair + 1], &value);
            }
        }
        5 => {
            if let Some(next) = tags.get(index + 1) {
                let text = match rng.below(4) {
                    0 => escaped(rng.pick(FORMULAS)),
                    1 => rng.pick(REFERENCES).into(),
                    _ => rng.pick(NUMBERS).into(),
                };
                xml.replace_range(end..next.0, &text);
            }
        }
        _ => {
            let (a, b) = tags[rng.below(tags.len())];
            let tag = xml[start..end].to_owned();
            xml.replace_range(a..b, &tag);
        }
    }
}

fn damage(rng: &mut Rng, name: &str, source: &[u8]) -> Vec<u8> {
    let packed = source.starts_with(b"PK");
    if !packed || rng.below(5) == 0 {
        let mut bytes = source.to_vec();
        for _ in 0..1 + rng.below(8) {
            let at = rng.below(bytes.len() + 1);
            match rng.below(5) {
                0 => bytes.truncate(at),
                1 => {
                    let end = (at + rng.below(200)).min(bytes.len());
                    bytes.drain(at..end);
                }
                2 if name.ends_with(".csv") || name.ends_with(".md") => {
                    let piece = rng.pick(&[
                        "\"", ",", "\n", "\r", "\t", "\u{feff}", "|", "```", "[", "=", "\0", "é",
                    ]);
                    let times = if rng.below(20) == 0 {
                        rng.below(5000)
                    } else {
                        1
                    };
                    bytes.splice(at..at, piece.repeat(times).into_bytes());
                }
                _ => {
                    if at < bytes.len() {
                        bytes[at] ^= 1 << rng.below(8);
                    }
                }
            }
        }
        return bytes;
    }
    let mut parts = unpack(source);
    for _ in 0..1 + rng.below(4) {
        let xml: Vec<_> = (0..parts.len())
            .filter(|&i| parts[i].0.ends_with(".xml") || parts[i].0.ends_with(".rels"))
            .collect();
        if xml.is_empty() {
            break;
        }
        let index = xml[rng.below(xml.len())];
        match rng.below(14) {
            0 => {
                parts.remove(index);
            }
            1 => parts[index].1 = parts[xml[rng.below(xml.len())]].1.clone(),
            _ => {
                if let Ok(mut text) = String::from_utf8(parts[index].1.clone()) {
                    damage_xml(rng, &mut text);
                    parts[index].1 = text.into_bytes();
                }
            }
        }
    }
    pack(&parts)
}

fn changes(name: &str) -> Vec<Value> {
    match name.rsplit('.').next().unwrap() {
        "xlsx" | "csv" => vec![
            json!({"at":"cells=Main!B2","value":5}),
            json!({"at":"cells=Sheet1!B2","value":"x"}),
            json!({"at":"cells=Main!2:3","delete":true}),
            json!({"at":"cells=Main!B:B","insert":"before"}),
        ],
        "docx" => vec![
            json!({"at":"p=1","text":"x y"}),
            json!({"at":"p=2","delete":true}),
            json!({"at":"p=1","insert":"after","text":"- a\n\n| b |\n|---|"}),
            json!({"find":"o","replace":"oo","all":true}),
        ],
        "pptx" => vec![
            json!({"at":"slide=1&shape=2","text":"x"}),
            json!({"at":"slide=1","delete":true}),
            json!({"at":"slide=1","insert":"after","text":"# a"}),
        ],
        _ => vec![
            json!({"at":"line=1","text":"x"}),
            json!({"at":"line=2-3","delete":true}),
            json!({"find":"a","replace":"b","all":true}),
        ],
    }
}

/// Every operation the workspace runs on a file. Errors are fine; panics are not.
fn exercise(name: &str, original: &[u8], damaged: &[u8]) {
    let path = Path::new(name);
    let _ = open(path, damaged);
    let _ = read(path, damaged, None, 200_000);
    let _ = search(path, damaged, "a", 50);
    let differences = compare(path, original, damaged);
    let _ = compare(path, damaged, original);
    for change in changes(name) {
        let change: Change = serde_json::from_value(change).unwrap();
        if let Ok(edited) = edit(path, damaged, &[change]) {
            let _ = open(path, &edited);
        }
    }
    if let Ok(differences) = differences {
        let reverts: Vec<_> = differences.into_iter().filter_map(|d| d.revert).collect();
        if (1..50).contains(&reverts.len()) {
            let _ = edit(path, damaged, &reverts);
        }
    }
}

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

#[test]
#[ignore = "seeded fuzzing, run by scripts/fuzz.sh"]
fn fuzz_documents() {
    let number = |name, default| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (start, count): (u64, u64) = (
        number("HELIX_FUZZ_START", 0),
        number("HELIX_FUZZ_SEEDS", 500),
    );
    let corpus = corpus();
    let watch = Watch::new();
    let began = Instant::now();
    let (mut failed, mut slowest, mut largest) = (vec![], (0, 0), (0, 0));
    for seed in start..start.saturating_add(count) {
        watch.case(seed);
        let rng = &mut Rng(seed);
        let (name, source) = &corpus[rng.below(corpus.len())];
        let damaged = damage(rng, name, source);
        let before = LIVE.load(SeqCst);
        PEAK.store(before, SeqCst);
        let case = Instant::now();
        let result = std::panic::catch_unwind(|| exercise(name, source, &damaged));
        slowest = slowest.max((case.elapsed().as_millis(), seed));
        let used = PEAK.load(SeqCst).saturating_sub(before);
        largest = largest.max((used, seed));
        if result.is_err() {
            failed.push((seed, "panic"));
        } else if used > 1 << 30 {
            failed.push((seed, "over 1 GiB"));
        }
        if failed.len() >= 20 {
            break;
        }
    }
    eprintln!(
        "documents: {count} seeds from {start} in {:.0} s, slowest {} ms (seed {}), peak {} MiB (seed {})",
        began.elapsed().as_secs_f64(),
        slowest.0,
        slowest.1,
        largest.0 >> 20,
        largest.1
    );
    assert!(failed.is_empty(), "failing seeds: {failed:?}");
}
