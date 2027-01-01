//! The public holidays of a country. Each country is one file in `holidays/` that says how its
//! days are found; nothing here knows a country. `holidays/README.md` explains how to add one.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

use serde::Deserialize;
use time::{Date, Duration, Month, Weekday};

/// By country code (ISO 3166-1). A new file gets its line here.
const FILES: [(&str, &str); 10] = [
    ("AT", include_str!("../holidays/AT.json")),
    ("BE", include_str!("../holidays/BE.json")),
    ("CH", include_str!("../holidays/CH.json")),
    ("CZ", include_str!("../holidays/CZ.json")),
    ("DE", include_str!("../holidays/DE.json")),
    ("DK", include_str!("../holidays/DK.json")),
    ("FR", include_str!("../holidays/FR.json")),
    ("GB", include_str!("../holidays/GB.json")),
    ("LU", include_str!("../holidays/LU.json")),
    ("PL", include_str!("../holidays/PL.json")),
];

static COUNTRIES: LazyLock<Vec<Country>> = LazyLock::new(|| {
    (FILES.iter())
        // A test reads every file; a broken one never gets here.
        .filter_map(|(code, file)| read(code, file).ok())
        .collect()
});

pub struct Country {
    pub code: &'static str,
    /// By the second part of ISO 3166-2, such as BW; empty where all of it has the same days.
    pub regions: BTreeMap<String, String>,
    days: Vec<Rule>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holiday {
    pub day: Date,
    pub name: String,
    /// The regions that have it; none means everywhere.
    pub regions: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    regions: BTreeMap<String, String>,
    days: Vec<Line>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    name: String,
    day: Option<String>,
    easter: Option<i64>,
    first: Option<First>,
    dates: Option<Vec<String>>,
    #[serde(default)]
    regions: Vec<String>,
    weekend: Option<Weekend>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct First {
    weekday: String,
    from: String,
}

/// What becomes of a day that falls on a weekend; usually nothing.
#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Weekend {
    /// The next working day is free as well.
    Next,
}

struct Rule {
    name: String,
    on: On,
    regions: Vec<String>,
    weekend: Option<Weekend>,
}

enum On {
    Day(Month, u8),
    /// So many days after Easter Sunday.
    Easter(i64),
    /// The first such weekday from this day on.
    First(Weekday, Month, u8),
    /// What no rule finds.
    Dates(Vec<Date>),
}

fn month_day(text: &str) -> Option<(Month, u8)> {
    // A leap year, so that the 29th of February is a day.
    let day = date(&format!("2028-{text}"))?;
    Some((day.month(), day.day()))
}

fn date(text: &str) -> Option<Date> {
    let (year, rest) = text.split_once('-')?;
    let (month, day) = rest.split_once('-')?;
    if (year.len(), month.len(), day.len()) != (4, 2, 2) {
        return None;
    }
    let month = Month::try_from(month.parse::<u8>().ok()?).ok()?;
    Date::from_calendar_date(year.parse().ok()?, month, day.parse().ok()?).ok()
}

fn weekday(text: &str) -> Option<Weekday> {
    Some(match text {
        "monday" => Weekday::Monday,
        "tuesday" => Weekday::Tuesday,
        "wednesday" => Weekday::Wednesday,
        "thursday" => Weekday::Thursday,
        "friday" => Weekday::Friday,
        "saturday" => Weekday::Saturday,
        "sunday" => Weekday::Sunday,
        _ => return None,
    })
}

fn read(code: &'static str, file: &str) -> Result<Country, String> {
    let file: File = serde_json::from_str(file).map_err(|error| error.to_string())?;
    let days = (file.days.into_iter())
        .map(|own| {
            let wrong = |what: &str| format!("{}: {what}", own.name);
            let on = match (&own.day, own.easter, &own.first, &own.dates) {
                (Some(day), None, None, None) => {
                    month_day(day).map(|(month, day)| On::Day(month, day))
                }
                (None, Some(days), None, None) => Some(On::Easter(days)),
                (None, None, Some(first), None) => weekday(&first.weekday)
                    .zip(month_day(&first.from))
                    .map(|(weekday, (month, day))| On::First(weekday, month, day)),
                (None, None, None, Some(dates)) => {
                    (dates.iter().map(|day| date(day)).collect::<Option<_>>()).map(On::Dates)
                }
                _ => return Err(wrong("needs one of day, easter, first and dates")),
            };
            if let Some(unknown) =
                (own.regions.iter()).find(|region| !file.regions.contains_key(*region))
            {
                return Err(wrong(&format!("there is no region {unknown}")));
            }
            Ok(Rule {
                on: on.ok_or_else(|| wrong("not a day; a day is written 12-31"))?,
                name: own.name,
                regions: own.regions,
                weekend: own.weekend,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(Country {
        code,
        regions: file.regions,
        days,
    })
}

/// Easter Sunday in the Gregorian calendar.
fn easter(year: i32) -> Option<Date> {
    let (a, b, c) = (year % 19, year / 100, year % 100);
    let h = (19 * a + b - b / 4 - (b - (b + 8) / 25 + 1) / 3 + 15) % 30;
    let l = (32 + 2 * (b % 4) + 2 * (c / 4) - h - c % 4) % 7;
    let m = (a + 11 * h + 22 * l) / 451;
    let days = h + l - 7 * m + 114;
    let month = Month::try_from(u8::try_from(days / 31).ok()?).ok()?;
    Date::from_calendar_date(year, month, u8::try_from(days % 31 + 1).ok()?).ok()
}

impl On {
    fn of(&self, year: i32) -> Vec<Date> {
        let day = |month, day| Date::from_calendar_date(year, month, day).ok();
        let one = match self {
            Self::Day(month, own) => day(*month, *own),
            Self::Easter(days) => easter(year).map(|own| own + Duration::days(*days)),
            Self::First(weekday, month, own) => day(*month, *own).map(|from| {
                let ahead = i64::from(weekday.number_days_from_monday())
                    - i64::from(from.weekday().number_days_from_monday());
                from + Duration::days(ahead.rem_euclid(7))
            }),
            Self::Dates(dates) => {
                return (dates.iter().copied().filter(|own| own.year() == year)).collect();
            }
        };
        one.into_iter().collect()
    }
}

fn weekend(day: Date) -> bool {
    matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday)
}

impl Country {
    /// The holidays of a year in every region, in order.
    #[must_use]
    pub fn days(&self, year: i32) -> Vec<Holiday> {
        let mut all: Vec<_> = (self.days.iter())
            .flat_map(|rule| {
                rule.on.of(year).into_iter().map(|day| Holiday {
                    day,
                    name: rule.name.clone(),
                    regions: rule.regions.clone(),
                })
            })
            .collect();
        let mut taken: BTreeSet<Date> = all.iter().map(|own| own.day).collect();
        for rule in (self.days.iter()).filter(|rule| rule.weekend == Some(Weekend::Next)) {
            for mut day in (rule.on.of(year).into_iter()).filter(|day| weekend(*day)) {
                while weekend(day) || taken.contains(&day) {
                    day += Duration::DAY;
                }
                taken.insert(day);
                all.push(Holiday {
                    day,
                    name: rule.name.clone(),
                    regions: rule.regions.clone(),
                });
            }
        }
        all.sort_by_key(|own| own.day);
        all
    }
}

/// Every country there is a file for.
#[must_use]
pub fn countries() -> &'static [Country] {
    &COUNTRIES
}

/// The country and the region of `DE-BW`; of `DE` the country alone.
#[must_use]
pub fn find(calendar: &str) -> Option<(&'static Country, Option<&str>)> {
    let (code, region) = match calendar.split_once('-') {
        Some((code, region)) => (code, Some(region)),
        None => (calendar, None),
    };
    let country = COUNTRIES.iter().find(|own| own.code == code)?;
    region
        .is_none_or(|own| country.regions.contains_key(own))
        .then_some((country, region))
}

/// The holidays of `DE-BW` in a year; of `DE` only those of the whole country. `None` for a
/// calendar nobody wrote.
#[must_use]
pub fn of(calendar: &str, year: i32) -> Option<Vec<Holiday>> {
    let (country, region) = find(calendar)?;
    let mut days = country.days(year);
    days.retain(|own| {
        own.regions.is_empty()
            || region.is_some_and(|region| own.regions.iter().any(|own| own == region))
    });
    Some(days)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn days(calendar: &str, year: i32) -> Vec<String> {
        (of(calendar, year).unwrap().iter())
            .map(|own| own.day.to_string()[5..].to_owned())
            .collect()
    }

    #[test]
    fn every_file_is_read_and_has_its_line() {
        for (code, file) in FILES {
            let country = read(code, file).unwrap_or_else(|why| panic!("{code}.json: {why}"));
            assert!(
                country.days(2027).len() > 5,
                "{code}.json has hardly any days"
            );
        }
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/holidays");
        let mut files: Vec<_> = (std::fs::read_dir(folder).unwrap())
            .filter_map(|own| own.unwrap().file_name().into_string().ok())
            .filter_map(|own| own.strip_suffix(".json").map(str::to_owned))
            .collect();
        files.sort();
        assert_eq!(
            files,
            FILES.map(|(code, _)| code),
            "a line in FILES is missing"
        );
    }

    #[test]
    fn a_region_has_its_own_days_on_top() {
        let country = [
            "01-01", "03-26", "03-29", "05-01", "05-06", "05-17", "10-03", "12-25", "12-26",
        ];
        assert_eq!(days("DE", 2027), country);
        let mut own: Vec<_> = country
            .into_iter()
            .chain(["01-06", "05-27", "11-01"])
            .collect();
        own.sort_unstable();
        assert_eq!(days("DE-BW", 2027), own);
        assert!(days("DE-SN", 2027).contains(&"11-17".to_owned()));
        assert!(of("DE-XX", 2027).is_none() && of("XX", 2027).is_none());
    }

    #[test]
    fn a_holiday_on_a_weekend_moves_where_the_country_says_so() {
        // Christmas 2027 is a Saturday: Monday and Tuesday are free instead.
        assert!(days("GB-ENG", 2027).ends_with(&["12-27".to_owned(), "12-28".to_owned()]));
        assert_eq!(days("GB-SCT", 2027)[..3], ["01-01", "01-02", "01-04"]);
        assert!(!days("DE", 2027).contains(&"12-27".to_owned()));
    }

    #[test]
    fn easter_is_found() {
        for (year, day) in [
            (2026, "2026-04-05"),
            (2027, "2027-03-28"),
            (2038, "2038-04-25"),
            (2049, "2049-04-18"),
        ] {
            assert_eq!(easter(year).unwrap().to_string(), day);
        }
    }

    #[test]
    fn a_mistake_in_a_file_is_named() {
        let why = |day: &str| read("XX", &format!("{{\"days\": [{day}]}}")).err().unwrap();
        assert!(why(r#"{"name": "A", "day": "13-01"}"#).contains("12-31"));
        assert!(why(r#"{"name": "A"}"#).contains("needs one of"));
        assert!(why(r#"{"name": "A", "easter": 1, "regions": ["BW"]}"#).contains("no region BW"));
        assert!(why(r#"{"name": "A", "ostern": 1}"#).contains("unknown field"));
    }
}
