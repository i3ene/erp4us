//! What single machines report: they set up or run for a step of an order, or stand still, from
//! when to when.
//! It is the time of the machine, not of a person, so nobody's working time changes and one
//! access can report for a whole workshop. Planning stays with the machine groups.
use super::{
    Company, Group, Step, change_step, changed, invalid, now, reporter, saved_groups, steps_of,
    text,
};
use crate::{
    App,
    structure::{self, Api, Reply},
};
use axum::{
    Json,
    extract::{Path, Request, State},
    http::{HeaderMap, StatusCode, Uri},
};
use futures_util::TryStreamExt;
use mongodb::{
    ClientSession, Collection, IndexModel,
    bson::{Document, doc},
};
use nabs_identity::{NamedScope, Scope};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    time::Duration as Wait,
};
use time::{
    Date, Duration, OffsetDateTime, Time, UtcOffset, format_description::well_known::Rfc3339,
};
use uuid::Uuid;

/// A report may come late, but not from another time.
const KEPT: Duration = Duration::days(366);
/// The clock of a machine may be a little fast.
const AHEAD: Duration = Duration::minutes(5);
const MOST_CHANGES: usize = 100;
const MOST_LISTED: i64 = 500;
const MOST_PIECES: u32 = 10_000_000;
const WRITING: Wait = Wait::from_secs(10);

/// One machine of a group, as far as the company names them.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Unit {
    #[serde(with = "uuid::serde::hyphenated")]
    pub id: Uuid,
    pub name: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Setup,
    Run,
    /// It works on nothing, for the reason it gives.
    Standstill,
}

/// The step of an order that the machine works on.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
struct At {
    #[serde(with = "uuid::serde::hyphenated")]
    order_id: Uuid,
    #[serde(with = "uuid::serde::hyphenated")]
    step_id: Uuid,
}

/// What is reported. The times are in UTC and whole seconds, so their texts sort by time.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
struct Put {
    #[serde(with = "uuid::serde::hyphenated")]
    machine_id: Uuid,
    kind: Kind,
    from: String,
    /// Absent while it goes on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to: Option<String>,
    /// Absent when it stands still.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    step: Option<At>,
    /// Why it stands still.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    /// Pieces, of a run only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    good: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scrap: Option<u32>,
}

/// What a report said before somebody corrected it.
#[derive(Clone, Debug, Deserialize, Serialize)]
struct Change {
    at: String,
    by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by_name: Option<String>,
    before: Put,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Report {
    id: String,
    #[serde(flatten)]
    own: Put,
    updated_at: String,
    by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    changes: Vec<Change>,
}

/// A report as it is stored, with what it is found and summed by.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Saved {
    #[serde(rename = "_id")]
    key: String,
    #[serde(flatten)]
    company: Company,
    /// Absent while it goes on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seconds: Option<i64>,
    #[serde(flatten)]
    report: Report,
}

/// The time of the machines on one step so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub(super) struct Spent {
    setup_minutes: i64,
    run_minutes: i64,
    good: i64,
    scrap: i64,
    /// A machine works on it now.
    running: bool,
}

/// By order and step.
pub(super) type Times = HashMap<(String, String), Spent>;

/// What a machine does now.
#[derive(Clone, Debug, Serialize)]
pub(super) struct Running {
    report_id: String,
    kind: Kind,
    since: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    step: Option<At>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

#[derive(Serialize)]
pub(super) struct UnitView {
    #[serde(with = "uuid::serde::hyphenated")]
    id: Uuid,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    now: Option<Running>,
}

/// What the machines reported, for one look at the workload.
#[derive(Clone, Default)]
pub(super) struct Seen {
    pub times: Times,
    /// By machine.
    running: HashMap<Uuid, Running>,
    /// The seconds that machines stood still, by machine and day.
    pub stood: HashMap<Uuid, BTreeMap<Date, i64>>,
}

impl Seen {
    pub(super) fn units(&self, group: &Group) -> Vec<UnitView> {
        (group.units.iter())
            .map(|unit| UnitView {
                id: unit.id,
                name: unit.name.clone(),
                now: self.running.get(&unit.id).cloned(),
            })
            .collect()
    }

    /// What standing still took from the group, in hundredths of an hour: one entry for each
    /// machine and day.
    pub(super) fn stopped(&self, group: &Group) -> Vec<(Date, i64)> {
        (group.units.iter())
            .filter_map(|unit| self.stood.get(&unit.id))
            .flatten()
            .map(|(day, seconds)| (*day, (seconds + 18) / 36))
            .collect()
    }

