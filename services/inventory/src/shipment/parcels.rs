//! The parcels a shipment travels in: who carries them and the tracking number of each. A person
//! or a connection to a parcel service notes them once the goods are handed over.
use super::{
    Shipment,
    http::{SHIP, ShipmentView, bounded, id},
    shipments,
};
use crate::query::{Inventory, authorize};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    routing::put,
};
use mongodb::{
    bson::{doc, to_bson},
    options::ReturnDocument,
};
use serde::{Deserialize, Serialize};

const MOST: usize = 50;
const BODY_LIMIT: usize = 64 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Parcel {
    carrier: String,
    tracking_number: String,
    /// Where the carrier shows the way of the parcel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tracking_url: Option<String>,
}

impl Parcel {
    fn valid(&self) -> bool {
        let text = |value: &str, most: usize| {
            !value.is_empty()
                && value.trim() == value
                && value.chars().count() <= most
                && !value.chars().any(char::is_control)
        };
        text(&self.carrier, 40)
            && text(&self.tracking_number, 64)
            && self.tracking_url.as_deref().is_none_or(|url| {
                text(url, 500)
                    && !url.contains(char::is_whitespace)
                    && url
                        .strip_prefix("https://")
                        .is_some_and(|rest| !rest.is_empty())
            })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Parcels {
    parcels: Vec<Parcel>,
}

impl Parcels {
    fn valid(&self) -> bool {
        self.parcels.len() <= MOST
            && self.parcels.iter().enumerate().all(|(at, parcel)| {
                parcel.valid()
                    && self.parcels[..at].iter().all(|other| {
                        (&other.carrier, &other.tracking_number)
                            != (&parcel.carrier, &parcel.tracking_number)
                    })
            })
    }
}

pub(super) fn routes(router: Router<Inventory>) -> Router<Inventory> {
    router.route(
        "/v1/inventory/shipments/{shipment_id}/parcels",
        put(replace).layer(DefaultBodyLimit::max(BODY_LIMIT)),
    )
}

/// Replaces the parcels of a shipment; an empty list removes them.
async fn replace(
    State(state): State<Inventory>,
    headers: HeaderMap,
    Path(shipment_id): Path<String>,
    body: Result<Json<Parcels>, JsonRejection>,
) -> Result<Json<ShipmentView>, StatusCode> {
    let scope = authorize(&state.auth, &headers, SHIP)?;
    if scope.actor.is_nil() {
        return Err(StatusCode::FORBIDDEN);
    }
    let shipment_id = id(&shipment_id)?;
    let Json(command) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    if !command.valid() {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let shipment: Option<Shipment> = bounded(async {
        shipments(&state.db)
            .find_one_and_update(
                doc! {
                    "_id.tenantId": scope.tenant.to_string(),
                    "_id.organizationId": scope.organization.to_string(),
                    "_id.shipmentId": shipment_id.to_string(),
                },
                doc! {"$set": {"parcels": to_bson(&command.parcels)?}},
            )
            .return_document(ReturnDocument::After)
            .await
    })
    .await?;
    let view = ShipmentView::of(&shipment.ok_or(StatusCode::NOT_FOUND)?)
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    bounded(view.with_instances(&state.db, scope))
        .await
        .map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn accepted(parcels: serde_json::Value) -> bool {
        serde_json::from_value::<Parcels>(json!({"parcels": parcels})).is_ok_and(|p| p.valid())
    }

    #[test]
    fn a_shipment_travels_in_none_one_or_several_parcels() {
        let one = json!({"carrier": "DHL", "tracking_number": "00340434161094042557"});
        let other = json!({
            "carrier": "DHL",
            "tracking_number": "00340434161094042564",
            "tracking_url": "https://www.example.com/track?id=00340434161094042564",
        });
        assert!(accepted(json!([])));
        assert!(accepted(json!([one, other])));
        assert!(!accepted(json!([one, one])));
        assert!(!accepted(json!([{"carrier": "DHL"}])));
        for (field, value) in [
            ("carrier", " "),
            ("tracking_number", ""),
            ("tracking_number", "0034 "),
            ("tracking_url", "http://www.example.com"),
            ("tracking_url", "javascript:alert(1)"),
            ("tracking_url", "https://"),
        ] {
            let mut wrong = one.clone();
            wrong[field] = value.into();
            assert!(!accepted(json!([wrong])), "{field}: {value}");
        }
    }
}
