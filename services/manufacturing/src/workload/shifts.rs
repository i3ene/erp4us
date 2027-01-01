//! When people work: a company names its shifts once, and a machine group says on which days it
//! works in which of them. Its hours follow from that, and a machine that stands still at night
//! costs nothing where nobody would have worked. Who works in which shift is not planned here.
use super::{Calendar, Exception, Group, Plant, date, decimal, text};
use nabs_values::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use time::{Date, Duration, OffsetDateTime, PrimitiveDateTime, Time};
use uuid::Uuid;

const MOST: usize = 10;
/// The minutes of a day.
const DAY: i64 = 24 * 60;
/// So many minutes two shifts may share, to hand over.
const HAND_OVER: i64 = 60;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Shift {
    #[serde(with = "uuid::serde::hyphenated")]
    id: Uuid,
    name: String,
    /// "06:00" by the clocks of the company.
    from: String,
    /// Not after `from`: it ends the next day.
    to: String,
    /// Taken off its hours; where in the shift the break lies is not known.
    #[serde(default)]
    break_minutes: u16,
}

/// The shifts from Monday to Sunday.
pub(super) type Week = [Vec<String>; 7];

fn minute(text: &str) -> Option<i64> {
    let (hours, minutes) = text.split_once(':')?;
    let two = |own: &str| own.len() == 2 && own.bytes().all(|own| own.is_ascii_digit());
    if !two(hours) || !two(minutes) {
        return None;
    }
    let (hours, minutes) = (hours.parse::<i64>().ok()?, minutes.parse::<i64>().ok()?);
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

impl Shift {
    /// The minutes from midnight at which it begins and ends; the end may lie in the next day.
    fn span(&self) -> Option<(i64, i64)> {
        let (from, to) = (minute(&self.from)?, minute(&self.to)?);
        match to - from {
            0 => None,
            1.. => Some((from, to)),
            _ => Some((from, to + DAY)),
        }
    }

    /// The minutes that people work in it.
    fn minutes(&self) -> Option<i64> {
        let (from, to) = self.span()?;
        Some(to - from - i64::from(self.break_minutes)).filter(|own| *own > 0)
    }

    /// The minutes two shifts share, around midnight too.
    fn shares(&self, other: &Self) -> i64 {
        let Some(((a, b), (c, d))) = self.span().zip(other.span()) else {
            return DAY;
        };
        [-DAY, 0, DAY]
            .iter()
            .map(|day| (b.min(d + day) - a.max(c + day)).max(0))
            .sum()
    }

    pub(super) fn told(&self) -> String {
        format!("{} {}-{}", self.name, self.from, self.to)
    }
}

/// The shifts with these ids; `None` when one is not known.
fn named<'a>(shifts: &'a [Shift], ids: &[String]) -> Option<Vec<&'a Shift>> {
    (ids.iter())
        .map(|id| shifts.iter().find(|own| own.id.to_string() == *id))
        .collect()
}

/// The minutes a machine is used in these shifts. What two of them share, to hand over, counts
/// once; the clock goes around, so the morning also shares with the night before.
fn worked(shifts: &[&Shift]) -> i64 {
    let inside = |at: i64| {
        (shifts.iter().filter_map(|own| own.span()))
            .any(|(from, to)| (at - from).rem_euclid(DAY) < to - from)
    };
    let clock: i64 = (0..DAY).map(|at| i64::from(inside(at))).sum();
    let breaks: i64 = (shifts.iter())
        .map(|own| i64::from(own.break_minutes))
        .sum();
    (clock - breaks).max(0)
}

/// The hours of a day with these shifts.
fn hours(shifts: &[Shift], ids: &[String]) -> Result<Decimal, &'static str> {
    const UNKNOWN: &str = "A machine group works in a shift the company does not have";
    let minutes = worked(&named(shifts, ids).ok_or(UNKNOWN)?);
    if ids.iter().collect::<HashSet<_>>().len() < ids.len() {
        return Err("A machine group works once a day in a shift");
    }
    decimal(minutes * 100 / 60).map_err(|_| UNKNOWN)
}