    /// "Lathe 1 since 2027-01-04 10:12: Spindle"
    pub(super) fn standing(&self, group: &Group) -> Vec<String> {
        (group.units.iter())
            .filter_map(|unit| {
                let now = self.running.get(&unit.id)?;
                let reason = now.reason.as_ref()?;
                let since = nabs_company_day::local(read_time(&now.since)?, Some("DE"));
                let (day, hour, minute) = (since.date(), since.hour(), since.minute());
                Some(format!(
                    "{} since {day} {hour:02}:{minute:02}: {reason}",
                    unit.name
                ))
            })
            .collect()
    }

    pub(super) fn spent(&self, order: Uuid, step: Uuid) -> Option<Spent> {
        (self.times.get(&(order.to_string(), step.to_string()))).copied()
    }
}

fn read_time(text: &str) -> Option<OffsetDateTime> {
    let time = OffsetDateTime::parse(text, &Rfc3339).ok()?;
    time.to_offset(UtcOffset::UTC).replace_nanosecond(0).ok()
}

fn written(time: OffsetDateTime) -> Option<String> {
    time.format(&Rfc3339).ok()
}

impl Put {
    /// Checked, with its times in UTC, and the seconds it took unless it goes on.
    fn checked(mut self, now: OffsetDateTime) -> Result<(Self, Option<i64>), &'static str> {
        const TIME: &str = "A time looks like 2027-01-04T10:12:00Z";
        let from = read_time(&self.from).ok_or(TIME)?;
        let to = (self.to.as_deref())
            .map(|to| read_time(to).ok_or(TIME))
            .transpose()?;
        if from > now + AHEAD || to.is_some_and(|to| to > now + AHEAD) {
            return Err("A machine reports what was, not what will be");
        }
        if from < now - KEPT {
            return Err("A report is at most a year old");
        }
        if to.is_some_and(|to| to < from) {
            return Err("It ends after it began");
        }
        if self.kind == Kind::Standstill {
            if self.step.is_some() || self.good.is_some() || self.scrap.is_some() {
                return Err("A machine that stands still works on no step and makes no pieces");
            }
            if !(self.reason.as_deref()).is_some_and(|reason| text(reason, 80)) {
                return Err("A machine that stands still gives a reason of up to 80 characters");
            }
        } else if self.step.is_none() {
            return Err("A machine sets up or runs for a step of an order");
        } else if self.reason.is_some() {
            return Err("Only a machine that stands still gives a reason");
        }
        if self.kind == Kind::Setup && (self.good.is_some() || self.scrap.is_some()) {
            return Err("Setting up makes no pieces");
        }
        if [self.good, self.scrap]
            .iter()
            .flatten()
            .any(|own| *own > MOST_PIECES)
        {
            return Err("At most 10,000,000 pieces");
        }
        self.from = written(from).ok_or(TIME)?;
        self.to = match to {
            Some(to) => Some(written(to).ok_or(TIME)?),
            None => None,
        };
        Ok((self, to.map(|to| (to - from).whole_seconds())))
    }

    /// The report goes on or ends now, with more pieces. Everything else corrects it.
    fn goes_on_as(&self, next: &Self) -> bool {
        self.to.is_none() && self.is_same_work(next)
    }

    /// It ended, and this is an earlier report of the same work that arrives only now.
    fn ended_after(&self, late: &Self) -> bool {
        self.to.is_some() && late.to.is_none() && self.is_same_work(late)
    }

    fn is_same_work(&self, other: &Self) -> bool {
        (self.machine_id, self.kind, &self.from, &self.step)
            == (other.machine_id, other.kind, &other.from, &other.step)
    }
}

pub(super) async fn ensure_indexes(reports: &Collection<Saved>) -> mongodb::error::Result<()> {
    let company = doc! {"tenant_id": 1, "organization_id": 1};
    for by in [
        doc! {"machine_id": 1, "from": -1},
        doc! {"step.order_id": 1},
    ] {
        let mut keys = company.clone();
        keys.extend(by);
        reports
            .create_index(IndexModel::builder().keys(keys).build())
            .await?;
    }
    Ok(())
}

fn company(scope: Scope) -> Document {
    let company = Company::new(scope);
    doc! {"tenant_id": company.tenant_id, "organization_id": company.organization_id}
}

