//! Why a command of the order flow was refused, in words a screen can show. A refusal the
//! handler answered with a bare status gets a problem whose `type` ends in a stable code and
//! whose `detail` says what to change; every other response passes unchanged.
use crate::order_purchasing::Refused;
use axum::{
    Json,
    body::HttpBody,
    extract::{MatchedPath, Request},
    http::{StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use nabs_owner_http::problem::Problem;

/// Where the stable codes live: the problem `type` is this followed by the code.
const PROBLEMS: &str = "https://notbs.org/problems/";

/// One refusal: method, route, status, then the code, a title and what to change.
type Reason = (
    &'static str,
    &'static str,
    StatusCode,
    &'static str,
    &'static str,
    &'static str,
);

pub(crate) async fn explain(request: Request, next: Next) -> Response {
    let method = request.method().as_str().to_owned();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned());
    explained(&method, route.as_deref(), next.run(request).await)
}

/// The response, with a problem body that says why when it is a known refusal without one.
fn explained(method: &str, route: Option<&str>, response: Response) -> Response {
    let status = response.status();
    if !(status.is_client_error() || status.is_server_error())
        || response.body().size_hint().exact() != Some(0)
    {
        return response;
    }
    let Some((_, _, _, code, title, detail)) = route.and_then(|route| {
        REASONS
            .iter()
            .find(|reason| reason.0 == method && reason.1 == route && reason.2 == status)
    }) else {
        return response;
    };
    let (mut parts, _) = response.into_parts();
    let (problem, body) = Problem::new(status)
        .with_type(format!("{PROBLEMS}{code}"), *title)
        .with_detail(*detail)
        .into_response()
        .into_parts();
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.extend(problem.headers);
    Response::from_parts(parts, body)
}

/// A stated purchase order cannot be drafted; `sku` names the article that is the reason for a
/// client that words the refusal itself.
impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        let (code, title, detail, sku) = match self {
            Self::UnknownArticle(sku) => (
                "article-unknown",
                "Article unknown",
                format!("{sku} is not an article of this company."),
                Some(sku),
            ),
            Self::Discontinued(sku) => (
                "article-discontinued",
                "Article discontinued",
                format!("{sku} is discontinued and no longer bought."),
                Some(sku),
            ),
            Self::NoPurchasePrice(sku) => (
                "price-missing",
                "Article without a purchase price",
                format!("{sku} has no purchase price that you may see. State a unit price."),
                Some(sku),
            ),
            Self::Unit(sku, unit) => (
                "article-unit",
                "Article counted in another unit",
                format!("{sku} is counted in {unit}. Order it in this unit."),
                Some(sku),
            ),
            Self::Currencies => (
                "currencies",
                "More than one currency",
                "The lines use more than one currency. Order them separately.".to_owned(),
                None,
            ),
            Self::Supplier => (
                "supplier",
                "Not a supplier",
                "The partner is not a supplier. Choose a supplier.".to_owned(),
                None,
            ),
            // The route's general reason names the unit of a price.
            Self::PriceUnit => return CONFLICT.into_response(),
        };
        let mut problem = serde_json::json!({
            "type": format!("{PROBLEMS}procurement-purchase-order-{code}"),
            "title": title,
            "status": CONFLICT.as_u16(),
            "detail": detail,
        });
        if let Some(sku) = sku {
            problem["sku"] = sku.into();
        }
        (
            CONFLICT,
            [(header::CONTENT_TYPE, "application/problem+json")],
            Json(problem),
        )
            .into_response()
    }
}

#[cfg(test)]
const CONTRACT: &str = include_str!("../../../../contracts/openapi/procurement-v1.yaml");

const CONFLICT: StatusCode = StatusCode::CONFLICT;

