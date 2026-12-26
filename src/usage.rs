//! Per-run token costs travel with the same incremental updates as usage.
//! The breakdown across chats is read from the ledger only when it is opened.
use crate::*;
use chrono::{Days, Local, NaiveTime};
use rusqlite::OpenFlags;
use serde::{Deserialize, Deserializer, de};
use std::{borrow::Cow, collections::BTreeMap};

const DAYS: u64 = 30;
/// The largest projects and chats, and the largest chats of each project.
const PLACES: usize = 50;
const CHATS: usize = 20;

/// Standard API USD per million uncached input, cached input and output tokens.
/// https://developers.openai.com/api/docs/pricing (December 2026) and each
/// model's reference. This comparison excludes tool and cache-write premiums.
/// ChatGPT does not report the subscription's dollar cost in the token ledger.
fn rates(model: &str) -> Option<(f64, f64, f64)> {
    match model {
        "gpt-6.3-astra" | "gpt-6.2-astra" => Some((8.0, 0.40, 40.0)),
        "gpt-6.2-sol" | "gpt-6.1-sol" => Some((2.0, 0.10, 10.0)),
        "gpt-6.1-terra" => Some((1.0, 0.05, 5.0)),
        "gpt-6-astra" => Some((10.0, 1.0, 50.0)),
        "gpt-6-sol" => Some((2.0, 0.20, 10.0)),
        "gpt-6-luna" => Some((0.10, 0.01, 0.50)),
        _ => None,
    }
}

