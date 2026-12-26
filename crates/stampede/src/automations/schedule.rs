//! When an Automation is due.

use jiff::{Timestamp, civil::{DateTime, Time, Weekday}, tz::{AmbiguousOffset, TimeZone}};
use serde::{Deserialize, Serialize};

use super::{Error, MAX_MINUTES, MINUTE, PASSED, events::Watch, refuse};

const UPCOMING: usize = 3;
const MIN_EVERY: i64 = 5;
/// The clocks can skip the only time of a week, and some zones once skipped a whole day.
const DAYS_AHEAD: usize = 22;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Trigger {
    /// Once, at an instant chosen as wall-clock time in `zone`.
    Once { at: i64, zone: String },
    /// Every so many elapsed minutes counted from `from`, so that starting one late never shifts the rest.
    Interval { from: i64, every: i64, zone: String },
    /// At a wall-clock time on some days in `zone`. When the clocks skip it that day is skipped, and when they repeat it only the first counts.
    Weekly { time: String, days: Vec<Day>, zone: String },
    /// Whenever something happens in Stampede.
    Event(Watch),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Day {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Day {
    const ALL: [Self; 7] = [Self::Mon, Self::Tue, Self::Wed, Self::Thu, Self::Fri, Self::Sat, Self::Sun];

    fn of(weekday: Weekday) -> Self {
        Self::ALL[weekday.to_monday_zero_offset() as usize]
    }
}

/// How a rule repeats, as a Device or an Agent asks for it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repeat {
    every_minutes: Option<i64>,
    time: Option<String>,
    days: Option<Vec<Day>>,
}

impl Trigger {
    pub fn zone(&self) -> &str {
        match self {
            Self::Once { zone, .. } | Self::Interval { zone, .. } | Self::Weekly { zone, .. } => zone,
            Self::Event(watch) => &watch.zone,
        }
    }

    /// The same schedule, if it is one that could be asked for now.
    pub fn checked(self, now: i64) -> Result<Self, Error> {
        let checked = match self {
            Self::Once { at, zone: name } => Self::Once { at, zone: zone(Some(&name))?.1 },
            Self::Interval { from, every: every @ MIN_EVERY..=MAX_MINUTES, zone: name } if from >= 0 => Self::Interval { from, every, zone: zone(Some(&name))?.1 },
            Self::Weekly { time, days, zone } => match Self::draft(None, None, Some(Repeat { every_minutes: None, time: Some(time), days: Some(days) }), Some(&zone), now)? {
                Some(trigger) => trigger,
                None => return refuse(PASSED),
            },
            _ => return refuse("That schedule can’t be kept."),
        };
        checked.due(now)?;
        Ok(checked)
    }

    pub fn once(&self) -> bool {
        matches!(self, Self::Once { .. })
    }

    /// Whether it comes due again and again.
    pub fn repeats(&self) -> bool {
        matches!(self, Self::Interval { .. } | Self::Weekly { .. })
    }

    /// The first time after `after` it is due, if it ever is.
    pub fn next(&self, after: i64) -> Option<i64> {
        match self {
            Self::Once { at, .. } => (*at > after).then_some(*at),
            Self::Interval { from, .. } if after < *from => Some(*from),
            Self::Interval { from, every, .. } => Some(from + ((after - from) / (every * MINUTE) + 1) * every * MINUTE),
            Self::Weekly { time, days, zone } => {
                let (tz, time) = (TimeZone::get(zone).ok()?, time.parse::<Time>().ok()?);
                let mut date = tz.to_datetime(Timestamp::from_millisecond(after).ok()?).date();
                for _ in 0..DAYS_AHEAD {
                    let wall = tz.to_ambiguous_timestamp(date.to_datetime(time));
                    if days.contains(&Day::of(date.weekday())) && !matches!(wall.offset(), AmbiguousOffset::Gap { .. }) {
                        let at = wall.compatible().ok()?.as_millisecond();
                        if at > after { return Some(at); }
                    }
                    date = date.tomorrow().ok()?;
                }
                None
            }
            Self::Event(_) => None,
        }
    }

    /// The next few times it is due after `now`.
    pub fn upcoming(&self, now: i64) -> Vec<i64> {
        std::iter::successors(self.next(now), |at| self.next(*at)).take(UPCOMING).collect()
    }

    /// The last time due by `now`, counting from `due`, and how many were due before it.
    pub fn latest(&self, mut due: i64, now: i64) -> (i64, i64) {
        if let Self::Interval { every, .. } = self {
            let passed = (now - due) / (every * MINUTE);
            return (due + passed * every * MINUTE, passed);
        }
        let mut passed = 0;
        while let Some(next) = self.next(due).filter(|next| *next <= now) { (due, passed) = (next, passed + 1); }
        (due, passed)
    }

    /// When it is next due from `now` on, if a time decides that, or why it can never be.
    pub fn due(&self, now: i64) -> Result<Option<i64>, Error> {
        match (self, self.next(now)) {
            (Self::Event(_), _) => Ok(None),
            (_, Some(next)) => Ok(Some(next)),
            (Self::Once { .. }, None) => refuse(PASSED),
            (_, None) => refuse(self.lost()),
        }
    }

    /// Why a repeating schedule has no next time.
    pub fn lost(&self) -> String {
        format!("This Host can no longer tell the time in {}.", self.zone())
    }

    /// What a request makes of the current schedule, or nothing if it asks for none. What it leaves out stays the same.
    pub fn draft(current: Option<&Self>, at: Option<&str>, repeat: Option<Repeat>, name: Option<&str>, now: i64) -> Result<Option<Self>, Error> {
        let asked = name;
        let name = name.or(current.map(Self::zone));
        Ok(Some(match (repeat, at) {
            (Some(Repeat { every_minutes: Some(every @ MIN_EVERY..=MAX_MINUTES), time: None, days: None }), at) => {
                let from = match (at, current) {
                    (Some(at), _) => resolve(at, name)?.0,
                    (None, Some(Self::Interval { from, .. })) => *from,
                    (None, Some(Self::Once { at, .. })) => *at,
                    _ => (now / 1000 + every * 60) * 1000,
                };
                Self::Interval { from, every, zone: zone(name)?.1 }
            }
            (Some(Repeat { every_minutes: Some(_), time: None, days: None }), _) => return refuse(format!("Repeat every {MIN_EVERY} minutes to five years.")),
            (Some(Repeat { every_minutes: None, time, days }), None) => {
                let (kept, on) = match current {
                    Some(Self::Weekly { time, days, .. }) => (Some(time.clone()), days.clone()),
                    Some(Self::Once { at, zone }) => (Timestamp::from_millisecond(*at).and_then(|at| at.in_tz(zone)).ok().map(|at| at.time().to_string()), Day::ALL.to_vec()),
                    _ => (None, Day::ALL.to_vec()),
                };
                let Some(time) = time.or(kept).and_then(|time| time.parse::<Time>().ok()) else { return refuse("Provide the `time` it repeats at as HH:MM.") };
                let mut days = days.unwrap_or(on);
                days.sort();
                days.dedup();
                if days.is_empty() { return refuse("Choose at least one day."); }
                Self::Weekly { time: time.strftime("%H:%M").to_string(), days, zone: zone(name)?.1 }
            }
            (Some(_), _) => return refuse("Repeat either `every_minutes`, from `at` if given, or at a `time` on some `days`."),
            (None, Some(at)) => {
                let (at, zone) = resolve(at, name)?;
                Self::Once { at, zone }
            }
            (None, None) => match (asked, current) {
                (Some(name), Some(Self::Weekly { time, days, .. })) => Self::Weekly { time: time.clone(), days: days.clone(), zone: zone(Some(name))?.1 },
                _ => return Ok(None),
            },
        }))
    }
}

/// A named time zone, this Host's unless one is asked for.
pub fn zone(name: Option<&str>) -> Result<(TimeZone, String), Error> {
    let zone = match name {
        Some(name) => TimeZone::get(name).or_else(|_| refuse(format!("{name} is not an IANA time zone, such as America/New_York.")))?,
        None => TimeZone::system(),
    };
    match zone.iana_name().map(str::to_owned) {
        Some(name) if name != "Etc/Unknown" => Ok((zone, name)),
        _ => Ok((TimeZone::UTC, "UTC".to_owned())),
    }
}

/// How far a zone is from UTC at a time, in seconds.
pub fn offset(zone: &str, at: i64) -> i32 {
    TimeZone::get(zone).ok().zip(Timestamp::from_millisecond(at).ok()).map_or(0, |(zone, at)| zone.to_offset(at).seconds())
}

/// The instant a wall-clock time in a zone names, or one with its own offset.
fn resolve(at: &str, name: Option<&str>) -> Result<(i64, String), Error> {
    let (tz, zone) = zone(name)?;
    let instant = match at.parse::<Timestamp>() {
        Ok(instant) => instant,
        Err(_) => {
            let Ok(wall) = at.parse::<DateTime>() else { return refuse("Provide the time as YYYY-MM-DDTHH:MM.") };
            let resolved = tz.to_ambiguous_timestamp(wall);
            if matches!(resolved.offset(), AmbiguousOffset::Gap { .. }) { return refuse(format!("The clocks in {zone} skip that time. Choose another.")); }
            match resolved.compatible() {
                Ok(instant) => instant,
                Err(_) => return refuse("That time is out of range."),
            }
        }
    };
    Ok((instant.as_millisecond(), zone))
}