impl Plant {
    /// Checks the shifts, and works the hours out where a group or an exception names shifts.
    pub(super) fn settle(&mut self) -> Result<(), &'static str> {
        let shifts = &self.shifts;
        if shifts.len() > MOST {
            return Err("A company has at most 10 shifts");
        }
        if !(shifts.iter()).all(|own| !own.id.is_nil() && text(&own.name, 40)) {
            return Err("A shift needs a name of up to 40 characters");
        }
        if shifts.iter().any(|own| own.minutes().is_none()) {
            return Err(
                "A shift has a beginning and an end like 06:00 and is longer than its break",
            );
        }
        let ids: HashSet<_> = shifts.iter().map(|own| own.id).collect();
        let names: HashSet<_> = shifts.iter().map(|own| own.name.to_lowercase()).collect();
        if ids.len() < shifts.len() || names.len() < shifts.len() {
            return Err("Two shifts have the same name");
        }
        for group in &mut self.groups {
            if let Some(week) = &group.shifts {
                for (own, day) in week.iter().zip(&mut group.hours) {
                    *day = hours(shifts, own)?;
                }
            }
            for own in &mut group.exceptions {
                own.settle(shifts)?;
            }
        }
        Ok(())
    }
}

impl Exception {
    pub(super) fn settle(&mut self, shifts: &[Shift]) -> Result<(), &'static str> {
        if let Some(own) = &self.shifts {
            self.hours = hours(shifts, own)?;
        }
        Ok(())
    }
}

/// The time people work in a shift of one day.
struct Span {
    from: PrimitiveDateTime,
    to: PrimitiveDateTime,
    /// Without the break.
    seconds: i64,
}

/// The shifts a group works in on this day; `None` where only its hours are known.
fn spans(group: &Group, shifts: &[Shift], calendar: &Calendar, day: Date) -> Option<Vec<Span>> {
    let index = |day: Date| usize::from(day.weekday().number_days_from_monday());
    let closed = |day: Date| calendar.closed(day) || group.hours[index(day)].units() == 0;
    // The same exception as `Capacity::open` takes.
    let other = group.exceptions.iter().rev().find(|own| {
        let Some((from, through)) = date(&own.from).zip(date(&own.through)) else {
            return false;
        };
        (from..=through).contains(&day)
            && (!closed(day)
                || std::iter::successors(Some(from), |day| day.next_day())
                    .take_while(|day| *day <= through)
                    .take(7)
                    .all(closed))
    });
    let ids = match other {
        Some(own) => own.shifts.as_ref()?,
        None if calendar.closed(day) => return group.shifts.as_ref().map(|_| Vec::new()),
        None => &group.shifts.as_ref()?[index(day)],
    };
    let midnight = day.midnight();
    let mut own: Vec<_> = (named(shifts, ids)?.into_iter())
        .map(|own| Some((own.span()?, i64::from(own.break_minutes))))
        .collect::<Option<_>>()?;
    own.sort_unstable();
    // The time two shifts share belongs to the earlier one.
    let mut until = 0;
    let spans = own.into_iter().map(|((from, to), pause)| {
        let from = from.max(until);
        until = until.max(to);
        Span {
            from: midnight + Duration::minutes(from),
            to: midnight + Duration::minutes(to.max(from)),
            seconds: (to - from - pause).max(0) * 60,
        }
    });
    Some(spans.collect())
}

/// The clocks on the wall of the company.
fn wall(at: OffsetDateTime) -> PrimitiveDateTime {
    let local = nabs_company_day::local(at, Some("DE"));
    PrimitiveDateTime::new(local.date(), local.time())
}