/// The days from one moment to another by the clocks of the company, with their seconds.
fn by_day(mut from: OffsetDateTime, to: OffsetDateTime) -> Vec<(Date, i64)> {
    let mut days = Vec::new();
    while from < to {
        let local = nabs_company_day::local(from, Some("DE"));
        let midnight = local.replace_time(Time::MIDNIGHT) + Duration::DAY;
        let end = midnight.min(to);
        days.push((local.date(), (end - from).whole_seconds()));
        from = end;
    }
    days
}

/// How long the machines stood still since a day. One that still does is missing all of today.
pub(super) async fn stood(
    app: &App,
    scope: Scope,
    since: Date,
    today: Date,
) -> Reply<HashMap<Uuid, BTreeMap<Date, i64>>> {
    #[derive(Deserialize)]
    struct Stood {
        #[serde(with = "uuid::serde::hyphenated")]
        machine_id: Uuid,
        from: String,
        to: Option<String>,
    }
    let start = since.midnight().assume_utc() - Duration::DAY;
    let mut wanted = company(scope);
    wanted.insert("kind", "standstill");
    let ended = doc! {"to": {"$gte": written(start).unwrap_or_default()}};
    wanted.insert("$or", vec![doc! {"to": {"$exists": false}}, ended]);
    let found: Vec<Stood> = (app.workload.reports.clone_with_type::<Stood>())
        .find(wanted)
        .projection(doc! {"_id": 0, "machine_id": 1, "from": 1, "to": 1})
        .await?
        .try_collect()
        .await?;
    let now = OffsetDateTime::now_utc();
    let mut stood: HashMap<Uuid, BTreeMap<Date, i64>> = HashMap::new();
    for own in found {
        let Some(from) = read_time(&own.from) else {
            continue;
        };
        let days = stood.entry(own.machine_id).or_default();
        for (day, seconds) in by_day(from, own.to.as_deref().and_then(read_time).unwrap_or(now)) {
            *days.entry(day).or_insert(0) += seconds;
        }
        if own.to.is_none() {
            days.insert(today, Duration::DAY.whole_seconds());
        }
    }
    Ok(stood)
}

/// The time of the machines on these orders, and what every machine does now.
pub(super) async fn read(app: &App, scope: Scope, orders: &[String]) -> Reply<Seen> {
    #[derive(Deserialize)]
    struct Sum {
        #[serde(rename = "_id")]
        of: Of,
        seconds: i64,
        good: i64,
        scrap: i64,
    }
    #[derive(Deserialize)]
    struct Of {
        order: String,
        step: String,
        kind: Kind,
    }
    let mut seen = Seen::default();
    let mut wanted = company(scope);
    wanted.insert("step.order_id", doc! {"$in": orders});
    let long = |field: &str| doc! {"$sum": {"$toLong": {"$ifNull": [field, 0]}}};
    let sums = [
        doc! {"$match": wanted},
        doc! {"$group": {
            "_id": {"order": "$step.order_id", "step": "$step.step_id", "kind": "$kind"},
            "seconds": long("$seconds"), "good": long("$good"), "scrap": long("$scrap"),
        }},
    ];
    let sums: Vec<Sum> = (app.workload.reports.aggregate(sums).with_type::<Sum>())
        .await?
        .try_collect()
        .await?;
    let mut seconds: HashMap<(String, String), [i64; 2]> = HashMap::new();
    for sum in sums {
        let step = (sum.of.order, sum.of.step);
        let own = seen.times.entry(step.clone()).or_default();
        own.good += sum.good;
        own.scrap += sum.scrap;
        seconds.entry(step).or_default()[sum.of.kind as usize] += sum.seconds;
    }
    let mut goes_on = company(scope);
    goes_on.insert("to", doc! {"$exists": false});
    let running: Vec<Saved> = (app.workload.reports.find(goes_on))
        .await?
        .try_collect()
        .await?;
    let now = OffsetDateTime::now_utc();
    for Saved { report, .. } in running {
        let own = report.own;
        let step = (own.step.as_ref()).map(|at| (at.order_id.to_string(), at.step_id.to_string()));
        if let Some(step) = step
            && let Some(spent) = seen.times.get_mut(&step)
        {
            let since = read_time(&own.from).map_or(0, |from| (now - from).whole_seconds());
            seconds.entry(step).or_default()[own.kind as usize] += since.max(0);
            spent.running = true;
        }
        let now = Running {
            report_id: report.id,
            kind: own.kind,
            since: own.from,
            step: own.step,
            reason: own.reason,
        };
        seen.running.insert(own.machine_id, now);
    }
    for (step, [setup, run]) in seconds {
        if let Some(own) = seen.times.get_mut(&step) {
            own.setup_minutes = (setup + 30) / 60;
            own.run_minutes = (run + 30) / 60;
        }
    }
    Ok(seen)
}

