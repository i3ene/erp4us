//! The days on which the whole company is closed: the public holidays of its country and region,
//! which are worked out, and its own ones such as the company holidays. Nobody lists them per
//! machine group; a group that works on such a day all the same says so in its other hours.
use std::{collections::BTreeMap, sync::Arc};

use axum::{Json, http::HeaderMap};
use nabs_company_day::holidays as public;
use serde::{Deserialize, Serialize};
use time::{Date, Duration};

use super::{App, READ, Reply, SETTINGS, State, date, text};
use crate::structure;

const MOST: usize = 50;
/// The years before and after this one that are worked out; nothing is planned further ahead.
const YEARS: std::ops::RangeInclusive<i32> = -2..=5;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Holidays {
    /// The public holidays by country and region, such as `DE-BW`; absent for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    calendar: Option<String>,
    /// The company's own days.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    closed: Vec<Closed>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
struct Closed {
    name: String,
    from: String,
    through: String,
}

/// A day the company is closed, for whoever reads the plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Free {
    pub(crate) day: String,
    pub(crate) name: String,
}

/// The days the company is closed, by name.
#[derive(Clone, Debug, Default)]
pub(crate) struct Calendar(Arc<BTreeMap<Date, String>>);

impl Calendar {
    pub(crate) fn closed(&self, day: Date) -> bool {
        self.0.contains_key(&day)
    }

    /// From a day through a day.
    pub(super) fn between(&self, from: Date, through: Date) -> Vec<Free> {
        (self.0.range(from..=through))
            .map(|(day, name)| Free {
                day: day.to_string(),
                name: name.clone(),
            })
            .collect()
    }

    #[cfg(test)]
    pub(super) fn of(days: &[Date]) -> Self {
        Self(Arc::new(
            days.iter().map(|day| (*day, String::new())).collect(),
        ))
    }
}

impl Holidays {
    pub(super) fn none(&self) -> bool {
        *self == Self::default()
    }

    pub(super) fn problem(&self) -> Option<&'static str> {
        if (self.calendar.as_deref()).is_some_and(|own| public::find(own).is_none()) {
            return Some("There are no public holidays for this country or region");
        }
        let valid = |own: &Closed| {
            let days = date(&own.from).zip(date(&own.through));
            days.is_some_and(|(from, through)| from <= through) && text(&own.name, 60)
        };
        (self.closed.len() > MOST || !self.closed.iter().all(valid))
            .then_some("Up to 50 periods the company is closed have a name, a first and a last day")
    }

    pub(super) fn calendar(&self, today: Date) -> Calendar {
        let years = YEARS.start() + today.year()..=YEARS.end() + today.year();
        let mut days = BTreeMap::new();
        for own in &self.closed {
            let Some((from, through)) = date(&own.from).zip(date(&own.through)) else {
                continue;
            };
            let mut day = Some(from);
            while let Some(own_day) =
                day.filter(|day| *day <= through && day.year() <= *years.end())
            {
                days.insert(own_day, own.name.clone());
                day = own_day.next_day();
            }
        }
        // A public holiday within the company holidays keeps its name.
        for year in years {
            let public = (self.calendar.as_deref()).and_then(|own| public::of(own, year));
            days.extend(public.into_iter().flatten().map(|own| (own.day, own.name)));
        }
        Calendar(Arc::new(days))
    }
}

/// A country there are public holidays for, and its days of the next twelve months.
#[derive(Serialize)]
pub(super) struct Country {
    code: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    regions: Vec<Region>,
    days: Vec<Day>,
}

#[derive(Serialize)]
struct Region {
    code: &'static str,
    name: &'static str,
}

#[derive(Serialize)]
struct Day {
    day: String,
    name: String,
    /// Only there; absent where the whole country has it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    regions: Vec<String>,
}

#[derive(Serialize)]
pub(super) struct Countries {
    countries: Vec<Country>,
}

fn countries(today: Date) -> Countries {
    let next = today + Duration::days(365);
    let country = |own: &'static public::Country| Country {
        code: own.code,
        regions: (own.regions.iter())
            .map(|(code, name)| Region { code, name })
            .collect(),
        days: (today.year()..=next.year())
            .flat_map(|year| own.days(year))
            .filter(|own| (today..next).contains(&own.day))
            .map(|own| Day {
                day: own.day.to_string(),
                name: own.name,
                regions: own.regions,
            })
            .collect(),
    };
    Countries {
        countries: public::countries().iter().map(country).collect(),
    }
}

pub(super) async fn list(State(app): State<App>, headers: HeaderMap) -> Reply<Json<Countries>> {
    structure::require(&app, &headers, READ)
        .or_else(|_| structure::require(&app, &headers, SETTINGS))?;
    Ok(Json(countries(nabs_company_day::today())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use time::Month;

    #[test]
    fn the_company_is_closed_on_public_holidays_and_its_own_days() {
        let own: Holidays = serde_json::from_value(json!({"calendar": "DE-BW", "closed": [
            {"name": "Company holidays", "from": "2026-12-24", "through": "2027-01-08"}]}))
        .unwrap();
        assert_eq!(own.problem(), None);
        let day = |month, day| Date::from_calendar_date(2027, month, day).unwrap();
        let calendar = own.calendar(day(Month::January, 1));
        let told = |from, through| {
            (calendar.between(from, through).into_iter())
                .map(|own| own.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            told(day(Month::January, 5), day(Month::January, 9)),
            [
                "Company holidays",
                "Heilige Drei Könige",
                "Company holidays",
                "Company holidays"
            ]
        );
        assert_eq!(
            told(day(Month::May, 27), day(Month::May, 27)),
            ["Fronleichnam"]
        );
        assert!(
            !Holidays::default()
                .calendar(day(Month::May, 1))
                .closed(day(Month::May, 1))
        );
    }

    #[test]
    fn what_nobody_knows_is_refused() {
        let problem = |own: serde_json::Value| {
            (serde_json::from_value::<Holidays>(own).unwrap().problem()).is_some()
        };
        assert!(problem(json!({"calendar": "DE-XX"})));
        assert!(problem(json!({"calendar": "de"})));
        assert!(problem(
            json!({"closed": [{"name": "", "from": "2027-01-01", "through": "2027-01-01"}]})
        ));
        assert!(problem(
            json!({"closed": [{"name": "A", "from": "2027-01-02", "through": "2027-01-01"}]})
        ));
        assert!(!problem(json!({"calendar": "AT"})));
    }

    #[test]
    fn the_list_of_countries_shows_the_next_year() {
        let today = Date::from_calendar_date(2027, Month::January, 2).unwrap();
        let listed = serde_json::to_value(countries(today)).unwrap();
        let germany = (listed["countries"].as_array().unwrap().iter())
            .find(|own| own["code"] == "DE")
            .unwrap();
        assert_eq!(
            germany["regions"][2],
            json!({"code": "BW", "name": "Baden-Württemberg"})
        );
        assert_eq!(
            germany["days"][0],
            json!({"day": "2027-01-06", "name": "Heilige Drei Könige", "regions": ["BW", "BY", "ST"]})
        );
        assert_eq!(
            germany["days"].as_array().unwrap().last().unwrap()["day"],
            "2028-01-01"
        );
    }
}