pub fn measure(db: &Connection, runs: &mut [Value]) -> Result<()> {
    if runs.is_empty() {
        return Ok(());
    }
    let ids: Vec<_> = runs.iter().map(|r| s(&r["id"])).collect();
    let mut metrics = db.prepare_cached(
        "SELECT coalesce(sum(q.attempts),0),coalesce(sum(q.duration_ms),0),
        (SELECT input FROM requests WHERE run=j.value AND kind='model' AND status='completed' AND attempts=1 AND input IS NOT NULL ORDER BY rowid DESC LIMIT 1),
        count(q.cached),total(q.input-q.cached) FILTER (WHERE q.input>272000),
        total(q.cached) FILTER (WHERE q.input>272000),total(q.output) FILTER (WHERE q.input>272000),j.key
        FROM json_each(?1) j LEFT JOIN requests q ON q.run=j.value GROUP BY j.key")?;
    let mut rows = metrics.query([serde_json::to_string(&ids)?])?;
    while let Some(row) = rows.next()? {
        let run = &mut runs[row.get::<_, usize>(7)?];
        let prices = rates(s(&run["model"]));
        let usage = &mut run["usage"];
        usage["requests"] = json!(row.get::<_, i64>(0)?);
        usage["duration_ms"] = json!(row.get::<_, i64>(1)?);
        usage["last_input"] = json!(row.get::<_, Option<i64>>(2)?);

        let run_input = usage["input"].as_u64().unwrap_or_default();
        let run_cached = usage["cached"].as_u64().unwrap_or_default();
        let run_output = usage["output"].as_u64().unwrap_or_default();
        let known = row.get::<_, i64>(3)? > 0;
        usage["cache_reported"] = json!(known);
        // Missing usage, unpriced models and pre-ledger runs have no estimate.
        if let Some((read, hit, generate)) = prices
            && known
            && usage["missing"] == 0
            && run_cached <= run_input
        {
            let cost = ((run_input - run_cached) as f64 + row.get::<_, f64>(4)?) * read
                + (run_cached as f64 + row.get::<_, f64>(5)?) * hit
                + (run_output as f64 + 0.5 * row.get::<_, f64>(6)?) * generate;
            usage["estimated_cost_usd"] = json!(cost / 1_000_000.0);
        }
    }
    Ok(())
}

/// Tokens by day and by project or chat, and the tools with the largest
/// results, over the last 30 local days. Nothing here reaches a provider.
pub async fn breakdown(app: &App) -> Result<Value> {
    let path = app.root.join("history.sqlite3");
    tokio::task::spawn_blocking(move || {
        // Reading old results must not hold the connection tasks write through.
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(Duration::from_secs(4))?;
        let first = Local::now().date_naive() - Days::new(DAYS - 1);
        // A day can begin after midnight where the clock changes at night.
        let since = first
            .and_time(NaiveTime::MIN)
            .and_local_timezone(Local)
            .earliest()
            .map_or_else(|| now() - DAYS as i64 * 86400, |at| at.timestamp());
        let mut reply = tokens(&db, since)?;
        reply["days_covered"] = json!(DAYS);
        reply["tools"] = tools(&db, since)?;
        Ok(reply)
    })
    .await?
}

#[derive(Default, Clone, Copy)]
struct Tokens {
    input: i64,
    cached: i64,
    output: i64,
}

impl Tokens {
    fn add(&mut self, other: Self) {
        self.input += other.input;
        self.cached += other.cached;
        self.output += other.output;
    }
    fn total(&self) -> i64 {
        self.input + self.output
    }
    fn on(&self, mut row: Value) -> Value {
        row["input"] = json!(self.input);
        row["cached"] = json!(self.cached);
        row["output"] = json!(self.output);
        row
    }
}

#[derive(Default)]
struct Place {
    name: String,
    project: bool,
    tokens: Tokens,
    chats: Vec<(String, String, Tokens)>,
}

fn tokens(db: &Connection, since: i64) -> Result<Value> {
    let mut query = db.prepare(
        "SELECT t.id,t.title,p.id,p.name,date(q.started_ms/1000,'unixepoch','localtime') AS day,
           coalesce(sum(q.input),0),coalesce(sum(q.cached),0),coalesce(sum(q.output),0),
           count(*) FILTER (WHERE (q.input IS NULL OR q.output IS NULL) AND q.attempts>0 AND q.status<>'pending')
         FROM requests q JOIN runs r ON r.id=q.run JOIN threads t ON t.id=r.thread
         LEFT JOIN projects p ON p.id=t.project
         WHERE q.started_ms>=? GROUP BY t.id,day",
    )?;
    let mut days = BTreeMap::<String, Tokens>::new();
    let mut places = BTreeMap::<String, Place>::new();
    let mut missing = 0;
    let mut rows = query.query([since * 1000])?;
    while let Some(row) = rows.next()? {
        let (chat, title): (String, String) = (row.get(0)?, row.get(1)?);
        let project: Option<String> = row.get(2)?;
        let used = Tokens {
            input: row.get(5)?,
            cached: row.get(6)?,
            output: row.get(7)?,
        };
        missing += row.get::<_, i64>(8)?;
        if used.total() == 0 {
            continue;
        }
        days.entry(row.get(4)?).or_default().add(used);
        let place = places
            .entry(project.clone().unwrap_or_else(|| chat.clone()))
            .or_default();
        place.tokens.add(used);
        if project.is_none() {
            place.name = title;
            continue;
        }
        place.project = true;
        place.name = row.get(3)?;
        // Rows arrive chat by chat, one for each day.
        match place.chats.last_mut() {
            Some((id, _, tokens)) if *id == chat => tokens.add(used),
            _ => place.chats.push((chat, title, used)),
        }
    }
    let days: Vec<_> = days
        .iter()
        .rev()
        .map(|(day, used)| used.on(json!({"day":day})))
        .collect();
    let mut places: Vec<_> = places.into_iter().collect();
    places.sort_by_key(|(_, place)| std::cmp::Reverse(place.tokens.total()));
    let more = places.len().saturating_sub(PLACES);
    places.truncate(PLACES);
    let places: Vec<_> = places
        .into_iter()
        .map(|(id, mut place)| {
            place
                .chats
                .sort_by_key(|(_, _, used)| std::cmp::Reverse(used.total()));
            let more = place.chats.len().saturating_sub(CHATS);
            let chats: Vec<_> = place
                .chats
                .iter()
                .take(CHATS)
                .map(|(id, title, used)| used.on(json!({"id":id,"name":title})))
                .collect();
            place.tokens.on(json!({
                "id":id,"name":place.name,"project":place.project,"chats":chats,"more_chats":more
            }))
        })
        .collect();
    Ok(json!({"days":days,"places":places,"more_places":more,"missing":missing}))
}

/// The parts of an archived item that say how large a tool result was.
#[derive(Deserialize)]
pub(crate) struct Item<'a> {
    #[serde(borrow, default, rename = "type")]
    pub(crate) kind: Cow<'a, str>,
    #[serde(borrow, default)]
    pub(crate) call_id: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    pub(crate) name: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    pub(crate) arguments: Option<Cow<'a, str>>,
    #[serde(default)]
    pub(crate) output: Size,
}