/// Writes the report unless the machine did something else in that time.
async fn store(app: &App, scope: Scope, saved: &Saved) -> Reply<Option<Report>> {
    let own = &saved.report.own;
    let mut others = company(scope);
    others.insert("machine_id", own.machine_id.to_string());
    others.insert("_id", doc! {"$ne": &saved.key});
    // What took no time is in nobody's way.
    others.insert("seconds", doc! {"$ne": 0_i64});
    if saved.seconds == Some(0) {
        others.insert("_id", doc! {"$exists": false});
    }
    if let Some(to) = &own.to {
        others.insert("from", doc! {"$lt": to});
    }
    others.insert(
        "$or",
        vec![
            doc! {"to": {"$exists": false}},
            doc! {"to": {"$gt": &own.from}},
        ],
    );
    // Two reports of one machine wait for each other here, so neither overlooks the other.
    let turn = doc! {"_id": format!("{}/{}/{}", saved.company.tenant_id, saved.company.organization_id, own.machine_id)};
    let machines = (app.workload.reports.client())
        .database(app.workload.reports.namespace().db.as_str())
        .collection::<Document>("machine_turns");
    let mut session = app.workload.reports.client().start_session().await?;
    let run = session.start_transaction().and_run(
        (&app.workload.reports, machines, turn, others, saved),
        |session, (reports, machines, turn, others, saved)| {
            Box::pin(write(session, reports, machines, turn, others, saved))
        },
    );
    match tokio::time::timeout(WRITING, run).await {
        Ok(found) => Ok(found?),
        Err(_) => Err(StatusCode::SERVICE_UNAVAILABLE.into()),
    }
}

async fn write(
    session: &mut ClientSession,
    reports: &Collection<Saved>,
    machines: &Collection<Document>,
    turn: &Document,
    others: &Document,
    saved: &Saved,
) -> mongodb::error::Result<Option<Report>> {
    machines
        .update_one(turn.clone(), doc! {"$inc": {"turn": 1_i64}})
        .upsert(true)
        .session(&mut *session)
        .await?;
    let other = reports
        .find_one(others.clone())
        .session(&mut *session)
        .await?;
    if other.is_none() {
        reports
            .replace_one(doc! {"_id": &saved.key}, saved)
            .upsert(true)
            .session(session)
            .await?;
    }
    Ok(other.map(|own| own.report))
}

/// The first report of a step begins it. `done` stays a decision of its own.
async fn begin(
    app: &App,
    headers: &HeaderMap,
    by: &NamedScope,
    from: &str,
    step: &At,
) -> Reply<()> {
    let day = read_time(from).map_or_else(nabs_company_day::today, nabs_company_day::day);
    let at = (step.order_id, step.step_id);
    // Several machines may begin steps of one order at the same time.
    for _ in 0..5 {
        let begun = change_step(app, headers, by, at, |step| {
            if step.begun.is_some() || step.done.is_some() {
                return Ok(false);
            }
            step.begun = Some(super::Begun {
                day: day.to_string(),
                by: by.scope.actor.to_string(),
                by_name: by.actor_name.clone(),
            });
            Ok(true)
        });
        match begun.await {
            Err(error) if error.status() == StatusCode::CONFLICT => {}
            other => return other.map(|_| ()),
        }
    }
    Err(changed())
}

