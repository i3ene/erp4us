//! Working time on an order: who worked how long on which line, and when. It says what the work
//! took; what the customer pays stays the quantity on the order.
use crate::{READ, Sales, command_rejection, named_scope, order::SERVICE_DONE, scope, storage};
use crate::{
    domain::{HOURS, parse_date, valid_line_quantity},
    store::working_time::Recorded,
};
use axum::{
    Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    routing::{delete, get},
};
use nabs_identity::NamedScope;
use nabs_values::{Decimal, Quantity, ValueError};
use serde::{Deserialize, Serialize};
use time::{Date, OffsetDateTime};
use uuid::Uuid;

/// One entry is the work of one person on one day.
const MAX_HOURS: i128 = 24;

pub(crate) fn router() -> Router<Sales> {
    Router::new()
        .route("/v1/sales/orders/{id}/working-time", get(list).post(record))
        .route(
            "/v1/sales/orders/{id}/working-time/{entry_id}",
            delete(remove),
        )
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Work {
    #[serde(with = "uuid::serde::hyphenated")]
    pub id: Uuid,
    #[serde(with = "uuid::serde::hyphenated")]
    pub line_id: Uuid,
    pub hours: Quantity,
    pub worked_on: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Work {
    fn valid(&self, today: Date) -> bool {
        !self.id.is_nil()
            && !self.line_id.is_nil()
            && self.hours.unit.as_str() == HOURS
            && valid_line_quantity(&self.hours)
            && Decimal::new(MAX_HOURS, 0).is_ok_and(|max| self.hours.value <= max)
            // Tomorrow in UTC is already today further east.
            && parse_date(&self.worked_on)
                .is_some_and(|day| day <= today.next_day().unwrap_or(today))
            && self.note.as_deref().is_none_or(|note| {
                note.trim() == note
                    && (1..=500).contains(&note.chars().count())
                    && !note.chars().any(char::is_control)
            })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Entry {
    #[serde(flatten)]
    pub work: Work,
    #[serde(with = "uuid::serde::hyphenated")]
    pub worked_by: Uuid,
    /// The person's display name from the token at the time, when it had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worked_by_name: Option<String>,
    pub recorded_at: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct LineHours {
    #[serde(with = "uuid::serde::hyphenated")]
    line_id: Uuid,
    hours: Quantity,
}

#[derive(Serialize)]
struct WorkingTime {
    total: Quantity,
    lines: Vec<LineHours>,
    items: Vec<Entry>,
}

impl WorkingTime {
    fn of(items: Vec<Entry>) -> Result<Self, ValueError> {
        let mut total = Quantity::parse("0", HOURS)?;
        let mut lines: Vec<LineHours> = Vec::new();
        for Work { line_id, hours, .. } in items.iter().map(|entry| &entry.work) {
            total = total.checked_add(hours)?;
            match lines.iter_mut().find(|line| line.line_id == *line_id) {
                Some(line) => line.hours = line.hours.checked_add(hours)?,
                None => lines.push(LineHours {
                    line_id: *line_id,
                    hours: hours.clone(),
                }),
            }
        }
        Ok(Self {
            total,
            lines,
            items,
        })
    }
}

async fn list(
    State(app): State<Sales>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<WorkingTime>, StatusCode> {
    let scope = scope(&app.auth, &headers, READ)?;
    if id.is_nil() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let entries = app
        .orders
        .working_time(scope, id)
        .await
        .map_err(storage)?
        .ok_or(StatusCode::NOT_FOUND)?;
    WorkingTime::of(entries)
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

/// Records the caller's own work. The same request again returns the entry it made.
async fn record(
    State(app): State<Sales>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    input: Result<Json<Work>, JsonRejection>,
) -> Result<(StatusCode, Json<Entry>), StatusCode> {
    let NamedScope { scope, actor_name } = named_scope(&app.auth, &headers, SERVICE_DONE)?;
    let Json(work) = input.map_err(command_rejection)?;
    if id.is_nil() {
        return Err(StatusCode::BAD_REQUEST);
    }
    if !work.valid(OffsetDateTime::now_utc().date()) {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    match app
        .orders
        .record_work((scope, actor_name), id, work)
        .await
        .map_err(storage)?
    {
        Recorded::Created(entry) => Ok((StatusCode::CREATED, Json(entry))),
        Recorded::Before(entry) => Ok((StatusCode::OK, Json(entry))),
        Recorded::Missing => Err(StatusCode::NOT_FOUND),
        Recorded::Conflict => Err(StatusCode::CONFLICT),
        Recorded::Rejected => Err(StatusCode::UNPROCESSABLE_ENTITY),
    }
}

/// Takes back a wrong entry. Doing it again changes nothing.
async fn remove(
    State(app): State<Sales>,
    headers: HeaderMap,
    Path((id, entry_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, StatusCode> {
    let scope = scope(&app.auth, &headers, SERVICE_DONE)?;
    if id.is_nil() || entry_id.is_nil() {
        return Err(StatusCode::BAD_REQUEST);
    }
    app.orders
        .remove_work(scope, id, entry_id)
        .await
        .map_err(storage)?
        .then_some(StatusCode::NO_CONTENT)
        .ok_or(StatusCode::NOT_FOUND)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use time::macros::date;

    fn work(id: u128, line: u128, changes: Value) -> Work {
        let mut body = json!({"id": Uuid::from_u128(id), "line_id": Uuid::from_u128(line),
            "hours": {"value": "2.5", "unit": "H"}, "worked_on": "2026-12-22"});
        body.as_object_mut()
            .unwrap()
            .extend(changes.as_object().unwrap().clone());
        serde_json::from_value(body).unwrap()
    }

    #[test]
    fn work_names_a_day_that_was_and_at_most_a_whole_day_of_hours() {
        let today = date!(2026 - 12 - 23);
        let hours = |value: &str, unit: &str| json!({"hours": {"value": value, "unit": unit}});
        for good in [
            json!({}),
            json!({"note": "Belt adjusted", "worked_on": "2026-12-24"}),
            hours("24", "H"),
            hours("0.25", "H"),
        ] {
            assert!(work(1, 2, good.clone()).valid(today), "{good}");
        }
        for bad in [
            hours("0", "H"),
            hours("24.5", "H"),
            hours("0.125", "H"),
            hours("1", "EA"),
            json!({"worked_on": "2026-12-25"}),
            json!({"worked_on": "22.12.2026"}),
            json!({"note": ""}),
            json!({"note": " Belt"}),
            json!({"note": "x".repeat(501)}),
        ] {
            assert!(!work(1, 2, bad.clone()).valid(today), "{bad}");
        }
    }

    #[test]
    fn the_hours_add_up_per_line_and_in_total() {
        let entry = |id, line, hours: &str| Entry {
            work: work(id, line, json!({"hours": {"value": hours, "unit": "H"}})),
            worked_by: Uuid::from_u128(9),
            worked_by_name: None,
            recorded_at: String::new(),
        };
        let time = WorkingTime::of(vec![
            entry(1, 7, "2.5"),
            entry(2, 8, "1"),
            entry(3, 7, "0.75"),
        ])
        .unwrap();
        let hours = |value| Quantity::parse(value, HOURS).unwrap();
        assert_eq!(time.total, hours("4.25"));
        assert_eq!(
            time.lines,
            [(7, "3.25"), (8, "1")].map(|(line, value)| LineHours {
                line_id: Uuid::from_u128(line),
                hours: hours(value),
            })
        );
        assert_eq!(WorkingTime::of(vec![]).unwrap().total, hours("0"));
    }
}