/// Bytes of text and the number of pictures. Pictures are billed by their
/// dimensions, so the length of their data says nothing about tokens.
#[derive(Default)]
pub(crate) struct Size {
    pub(crate) text: u64,
    images: u64,
}

impl<'de> Deserialize<'de> for Size {
    fn deserialize<D: Deserializer<'de>>(from: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Part {
            #[serde(default)]
            text: Size,
            #[serde(default, rename = "type")]
            kind: String,
        }
        struct Measure;
        impl<'de> de::Visitor<'de> for Measure {
            type Value = Size;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a tool result")
            }
            fn visit_str<E>(self, text: &str) -> std::result::Result<Size, E> {
                Ok(Size {
                    text: text.len() as u64,
                    images: 0,
                })
            }
            fn visit_unit<E>(self) -> std::result::Result<Size, E> {
                Ok(Size::default())
            }
            fn visit_seq<A: de::SeqAccess<'de>>(
                self,
                mut parts: A,
            ) -> std::result::Result<Size, A::Error> {
                let mut size = Size::default();
                while let Some(part) = parts.next_element::<Part>()? {
                    size.text += part.text.text;
                    size.images += u64::from(part.kind == "input_image");
                }
                Ok(size)
            }
            // Native video reads answer with an object instead of parts.
            fn visit_map<A: de::MapAccess<'de>>(
                self,
                mut fields: A,
            ) -> std::result::Result<Size, A::Error> {
                let mut size = Size::default();
                while let Some(field) = fields.next_key::<String>()? {
                    match field.as_str() {
                        "frames" => {
                            let frames = fields.next_value::<Vec<de::IgnoredAny>>()?;
                            size.images += frames.len() as u64;
                        }
                        "audio" => {
                            fields.next_value::<de::IgnoredAny>()?;
                        }
                        _ => {
                            let value = fields.next_value::<Value>()?;
                            size.text += (field.len() + value.to_string().len()) as u64;
                        }
                    }
                }
                Ok(size)
            }
        }
        from.deserialize_any(Measure)
    }
}

