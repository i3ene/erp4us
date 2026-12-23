//! What an order was to cost and what it has cost so far. The plan is the calculation of the
//! quotation the customer accepted; the material comes from Procurement at the prices paid,
//! the work from the hours recorded on the order. Only who may read calculations sees it.
use crate::{
    READ, Sales, calculation,
    domain::{
        HOURS, Line, ServiceStatus,
        calculation::{Calculation, Cost, CostKind, margin_percent},
        fulfillment,
    },
    scope,
    stage::{PROCUREMENT, fetch_from, owner},
    storage,
    store::SavedOrder,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    routing::get,
};
use nabs_values::{Currency, Decimal, Money, Quantity};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(crate) fn router() -> Router<Sales> {
    Router::new().route("/v1/sales/orders/{id}/costs", get(costs))
}

/// Amounts in cents and hours in hundredths; `None` where a cost is not known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Costs {
    material: Option<i128>,
    hours: i128,
    labour: Option<i128>,
    other: Option<i128>,
}

/// The calculated costs, and what an hour of work was calculated with.
struct Plan {
    costs: Costs,
    /// The cost of the calculated hours; labour at a flat rate is not part of it.
    by_the_hour: Option<i128>,
}

impl Plan {
    fn of(calculation: &Calculation) -> Self {
        let sum = |wanted: &dyn Fn(&Cost) -> bool| {
            calculation
                .costs()
                .filter(|line| wanted(line))
                .map(|line| line.cost.map(|cost| cost.minor_units()))
                .sum::<Option<i128>>()
        };
        Self {
            costs: Costs {
                material: sum(&|line| line.input.kind == CostKind::Material),
                hours: calculation.costs().map(|line| line.input.hours()).sum(),
                labour: sum(&|line| line.input.kind == CostKind::Labour),
                other: sum(&|line| line.input.kind == CostKind::Other),
            },
            by_the_hour: sum(&|line| line.input.hours() > 0),
        }
    }

    /// The recorded hours at the calculated cost of an hour. Nobody records labour at a flat
    /// rate or other costs, so they count as calculated.
    fn so_far(&self, material: Option<i128>, hours: i128) -> Costs {
        let planned = self.costs;
        let worked = match (hours, planned.hours) {
            (0, _) => Some(0),
            (_, 0) => None,
            (hours, all) => self
                .by_the_hour
                .map(|cost| (2 * cost * hours + all) / (2 * all)),
        };
        let flat = planned
            .labour
            .zip(self.by_the_hour)
            .map(|(labour, by_the_hour)| labour - by_the_hour);
        Costs {
            material,
            hours,
            labour: worked.zip(flat).map(|(worked, flat)| worked + flat),
            other: planned.other,
        }
    }
}