/// Reports that a machine works on a step or stands still, that it goes on, ended, or was
/// something else. The same report again changes nothing.
pub(super) async fn put(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    request: Request,
) -> Reply<Json<Report>> {
    let by = reporter(&app, request.headers())?;
    let headers = request.headers().clone();
    let put: Put = structure::body(request).await?;
    let (own, seconds) = put.checked(OffsetDateTime::now_utc()).map_err(invalid)?;
    structure::within(async {
        let company = Company::new(by.scope);
        let key = format!("{}/{}/{id}", company.tenant_id, company.organization_id);
        let known = app.workload.reports.find_one(doc! {"_id": &key}).await?;
        let known = known.map(|known| known.report);
        let is_known = |told: &dyn Fn(&Put) -> bool| known.as_ref().is_some_and(|k| told(&k.own));
        // What was reported once can be ended and corrected, even if the machine or the step is
        // gone meanwhile.
        if !is_known(&|known| known.machine_id == own.machine_id) {
            let plant = saved_groups(&app, by.scope).await?;
            let mut groups = plant.iter().flat_map(|saved| &saved.plant.groups);
            if !groups.any(|group| group.units.iter().any(|unit| unit.id == own.machine_id)) {
                return Err(missing("no_such_machine", "There is no such machine"));
            }
        }
        let step = match &own.step {
            Some(at) => match steps_of(&app, &headers, by.scope, at.order_id).await {
                Ok((_, steps)) => (steps.into_iter()).find(|step| step.input.id == at.step_id),
                Err(error) if error.status() == StatusCode::NOT_FOUND => None,
                Err(error) => return Err(error),
            },
            None => None,
        };
        if own.step.is_some() && step.is_none() && !is_known(&|known| known.step == own.step) {
            return Err(missing("no_such_step", "The order has no such step"));
        }
        let report = match known {
            Some(known) if known.own == own || known.own.ended_after(&own) => known,
            known => {
                let report = next(known, id, own, &by, now()?)?;
                let saved = Saved {
                    key,
                    company,
                    seconds,
                    report,
                };
                if let Some(other) = store(&app, by.scope, &saved).await? {
                    return Err(Api::conflict(
                        "machine_busy",
                        "The machine did something else in that time",
                    )
                    .with_fact("report_id", other.id.into()));
                }
                saved.report
            }
        };
        if step.is_some_and(|step| step.begun.is_none() && step.done.is_none())
            && let Some(at) = &report.own.step
        {
            begin(&app, &headers, &by, &report.own.from, at).await?;
        }
        Ok(Json(report))
    })
    .await
}

fn missing(code: &'static str, detail: &'static str) -> Api {
    Api::new(StatusCode::NOT_FOUND, code, detail)
}