/// What a standstill takes from a machine of the group, in seconds by day. One that goes on is
/// expected to last until the end of today.
pub(super) fn lost(
    group: &Group,
    shifts: &[Shift],
    calendar: &Calendar,
    (from, to): (OffsetDateTime, Option<OffsetDateTime>),
    today: Date,
) -> Vec<(Date, i64)> {
    let (from, to) = (wall(from), to.map(wall));
    // The night shift of the day before may still go on.
    let first = from.date() - Duration::DAY;
    let last = to.map_or(today, PrimitiveDateTime::date);
    std::iter::successors(Some(first), |day| day.next_day())
        .take_while(|day| *day <= last)
        .filter_map(|day| {
            let shared = |start: PrimitiveDateTime, end: PrimitiveDateTime| {
                (to.map_or(end, |to| to.min(end)) - from.max(start)).whole_seconds()
            };
            let seconds = match spans(group, shifts, calendar, day) {
                Some(spans) => (spans.iter())
                    .map(|own| shared(own.from, own.to).clamp(0, own.seconds))
                    .sum(),
                // Nobody knows when they work, so all of today is missing.
                None if to.is_none() && day == today => DAY * 60,
                None => {
                    let start = day.midnight();
                    shared(start, start + Duration::DAY).max(0)
                }
            };
            (seconds > 0).then_some((day, seconds))
        })
        .collect()
}

/// The day whose shift this moment belongs to: at 1:30 in a night shift, the evening before.
pub(super) fn day(
    group: &Group,
    shifts: &[Shift],
    calendar: &Calendar,
    at: OffsetDateTime,
) -> Date {
    let at = wall(at);
    let before = at.date() - Duration::DAY;
    let within = |day| {
        spans(group, shifts, calendar, day)
            .is_some_and(|spans| spans.iter().any(|own| (own.from..own.to).contains(&at)))
    };
    if at.time() != Time::MIDNIGHT && !within(at.date()) && within(before) {
        before
    } else {
        at.date()
    }
}

/// The day of the group with the most hours, as a pattern for more of them.
pub(super) fn pattern(group: &Group) -> Option<&Vec<String>> {
    let week = group.shifts.as_ref()?;
    (week.iter().zip(&group.hours))
        .filter(|(own, _)| !own.is_empty())
        .max_by_key(|(_, hours)| super::hundredths(hours, super::DAY))
        .map(|(own, _)| own)
}

/// The shift that would come next after these, if the company has one.
pub(super) fn next<'a>(shifts: &'a [Shift], used: &[String]) -> Option<&'a Shift> {
    let used = named(shifts, used)?;
    (shifts.iter())
        .filter(|own| used.iter().all(|used| used.id != own.id))
        .filter(|own| used.iter().all(|used| used.shares(own) <= HAND_OVER))
        .min_by_key(|own| {
            let start = |own: &Shift| own.span().map_or(0, |(from, _)| from);
            (used.iter())
                .map(|used| (start(own) - start(used)).rem_euclid(DAY))
                .min()
        })
}

impl Shift {
    pub(super) fn id(&self) -> String {
        self.id.to_string()
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }
}