impl Costs {
    /// The costs of an order that is done: material or work that was to come and nobody
    /// recorded did not cost nothing, it is not known.
    fn when_done(self, material_expected: bool, work_expected: bool) -> Self {
        Self {
            material: self
                .material
                .filter(|cents| *cents != 0 || !material_expected),
            labour: self.labour.filter(|_| self.hours != 0 || !work_expected),
            ..self
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Figures {
    #[serde(skip_serializing_if = "Option::is_none")]
    material: Option<Money>,
    hours: Quantity,
    #[serde(skip_serializing_if = "Option::is_none")]
    labour: Option<Money>,
    #[serde(skip_serializing_if = "Option::is_none")]
    other: Option<Money>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cost: Option<Money>,
    #[serde(skip_serializing_if = "Option::is_none")]
    margin: Option<Money>,
    #[serde(skip_serializing_if = "Option::is_none")]
    margin_percent: Option<Decimal>,
}

impl Figures {
    /// `net` is what the customer pays, absent as long as there is no margin to speak of.
    fn new(costs: Costs, net: Option<i128>) -> Option<Self> {
        let eur = |cents: Option<i128>| {
            cents
                .map(|cents| Money::from_minor(cents, Currency::EUR))
                .transpose()
                .ok()
        };
        let cost = [costs.material, costs.labour, costs.other]
            .into_iter()
            .sum::<Option<i128>>();
        let margin = net.zip(cost).map(|(net, cost)| net - cost);
        Some(Self {
            material: eur(costs.material)?,
            hours: Quantity::new(Decimal::new(costs.hours, 2).ok()?, HOURS.parse().ok()?),
            labour: eur(costs.labour)?,
            other: eur(costs.other)?,
            cost: eur(cost)?,
            margin: eur(margin)?,
            margin_percent: net
                .zip(margin)
                .and_then(|(net, margin)| margin_percent(margin, net)),
        })
    }
}

#[derive(Serialize)]
struct OrderCosts {
    net: Money,
    /// Everything is shipped and every service done, so the costs so far are all there are.
    complete: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    planned: Option<Figures>,
    so_far: Figures,
}

#[derive(Deserialize)]
struct MaterialCost {
    parts: Vec<serde::de::IgnoredAny>,
    total: Option<Money>,
}

impl MaterialCost {
    fn cents(&self) -> Option<i128> {
        if self.parts.is_empty() {
            return Some(0);
        }
        self.total
            .filter(|total| total.currency() == Currency::EUR)
            .map(|total| total.minor_units())
    }
}

fn complete(order: &SavedOrder) -> bool {
    fulfillment(&order.current(), &order.shipments, &order.services_done).is_some_and(|state| {
        state.lines.iter().all(|line| line.open.value.is_zero())
            && state
                .services
                .iter()
                .all(|service| service.status == ServiceStatus::Done)
    })
}

async fn costs(
    State(app): State<Sales>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<OrderCosts>, StatusCode> {
    let verified = scope(&app.auth, &headers, READ)?;
    scope(&app.auth, &headers, calculation::READ)?;
    if id.is_nil() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let order = app
        .orders
        .get(verified, id)
        .await
        .map_err(storage)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let current = order.current();
    let plan = match current.source_quotation() {
        Some(source) => calculation::accepted(&app, verified, source.id)
            .await?
            .map(|calculation| Plan::of(&calculation)),
        None => None,
    };
    let hours = app
        .orders
        .working_time(verified, id)
        .await
        .map_err(storage)?
        .unwrap_or_default()
        .iter()
        .map(|entry| hundredths(&entry.work.hours))
        .sum();
    let bearer = headers
        .get(header::AUTHORIZATION)
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let material = fetch_from::<MaterialCost>(
        PROCUREMENT,
        format!("/v1/procurement/sales-orders/{id}/material-cost"),
        None,
        bearer,
        owner(verified),
    )
    .await
    .and_then(|material| material.cents());
    let net = *current.offer().net_total();
    let complete = complete(&order);
    let cents = net.minor_units();
    let (mut so_far, material_expected, work_expected) = match &plan {
        Some(plan) => (
            plan.so_far(material, hours),
            plan.costs.material != Some(0),
            plan.costs.hours > 0,
        ),
        None => (
            Costs {
                material,
                hours,
                labour: (hours == 0).then_some(0),
                other: Some(0),
            },
            false,
            current.offer().lines().iter().any(Line::is_service),
        ),
    };
    if complete {
        so_far = so_far.when_done(material_expected, work_expected);
    }
    let figures = |costs, net| Figures::new(costs, net).ok_or(StatusCode::SERVICE_UNAVAILABLE);
    Ok(Json(OrderCosts {
        net,
        complete,
        planned: plan
            .map(|plan| figures(plan.costs, Some(cents)))
            .transpose()?,
        so_far: figures(so_far, complete.then_some(cents))?,
    }))
}

/// Recorded hours have two decimals at most.
fn hundredths(hours: &Quantity) -> i128 {
    hours.value.units() * 10i128.pow(2 - u32::from(hours.value.scale().min(2)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    fn plan(costs: serde_json::Value) -> Plan {
        let input = serde_json::from_value(json!({
            "settings": {"material_markup_percent": "10", "reserve_percent": "0",
                         "rounding_step": {"amount": "0.00", "currency": "EUR"}, "allocation": "hours"},
            "packages": [{"id": Uuid::from_u128(1), "title": "Conveyor", "costs": costs}],
        }))
        .unwrap();
        Plan::of(&Calculation::new(&input, &HashMap::new()).unwrap())
    }

    fn labour(id: u128, quantity: &str, unit: &str, cost: Option<&str>) -> serde_json::Value {
        let rate = |amount: &str| json!({"amount": amount, "currency": "EUR", "per": {"value": "1", "unit": unit}});
        let mut line = json!({"id": Uuid::from_u128(id), "kind": "labour", "title": "Assembly",
            "quantity": {"value": quantity, "unit": unit}, "charge_rate": rate("90")});
        if let Some(cost) = cost {
            line["cost_rate"] = rate(cost);
        }
        line
    }

    fn material() -> serde_json::Value {
        json!({"id": Uuid::from_u128(20), "kind": "material", "title": "Belt",
            "quantity": {"value": "2", "unit": "EA"},
            "cost_rate": {"amount": "150", "currency": "EUR", "per": {"value": "1", "unit": "EA"}}})
    }

    fn travel() -> serde_json::Value {
        json!({"id": Uuid::from_u128(21), "kind": "other", "title": "Travel",
            "amount": {"amount": "80.00", "currency": "EUR"}})
    }

    #[test]
    fn hours_count_at_the_calculated_cost_of_an_hour() {
        let plan = plan(json!([
            material(),
            labour(10, "8", "H", Some("45")),
            labour(11, "2", "H", Some("60")),
            labour(12, "1", "LS", Some("100")),
            travel(),
        ]));
        assert_eq!(
            plan.costs,
            Costs {
                material: Some(30_000),
                hours: 1_000,
                labour: Some(58_000),
                other: Some(8_000),
            }
        );
        // 480.00 for ten hours: 48.00 each, and the flat rate stays.
        let so_far = plan.so_far(Some(32_000), 1_250);
        assert_eq!(so_far.labour, Some(70_000));
        let figures = Figures::new(so_far, Some(200_000)).unwrap();
        assert_eq!(
            serde_json::to_value(figures).unwrap(),
            json!({
                "material": {"amount": "320.00", "currency": "EUR"},
                "hours": {"value": "12.5", "unit": "H"},
                "labour": {"amount": "700.00", "currency": "EUR"},
                "other": {"amount": "80.00", "currency": "EUR"},
                "cost": {"amount": "1100.00", "currency": "EUR"},
                "margin": {"amount": "900.00", "currency": "EUR"},
                "margin_percent": "45",
            })
        );
    }

    #[test]
    fn an_unknown_cost_leaves_out_the_sum_and_the_margin() {
        let plan = plan(json!([material(), labour(10, "8", "H", None)]));
        let planned = Figures::new(plan.costs, Some(100_000)).unwrap();
        assert!(planned.labour.is_none() && planned.cost.is_none() && planned.margin.is_none());
        assert_eq!(plan.so_far(Some(0), 100).labour, None);
    }

    #[test]
    fn work_nobody_calculated_has_no_known_cost() {
        let plan = plan(json!([material()]));
        assert_eq!(plan.so_far(Some(0), 0).labour, Some(0));
        assert_eq!(plan.so_far(Some(0), 100).labour, None);
        // Once everything is done, a cost that was to come and nobody recorded is not known.
        let nothing = plan.so_far(Some(0), 0);
        assert_eq!(nothing.when_done(false, false), nothing);
        assert_eq!(nothing.when_done(true, false).material, None);
        assert_eq!(nothing.when_done(false, true).labour, None);
        // As long as the order is under way there is a cost but no margin.
        let figures = Figures::new(plan.so_far(Some(15_000), 0), None).unwrap();
        assert!(figures.cost.is_some() && figures.margin.is_none());
    }
}