/// The report as it is from now on. What a correction replaces stays readable.
fn next(known: Option<Report>, id: Uuid, own: Put, by: &NamedScope, now: String) -> Reply<Report> {
    let mut changes = Vec::new();
    if let Some(known) = known {
        changes = known.changes;
        if !known.own.goes_on_as(&own) {
            if changes.len() >= MOST_CHANGES {
                return Err(invalid("A report is corrected at most 100 times"));
            }
            changes.push(Change {
                at: now.clone(),
                by: by.scope.actor.to_string(),
                by_name: by.actor_name.clone(),
                before: known.own,
            });
        }
    }
    Ok(Report {
        id: id.to_string(),
        own,
        updated_at: now,
        by: by.scope.actor.to_string(),
        by_name: by.actor_name.clone(),
        changes,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wanted {
    order_id: Option<Uuid>,
    machine_id: Option<Uuid>,
}

#[derive(Serialize)]
pub(super) struct Reports {
    items: Vec<Report>,
    /// There are more than were listed.
    truncated: bool,
}

/// The reports on an order or of a machine, the newest first.
pub(super) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    uri: Uri,
) -> Reply<Json<Reports>> {
    let scope = structure::require(&app, &headers, super::READ)?;
    let wanted: Wanted = structure::query(&uri)?;
    let mut filter = company(scope);
    match (wanted.order_id, wanted.machine_id) {
        (Some(order), None) => filter.insert("step.order_id", order.to_string()),
        (None, Some(machine)) => filter.insert("machine_id", machine.to_string()),
        _ => {
            return Err(Api::new(
                StatusCode::BAD_REQUEST,
                "invalid_query",
                "Ask for the reports on one order or of one machine",
            ));
        }
    };
    structure::within(async {
        let found: Vec<Saved> = (app.workload.reports.find(filter))
            .sort(doc! {"from": -1, "_id": 1})
            .limit(MOST_LISTED + 1)
            .await?
            .try_collect()
            .await?;
        let truncated = found.len() as i64 > MOST_LISTED;
        let mut items: Vec<_> = found.into_iter().map(|own| own.report).collect();
        items.truncate(MOST_LISTED as usize);
        Ok(Json(Reports { items, truncated }))
    })
    .await
}

/// A step with the time of the machines on it.
#[derive(Serialize)]
pub(super) struct SeenStep {
    #[serde(flatten)]
    pub step: Step,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<Spent>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn check(body: serde_json::Value) -> Result<(Put, Option<i64>), &'static str> {
        let put: Put = serde_json::from_value(body).unwrap();
        put.checked(read_time("2027-01-08T12:00:00Z").unwrap())
    }

    fn body(more: serde_json::Value) -> serde_json::Value {
        let mut body = json!({"machine_id": Uuid::from_u128(1), "kind": "run", "from": "2027-01-08T10:00:00Z",
            "step": {"order_id": Uuid::from_u128(2), "step_id": Uuid::from_u128(3)}});
        for (key, value) in more.as_object().unwrap() {
            body[key] = value.clone();
        }
        body
    }

    #[test]
    fn a_report_is_checked_and_its_times_are_in_utc() {
        let (own, seconds) = check(body(json!({"to": "2027-01-08T12:15:30.9+01:00"}))).unwrap();
        assert_eq!(
            (own.to.as_deref(), seconds),
            (Some("2027-01-08T11:15:30Z"), Some(4530))
        );
        assert_eq!(check(body(json!({}))).unwrap().1, None);
        assert!(check(body(json!({"good": 40, "scrap": 2}))).is_ok());
        for wrong in [
            json!({"from": "2027-01-08"}),
            json!({"from": "2027-01-08T12:06:00Z"}),
            json!({"from": "2026-01-01T12:00:00Z"}),
            json!({"to": "2027-01-08T09:59:00Z"}),
            json!({"to": "2027-01-08T13:00:00Z"}),
            json!({"kind": "setup", "good": 1}),
            json!({"scrap": 10_000_001}),
        ] {
            assert!(check(body(wrong.clone())).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_standstill_has_a_reason_and_no_step() {
        let stands = |more: serde_json::Value| {
            let mut own = json!({"machine_id": Uuid::from_u128(1), "kind": "standstill",
                "from": "2027-01-08T09:12:00Z", "to": "2027-01-08T10:25:00Z", "reason": "Tool broke"});
            for (key, value) in more.as_object().unwrap() {
                own[key] = value.clone();
            }
            check(own)
        };
        assert_eq!(stands(json!({})).unwrap().1, Some(73 * 60));
        for wrong in [
            json!({"reason": null}),
            json!({"reason": " "}),
            json!({"reason": "x".repeat(81)}),
            json!({"good": 1}),
            json!({"step": body(json!({}))["step"]}),
        ] {
            assert!(stands(wrong.clone()).is_err(), "{wrong}");
        }
        assert!(check(body(json!({"reason": "Tool broke"}))).is_err());
        assert!(check(body(json!({"step": null}))).is_err());
    }

    #[test]
    fn a_night_belongs_to_two_days() {
        let at = |text| read_time(text).unwrap();
        let day = |day| Date::from_calendar_date(2027, time::Month::January, day).unwrap();
        // The company is an hour ahead of UTC.
        assert_eq!(
            by_day(at("2027-01-04T22:00:00Z"), at("2027-01-05T00:30:00Z")),
            [(day(4), 3600), (day(5), 5400)]
        );
        assert_eq!(
            by_day(at("2027-01-04T22:00:00Z"), at("2027-01-04T22:00:00Z")),
            []
        );
    }

    #[test]
    fn only_a_correction_is_a_change() {
        let own = |more| check(body(more)).unwrap().0;
        let begun = own(json!({}));
        assert!(begun.goes_on_as(&own(json!({"good": 3}))));
        let ended = own(json!({"to": "2027-01-08T11:00:00Z", "good": 40}));
        assert!(begun.goes_on_as(&ended));
        assert!(!begun.goes_on_as(&own(json!({"from": "2027-01-08T09:00:00Z"}))));
        assert!(!ended.goes_on_as(&own(json!({"to": "2027-01-08T11:30:00Z", "good": 40}))));
        // A beginning that arrives after the end does not open the report again.
        assert!(ended.ended_after(&begun));
        assert!(!begun.ended_after(&ended));
        assert!(!ended.ended_after(&own(json!({"from": "2027-01-08T09:00:00Z"}))));
        assert!(!ended.ended_after(&own(json!({"to": "2027-01-08T11:30:00Z"}))));
        // It is stored with its company and history beside it, and read again.
        let report: Report = serde_json::from_value(json!({
            "id": "1", "updated_at": "", "by": "", "machine_id": Uuid::from_u128(1), "kind": "run",
            "from": ended.from, "to": ended.to, "step": ended.step, "good": 40}))
        .unwrap();
        assert_eq!(report.own, ended);
    }
}