/// "Mon-Thu Early 06:00-14:00, Late 14:00-22:00; Fri Early 06:00-14:00", for the assistant.
pub(super) fn told(shifts: &[Shift], week: &Week) -> String {
    const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let mut parts: Vec<(usize, usize, &Vec<String>)> = Vec::new();
    for (index, own) in week.iter().enumerate() {
        match parts.last_mut() {
            Some((_, last, same)) if *same == own => *last = index,
            _ => parts.push((index, index, own)),
        }
    }
    (parts.into_iter())
        .filter(|(_, _, own)| !own.is_empty())
        .map(|(first, last, own)| {
            let names: Vec<_> = (named(shifts, own).unwrap_or_default().into_iter())
                .map(Shift::told)
                .collect();
            let days = if first == last {
                DAYS[first].to_owned()
            } else {
                format!("{}-{}", DAYS[first], DAYS[last])
            };
            format!("{days} {}", names.join(", "))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use time::{Month::January, format_description::well_known::Rfc3339};

    const EARLY: &str = "00000000-0000-4000-8000-000000000001";
    const LATE: &str = "00000000-0000-4000-8000-000000000002";
    const NIGHT: &str = "00000000-0000-4000-8000-000000000003";

    fn plant(week: &serde_json::Value, exceptions: &serde_json::Value) -> Plant {
        serde_json::from_value(json!({
            "gap_days": 2,
            "shifts": [
                {"id": EARLY, "name": "Early", "from": "06:00", "to": "14:00", "break_minutes": 30},
                {"id": LATE, "name": "Late", "from": "14:00", "to": "21:00"},
                {"id": NIGHT, "name": "Night", "from": "22:00", "to": "06:00", "break_minutes": 30},
            ],
            "groups": [{"id": NIGHT, "name": "Lathes", "machines": 1, "shifts": week,
                        "exceptions": exceptions}],
        }))
        .unwrap()
    }

    fn settled(week: &serde_json::Value, exceptions: &serde_json::Value) -> Plant {
        let mut own = plant(week, exceptions);
        own.settle().unwrap();
        own
    }

    fn weekdays(own: &[&str]) -> serde_json::Value {
        json!([own, own, own, own, own, [], []])
    }

    /// January 2027; the 5th is a Tuesday, and the company is an hour ahead of UTC.
    fn day(own: u8) -> Date {
        Date::from_calendar_date(2027, January, own).unwrap()
    }

    fn at(text: &str) -> OffsetDateTime {
        OffsetDateTime::parse(&format!("2027-01-{text}:00+01:00"), &Rfc3339).unwrap()
    }

    fn missing(plant: &Plant, from: &str, to: Option<&str>) -> Vec<(u8, f64)> {
        #[allow(clippy::cast_precision_loss)]
        lost(
            &plant.groups[0],
            &plant.shifts,
            &plant.holidays.calendar(day(5)),
            (at(from), to.map(at)),
            day(5),
        )
        .into_iter()
        .map(|(day, seconds)| (day.day(), seconds as f64 / 3600.0))
        .collect()
    }

    #[test]
    fn the_hours_follow_from_the_shifts() {
        let own = settled(
            &weekdays(&[EARLY, LATE]),
            &json!([{"from": "2027-01-09", "through": "2027-01-09", "shifts": [EARLY]}]),
        );
        let hours = own.groups[0].hours.map(|own| own.to_string());
        assert_eq!(hours, ["14.5", "14.5", "14.5", "14.5", "14.5", "0", "0"]);
        assert_eq!(own.groups[0].exceptions[0].hours.to_string(), "7.5");
        assert_eq!(
            told(&own.shifts, own.groups[0].shifts.as_ref().unwrap()),
            "Mon-Fri Early 06:00-14:00, Late 14:00-21:00"
        );
        // What is read can be written again.
        let again = serde_json::from_value::<Plant>(serde_json::to_value(&own).unwrap());
        assert_eq!(again.unwrap(), own);
    }

    #[test]
    fn a_standstill_counts_where_people_work() {
        let own = settled(&weekdays(&[EARLY, LATE]), &json!([]));
        assert_eq!(missing(&own, "05T02:00", Some("05T04:00")), []);
        assert_eq!(
            missing(&own, "04T10:12", Some("05T07:00")),
            [(4, 10.8), (5, 1.0)]
        );
        assert_eq!(missing(&own, "05T10:12", None), [(5, 10.8)]);
        // A whole shift is not longer than its hours, and nobody works on Sunday.
        assert_eq!(missing(&own, "05T05:00", Some("05T14:00")), [(5, 7.5)]);
        assert_eq!(missing(&own, "03T05:00", Some("04T07:00")), [(4, 1.0)]);
        // Nor on a holiday.
        let mut own = own;
        own.holidays = serde_json::from_value(json!({"closed": [
            {"name": "Holiday", "from": "2027-01-04", "through": "2027-01-04"}]}))
        .unwrap();
        assert_eq!(missing(&own, "04T10:12", Some("05T07:00")), [(5, 1.0)]);
    }

    #[test]
    fn what_two_shifts_share_counts_once() {
        let with = |times: [(&str, &str); 3], used: &[&str]| {
            let mut own = plant(&weekdays(used), &json!([]));
            for (own, (from, to)) in own.shifts.iter_mut().zip(times) {
                (own.from, own.to, own.break_minutes) = (from.into(), to.into(), 0);
            }
            own.settle().unwrap();
            own
        };
        let own = with(
            [("06:00", "14:00"), ("08:00", "16:00"), ("22:00", "06:00")],
            &[EARLY, LATE],
        );
        assert_eq!(own.groups[0].hours[0].to_string(), "10");
        assert_eq!(missing(&own, "05T09:00", Some("05T15:00")), [(5, 6.0)]);
        // A quarter of an hour to hand over, around the clock.
        let own = with(
            [("06:00", "14:15"), ("14:00", "22:15"), ("22:00", "06:15")],
            &[EARLY, LATE, NIGHT],
        );
        assert_eq!(own.groups[0].hours[0].to_string(), "24");
    }

    #[test]
    fn a_night_shift_belongs_to_the_evening() {
        let own = settled(&weekdays(&[NIGHT]), &json!([]));
        assert_eq!(missing(&own, "05T01:00", Some("05T03:00")), [(4, 2.0)]);
        assert_eq!(missing(&own, "02T01:00", Some("02T03:00")), [(1, 2.0)]);
        let of =
            |time| super::day(&own.groups[0], &own.shifts, &Calendar::default(), at(time)).day();
        assert_eq!([of("05T01:30"), of("05T07:00"), of("05T23:00")], [4, 5, 5]);
    }

    #[test]
    fn without_shifts_the_day_counts() {
        let own: Plant = serde_json::from_value(json!({"gap_days": 2, "groups": [
            {"id": NIGHT, "name": "Lathes", "machines": 1,
             "hours": ["15", "15", "15", "15", "15", "0", "0"]}]}))
        .unwrap();
        assert_eq!(
            missing(&own, "04T10:12", Some("05T07:00")),
            [(4, 13.8), (5, 7.0)]
        );
        assert_eq!(missing(&own, "04T22:00", None), [(4, 2.0), (5, 24.0)]);
        // Hours for a while say nothing about when, not even with shifts.
        let own = settled(
            &weekdays(&[EARLY]),
            &json!([{"from": "2027-01-05", "through": "2027-01-05", "hours": "4"}]),
        );
        assert_eq!(missing(&own, "05T02:00", Some("05T04:00")), [(5, 2.0)]);
    }

    #[test]
    fn wrong_shifts_are_refused() {
        let wrong = |change: &dyn Fn(&mut Plant)| {
            let mut own = plant(&weekdays(&[EARLY]), &json!([]));
            change(&mut own);
            own.settle().unwrap_err()
        };
        wrong(&|own| own.shifts[0].from = "6:00".into());
        wrong(&|own| own.shifts[0].to = "24:00".into());
        wrong(&|own| own.shifts[0].to = "06:00".into());
        wrong(&|own| own.shifts[0].break_minutes = 480);
        wrong(&|own| own.shifts[1].name = "early".into());
        wrong(&|own| own.shifts = Vec::new());
        wrong(&|own| own.groups[0].shifts.as_mut().unwrap()[0].push(EARLY.into()));
        let neither = json!({"id": NIGHT, "name": "Lathes", "machines": 1});
        assert!(serde_json::from_value::<Group>(neither).is_err());
    }

    #[test]
    fn the_next_shift_follows_the_last_one() {
        let own = plant(&weekdays(&[EARLY]), &json!([]));
        let next = |used: &[&str]| {
            let used: Vec<_> = used.iter().map(|own| (*own).to_owned()).collect();
            next(&own.shifts, &used).map(|own| own.name.clone())
        };
        assert_eq!(next(&[EARLY]).as_deref(), Some("Late"));
        assert_eq!(next(&[EARLY, LATE]).as_deref(), Some("Night"));
        assert_eq!(next(&[EARLY, LATE, NIGHT]), None);
    }
}
