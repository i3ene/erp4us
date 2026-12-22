//! What an article cost over time (ui#479). A read; the rule is in
//! `order_purchasing::price_history`. Every figure in it is a purchase price, so
//! `prices::layer` refuses it to whoever may not see them.
use super::{
    Api, LOOKUP_TIMEOUT, bounded,
    order_purchasing_http::{id, today},
    purchase_identity,
};
use crate::{
    Scope,
    order_purchasing::price_history::{Asked, Period, PriceHistory, price_history},
};
use axum::{
    Json, Router,
    extract::{Query, State, rejection::QueryRejection},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use serde::Deserialize;
use tokio::time::Instant;

pub(super) fn routes() -> Router<Api> {
    Router::new().route(super::prices::PRICE_HISTORY, get(read))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PriceHistoryQuery {
    sku: String,
    #[serde(default)]
    period: Period,
    supplier_id: Option<String>,
}

async fn read(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<PriceHistoryQuery>, QueryRejection>,
) -> Result<Json<PriceHistory>, StatusCode> {
    let scope: Scope = purchase_identity(&api.auth, &headers, false)?.into();
    let Query(query) = query.map_err(|_| StatusCode::BAD_REQUEST)?;
    if !nabs_article_code::is_valid(&query.sku) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let asked = Asked {
        sku: query.sku,
        period: query.period,
        supplier_id: query.supplier_id.as_deref().map(id).transpose()?,
    };
    bounded(
        &api.operations.clone(),
        Instant::now() + LOOKUP_TIMEOUT,
        async move {
            let (purchases, more) = api.order_purchases.purchases(scope, &asked.sku).await?;
            price_history(purchases, more, asked, today())
                .map(Json)
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
        },
    )
    .await
}