/// Each result counts once, at the size it had when the tool returned it.
/// The provider reports no tokens per tool, so four bytes stand for one.
fn tools(db: &Connection, since: i64) -> Result<Value> {
    #[derive(Default)]
    struct Tool {
        calls: u64,
        size: Size,
    }
    let mut found = BTreeMap::<String, Tool>::new();
    let mut query =
        db.prepare("SELECT items FROM memory_blocks WHERE kind='exchange' AND observed>=?")?;
    let mut rows = query.query([since])?;
    while let Some(row) = rows.next()? {
        // An estimate must not take the reported totals down with it.
        let Ok(items) = serde_json::from_str::<Vec<Item>>(row.get_ref(0)?.as_str()?) else {
            continue;
        };
        let calls: BTreeMap<_, _> = items
            .iter()
            .filter_map(|item| {
                let name = match &*item.kind {
                    "function_call" => item.name.as_deref()?,
                    media::READ | media::METADATA => "video",
                    _ => return None,
                };
                Some((item.call_id.as_deref()?, name))
            })
            .collect();
        for item in items.iter().filter(|i| i.kind.ends_with("_call_output")) {
            let Some(name) = item.call_id.as_deref().and_then(|id| calls.get(id)) else {
                continue;
            };
            let tool = found.entry((*name).to_owned()).or_default();
            tool.calls += 1;
            tool.size.text += item.output.text;
            tool.size.images += item.output.images;
        }
    }
    let mut found: Vec<_> = found.into_iter().collect();
    found.sort_by_key(|(_, tool)| std::cmp::Reverse(tool.size.text));
    Ok(found
        .into_iter()
        .map(|(name, tool)| {
            json!({"name":name,"calls":tool.calls,"estimated_tokens":tool.size.text.div_ceil(4),
                "images":tool.size.images})
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALONE: &str = "00000000-0000-4000-8000-000000000001";

    #[tokio::test]
    async fn breakdown_adds_up_by_day_place_and_tool() -> Result<()> {
        let (_tmp, app, run) = crate::tests::setup().await?;
        let call = |id: &str, name: &str| json!({"type":"function_call","call_id":id,"name":name,"arguments":"{}"});
        let result = |id: &str, output: Value| json!({"type":"function_call_output","call_id":id,"output":output});
        let day = 86_400_000;
        app.transaction(|db| {
            chats::insert(db, ALONE, &Value::Null, "Alone")?;
            db.execute(
                "INSERT INTO runs(id,thread,root_run,cwd,account,mode,grants,status,started,budget,instructions)
                 SELECT 'other',?2,'other',cwd,account,mode,grants,'completed',started,budget,'' FROM runs WHERE id=?1",
                [run.id.as_str(), ALONE],
            )?;
            // The last row is outside the period, the one before it never reported.
            let at = now() * 1000;
            for (n, (run, at, input, cached, output)) in [
                (run.id.as_str(), at, Some(100), Some(40), Some(10)),
                (run.id.as_str(), at - 2 * day, Some(50), None, Some(5)),
                ("other", at, Some(1000), Some(900), Some(1)),
                ("other", at, None, None, None),
                ("other", at - 40 * day, Some(7), Some(0), Some(7)),
            ]
            .into_iter()
            .enumerate()
            {
                db.execute(
                    "INSERT INTO requests(id,run,revision,kind,started_ms,status,input,cached,output)
                     VALUES(?,?,1,'model',?,'completed',?,?,?)",
                    params![format!("q{n}"), run, at, input, cached, output],
                )?;
            }
            let memory = run.history(db, &app.root);
            memory.exchange(
                "one",
                &[call("a", "workspace"), call("b", "screen")],
                &[
                    // Eight bytes of text, however they are escaped in storage.
                    result("a", json!("\"дом\"")),
                    result("b", json!([{"type":"input_text","text":"1234"},
                        {"type":"input_image","image_url":"data:image/png;base64,AAAAAAAAAAAAAAAAAAAA"}])),
                ],
            )?;
            memory.exchange("two", &[call("c", "workspace")], &[result("c", json!("12345678"))])?;
            memory.exchange(
                "video",
                &[
                    json!({"type":media::METADATA,"execution":"client","call_id":"e","video_id":"v"}),
                    json!({"type":media::READ,"execution":"client","call_id":"f","video_id":"v"}),
                ],
                &[
                    media::output(media::METADATA, "e", json!({"duration":2})),
                    media::output(media::READ, "f", json!({
                        "frames":[{"timestamp_seconds":0,"image_url":"data:image/jpeg;base64,AAAAAAAAAAAAAAAA"}],
                        "audio":{"start_seconds":0,"audio_url":"data:audio/wav;base64,AAAAAAAAAAAAAAAA"}
                    })),
                ],
            )?;
            memory.exchange("old", &[call("d", "gmail")], &[result("d", json!("12345678"))])?;
            db.execute("UPDATE memory_blocks SET observed=0 WHERE event_key='old'", [])?;
            Ok(())
        })?;
        let seen = commands::handle(&app, "usage.breakdown", &json!({}), &uuid()).await?;

        let days = seen["days"].as_array().unwrap();
        assert_eq!(days.len(), 2);
        assert_eq!(days[0]["input"], 1100);
        assert_eq!(days[0]["cached"], 940);
        assert_eq!(days[1]["output"], 5);
        assert_eq!(seen["missing"], 1);

        assert_eq!(seen["places"][0]["name"], "Alone");
        assert_eq!(seen["places"][0]["project"], false);
        assert_eq!(seen["places"][0]["input"], 1000);
        assert_eq!(seen["places"][1]["name"], "Tests");
        assert_eq!(seen["places"][1]["chats"][0]["input"], 150);
        assert_eq!(seen["places"][1]["chats"].as_array().unwrap().len(), 1);

        assert_eq!(
            seen["tools"],
            json!([
                {"name":"workspace","calls":2,"estimated_tokens":4,"images":0},
                {"name":"video","calls":2,"estimated_tokens":3,"images":1},
                {"name":"screen","calls":1,"estimated_tokens":1,"images":1}
            ])
        );
        Ok(())
    }
}
