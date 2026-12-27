use crate::Period;
use anyhow::{Context, Result, ensure};
use jiff::{
    Timestamp,
    civil::{Date, DateTime, Time, Weekday},
    tz::{AmbiguousOffset, TimeZone},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Repeat {
    Once,
    Daily,
    Weekdays,
    Weekly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Rule {
    pub date: Date,
    pub time: String,
    pub repeat: Repeat,
    pub zone: String,
}

fn instant(zone: &TimeZone, local: DateTime) -> Result<i64> {
    let candidate = zone.to_ambiguous_timestamp(local);
    let gap = matches!(candidate.offset(), AmbiguousOffset::Gap { .. });
    let earlier = candidate.earlier()?;
    if gap {
        // The requested minute never occurs. Use the transition itself so
        // 02:37 in a spring gap resolves to 03:00.
        let end = zone
            .following(earlier)
            .next()
            .context("Missing time-zone transition.")?;
        return Ok(end.timestamp().as_second());
    }
    Ok(earlier.as_second())
}

fn wall_time(text: &str) -> Result<Time> {
    let time = Time::strptime("%H:%M", text).context("Choose a time in 24-hour HH:MM format.")?;
    ensure!(
        time.strftime("%H:%M").to_string() == text,
        "Choose a time in 24-hour HH:MM format."
    );
    Ok(time)
}

fn named_zone(name: &str) -> Result<TimeZone> {
    let zone = TimeZone::get(name).context("Choose a valid IANA time zone.")?;
    ensure!(
        !zone.is_unknown() && zone.iana_name() == Some(name),
        "Choose a valid IANA time zone."
    );
    Ok(zone)
}

/// Resolve a one-off chat wait with the same daylight-saving rules as
/// Scheduled Tasks. Without a named zone, use the Mac's current zone.
pub fn next_local(text: &str, now: i64, zone: Option<&str>) -> Result<i64> {
    let zone = match zone {
        Some(name) => named_zone(name)?,
        None => TimeZone::try_system_with_tz_env(None)
            .context("Cannot read the Mac’s time zone. Use a timestamp with a UTC offset.")?,
    };
    let time = wall_time(text)?;
    let today = zone.to_datetime(Timestamp::from_second(now)?).date();
    let due = instant(&zone, today.to_datetime(time))?;
    if due > now {
        return Ok(due);
    }
    instant(&zone, today.tomorrow()?.to_datetime(time))
}

impl Rule {
    /// A one-time rule that has already passed, for a task without a time.
    pub fn spent(zone: &str, now: i64) -> Result<Self> {
        let day = named_zone(zone)?.to_datetime(Timestamp::from_second(now)?);
        Ok(Self {
            date: day.date(),
            time: "00:00".into(),
            repeat: Repeat::Once,
            zone: zone.to_owned(),
        })
    }

    /// The calendar day in this rule's zone.
    pub fn day(&self, now: i64) -> Result<String> {
        let local = named_zone(&self.zone)?.to_datetime(Timestamp::from_second(now)?);
        Ok(local.date().to_string())
    }

    fn resolve(&self) -> Result<(Time, TimeZone)> {
        ensure!(self.date.year() > 0, "Choose a four-digit year.");
        Ok((wall_time(&self.time)?, named_zone(&self.zone)?))
    }

    /// Preserve the wall time and weekday using the system's IANA rules.
    pub fn first(&self, since: i64) -> Result<i64> {
        let (time, zone) = self.resolve()?;
        self.first_in(&zone, time, since)
    }

    fn scheduled(&self, date: Date) -> bool {
        match self.repeat {
            Repeat::Once | Repeat::Daily => true,
            Repeat::Weekly => date.weekday() == self.date.weekday(),
            Repeat::Weekdays => !matches!(date.weekday(), Weekday::Saturday | Weekday::Sunday),
        }
    }

    fn first_in(&self, zone: &TimeZone, time: Time, since: i64) -> Result<i64> {
        let start = Timestamp::from_second(since)?;
        if self.repeat == Repeat::Once {
            return instant(zone, self.date.to_datetime(time));
        }
        let mut date = zone.to_datetime(start).date().max(self.date);
        loop {
            if self.scheduled(date) {
                let due = instant(zone, date.to_datetime(time))?;
                if due >= since {
                    return Ok(due);
                }
            }
            date = date.tomorrow().context("The next date is out of range.")?;
        }
    }

    /// Collect through the supplied clock reading, keeping the original first
    /// deadline even if the system's zone rules have changed since it was saved.
    pub fn collect(&self, first: i64, now: i64) -> Result<(Period, Option<i64>)> {
        const WEEK: i64 = 7 * 86_400;
        Timestamp::from_second(first)?;
        let mut period = Period {
            first_due: first,
            latest_due: first,
            count: 1,
        };
        let per_week = match self.repeat {
            Repeat::Once => return Ok((period, None)),
            Repeat::Weekly => 1,
            Repeat::Weekdays => 5,
            Repeat::Daily => 7,
        };
        let (time, zone) = self.resolve()?;
        loop {
            let next = self.first_in(&zone, time, period.latest_due + 1)?;
            if next > now {
                return Ok((period, Some(next)));
            }
            period.latest_due = next;
            period.count += 1;
            // Whole weeks repeat exactly up to the next offset change. Step
            // through the transition itself so gaps and folds keep their policy.
            if now - next < WEEK {
                continue;
            }
            let at = Timestamp::from_second(next)?;
            let local = zone.to_datetime(at);
            // A gap can move a deadline to another time or even another day.
            if local.time() != time || !self.scheduled(local.date()) {
                continue;
            }
            let end = zone
                .following(at)
                .next()
                .map_or(now, |change| now.min(change.timestamp().as_second() - 1));
            let weeks = (end - next) / WEEK;
            period.latest_due += weeks * WEEK;
            period.count += weeks * per_week;
        }
    }
}