#[rustfmt::skip]
const REASONS: &[Reason] = &[
    ("POST", "/v1/procurement/sales-orders/{order_id}/purchase-orders", CONFLICT, "procurement-purchase-drafts-changed", "Purchase orders changed meanwhile",
     "The order's purchase orders changed meanwhile, or this command ID was used for another order. Nothing was saved: create the drafts again with a new command ID."),
    ("POST", "/v1/procurement/order-purchase-orders", CONFLICT, "procurement-purchase-order-lines", "Purchase order cannot be drafted",
     "An article is unknown, discontinued, counted in another unit than the line names or has no purchase price in that unit that you may see, the lines use more than one currency, or the partner is not a supplier. Correct the article or supplier in Master Data, name the article's own unit or state a unit price, and try again."),
    ("POST", "/v1/procurement/order-purchase-orders/{id}/issue", CONFLICT, "procurement-purchase-order-not-issuable", "Purchase order not issuable",
     "Only a draft purchase order is issued, at its current revision, to a partner that is still a supplier. Reload it: it may be issued or cancelled already."),
    ("POST", "/v1/procurement/order-purchase-orders/{id}/cancellation", CONFLICT, "procurement-purchase-order-not-cancellable", "Purchase order not cancellable",
     "A fully received or already cancelled purchase order cannot be cancelled, and the order may have changed meanwhile. Reload it."),
    ("POST", "/v1/procurement/order-purchase-orders/{id}/supplier-confirmation", CONFLICT, "procurement-confirmation-refused", "Confirmation not recorded",
     "Only an issued or partly received purchase order takes a supplier confirmation, at its current revision, and a line with a receipt keeps its quantity. Reload the order and confirm its current revision."),
    ("POST", "/v1/procurement/reorder-purchase-orders", CONFLICT, "procurement-reorder-changed", "Stock on order changed meanwhile",
     "What is on order for a proposed article changed meanwhile. Nothing was saved: create the purchase orders again with a new command ID."),
    ("GET", "/v1/procurement/supplier-invoices/by-number/{number}", CONFLICT, "procurement-supplier-invoice-number-ambiguous", "Invoice number used by several suppliers",
     "More than one supplier sent an invoice with this number. Open the invoice from the list of supplier invoices."),
];

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, Bytes, to_bytes};

    async fn body(response: Response) -> Bytes {
        to_bytes(response.into_body(), 4096).await.unwrap()
    }

    #[tokio::test]
    async fn a_bare_refusal_says_why_and_other_responses_pass() {
        let (method, route, status, code, _, detail) = REASONS[0];
        let refused = explained(method, Some(route), status.into_response());
        assert_eq!(refused.status(), status);
        assert_eq!(
            refused.headers()[header::CONTENT_TYPE],
            "application/problem+json"
        );
        let problem: serde_json::Value = serde_json::from_slice(&body(refused).await).unwrap();
        assert_eq!(problem["type"], format!("{PROBLEMS}{code}"));
        assert_eq!(problem["detail"], detail);
        assert!(
            body(explained(method, Some("/unknown"), status.into_response()))
                .await
                .is_empty()
        );
        assert!(
            body(explained("GET", Some(route), status.into_response()))
                .await
                .is_empty()
        );
        let own = (status, Body::from("own")).into_response();
        assert_eq!(body(explained(method, Some(route), own)).await, "own");
    }

    #[tokio::test]
    async fn a_refused_purchase_order_names_the_article_and_the_reason() {
        const ROUTE: Option<&str> = Some("/v1/procurement/order-purchase-orders");
        for (refused, code, sku) in [
            (
                Refused::UnknownArticle("X-1".into()),
                "article-unknown",
                Some("X-1"),
            ),
            (
                Refused::Discontinued("X-1".into()),
                "article-discontinued",
                Some("X-1"),
            ),
            (
                Refused::NoPurchasePrice("X-1".into()),
                "price-missing",
                Some("X-1"),
            ),
            (
                Refused::Unit("X-1".into(), "M".into()),
                "article-unit",
                Some("X-1"),
            ),
            (Refused::Currencies, "currencies", None),
            (Refused::Supplier, "supplier", None),
            (Refused::PriceUnit, "lines", None),
        ] {
            let response = explained("POST", ROUTE, refused.into_response());
            assert_eq!(response.status(), CONFLICT);
            let problem: serde_json::Value = serde_json::from_slice(&body(response).await).unwrap();
            let code = format!("procurement-purchase-order-{code}");
            assert_eq!(problem["type"], format!("{PROBLEMS}{code}"));
            assert_eq!(problem["sku"].as_str(), sku);
            assert!(CONTRACT.contains(&code), "{code}");
        }
    }

    #[test]
    fn every_reason_names_a_published_route_once() {
        for (index, (method, route, status, code, title, detail)) in REASONS.iter().enumerate() {
            assert!(CONTRACT.contains(&format!("\n  {route}:")), "{route}");
            assert!(status.is_client_error() && !code.is_empty() && !title.is_empty());
            assert!(detail.ends_with('.'), "{code}");
            assert!(
                REASONS[..index]
                    .iter()
                    .all(|other| (other.0, other.1, other.2) != (*method, *route, *status)),
                "{method} {route} {status}"
            );
        }
    }
}
