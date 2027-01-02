//! "Umsatz 2026", "Wie hoch war der Umsatz im Dezember?": what was invoiced in a month or year.
use super::{
    lookup::{PERIODS, covered, money, month},
    process::Language,
};
use nabs_assistant_tools::Table;
use serde_json::{Value, json};
use time::{Date, Month};

/// The period as arguments of the tool. A month without a year is the latest one.
pub(super) fn recognize(text: &str, today: Date) -> Option<(Value, Language)> {
    const FILLERS: &[&str] = &[
        "wie", "hoch", "viel", "ist", "war", "der", "unser", "unseren", "haben", "hatten", "wir",
        "gemacht", "im", "in", "jahr", "für", "what", "is", "was", "the", "our", "how", "much",
        "did", "we", "make", "have", "of", "for",
    ];
    const REVENUE: &[&str] = &["umsatz", "nettoumsatz", "revenue"];
    let word = text.split(' ').find(|word| REVENUE.contains(word))?;
    let language = if word == "revenue" {
        Language::English
    } else {
        Language::German
    };
    let rest = |text: &str| {
        let words = text.split_whitespace();
        let words = words.filter(|word| !REVENUE.contains(word) && !FILLERS.contains(word));
        words.collect::<Vec<_>>().join(" ")
    };
    if let Some((name, key)) = PERIODS.iter().find(|(name, _)| text.contains(name)) {
        let only = rest(&text.replacen(name, "", 1)).is_empty();
        return only.then(|| (json!({"period": key}), language));
    }
    let asked = rest(text);
    let year = |text: &str| {
        (text.len() == 4)
            .then(|| text.parse::<u16>().ok())
            .flatten()
    };
    let first = |year: i32, month: Month| Date::from_calendar_date(year, month, 1).ok();
    let (from, next) = if let Some(year) = year(&asked) {
        let year = i32::from(year);
        (
            first(year, Month::January)?,
            first(year + 1, Month::January)?,
        )
    } else {
        let (number, year) = month(&asked)?;
        let month = Month::try_from(number).ok()?;
        let this = today.year() - i32::from(month as u8 > today.month() as u8);
        let from = first(year.map_or(this, i32::from), month)?;
        let after = from.year() + i32::from(month == Month::December);
        (from, first(after, month.next())?)
    };
    let mut until = next.previous_day()?;
    if from <= today {
        until = until.min(today);
    }
    Some((
        json!({"from": from.to_string(), "until": until.to_string()}),
        language,
    ))
}

/// `None` if the owner did not add it up.
pub(super) fn text(table: &Table, english: bool) -> Option<String> {
    let days = covered(table, english);
    if table.rows.is_empty() {
        return Some(if english {
            format!("Nothing was invoiced {days}.")
        } else {
            format!("Es wurde {days} nichts in Rechnung gestellt.")
        });
    }
    let revenue = money(&table.sums.first()?.sum, english);
    Some(if english {
        format!("Net revenue {days} (invoices issued, less cancelled ones): {revenue}.")
    } else {
        format!("Nettoumsatz {days} (ausgestellte Rechnungen abzüglich Stornos): {revenue}.")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_period_is_a_month_or_a_year() {
        let today = Date::from_calendar_date(2027, Month::January, 2).unwrap();
        let asked = |text: &str| recognize(text, today).map(|(period, _)| period);
        let days = |from: &str, until: &str| Some(json!({"from": from, "until": until}));
        assert_eq!(asked("umsatz 2026"), days("2026-01-01", "2026-12-31"));
        assert_eq!(
            asked("wie hoch war der umsatz im jahr 2026"),
            days("2026-01-01", "2026-12-31")
        );
        assert_eq!(asked("umsatz 2027"), days("2027-01-01", "2027-01-02"));
        assert_eq!(asked("revenue 2028"), days("2028-01-01", "2028-12-31"));
        assert_eq!(
            asked("umsatz im dezember"),
            days("2026-12-01", "2026-12-31")
        );
        assert_eq!(asked("umsatz im januar"), days("2027-01-01", "2027-01-02"));
        assert_eq!(
            asked("what was our revenue in february 2024"),
            days("2024-02-01", "2024-02-29")
        );
        assert_eq!(
            asked("wie viel umsatz haben wir letztes jahr gemacht"),
            Some(json!({"period": "last_year"}))
        );
        assert_eq!(
            asked("umsatz letzten monat"),
            Some(json!({"period": "last_month"}))
        );
        for other in [
            "umsatz",
            "umsatz mit zarwenko 2026",
            "umsatz seit 2024",
            "angebote 2026",
        ] {
            assert_eq!(asked(other), None, "{other}");
        }
    }
}
