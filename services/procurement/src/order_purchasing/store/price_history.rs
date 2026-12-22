//! The purchases of one article, read from the issued purchase orders. Nothing is written.
use super::{DB_TIMEOUT, Failure, Record, Store, rfc3339, scoped};
use crate::{
    Scope,
    order_purchasing::price_history::{Purchase, per_piece},
};
use futures_util::TryStreamExt;
use jiff::{Timestamp, tz::TimeZone};
use mongodb::bson::doc;

/// Purchase orders of one article that one answer reads, the latest first.
const MAX_ORDERS: i64 = 500;

impl Record {
    /// The lines of this order that buy the article, at the price agreed now.
    pub(super) fn purchases(&self, sku: &str) -> Result<Vec<Purchase>, Failure> {
        let Some(issued) = self.issued.as_ref().filter(|_| self.consistent()) else {
            return Err(Failure::Unavailable);
        };
        let issued_on = Timestamp::from_millisecond(issued.issued_at.timestamp_millis())
            .map_err(|_| Failure::Unavailable)?
            .to_zoned_datetime(TimeZone::UTC)
            .date();
        let issued_at = rfc3339(issued.issued_at)?;
        self.lines
            .iter()
            .map(|line| &line.line)
            .filter(|line| line.part.as_ref().is_some_and(|part| part.sku == sku))
            .map(|line| {
                Ok(Purchase {
                    issued_on,
                    issued_at: issued_at.clone(),
                    purchase_order_id: self.purchase_order_id,
                    purchase_order_number: issued.number.clone(),
                    supplier: self.supplier.clone(),
                    quantity: line.quantity,
                    unit_price: per_piece(&line.unit_price).map_err(|_| Failure::Unavailable)?,
                    article_version: line.article_version.clone(),
                })
            })
            .collect()
    }
}

impl Store {
    /// The latest purchases of this SKU, newest first, and whether older ones were left out.
    /// Drafts are not agreed yet and cancelled orders were not bought.
    pub(crate) async fn purchases(
        &self,
        scope: Scope,
        sku: &str,
    ) -> Result<(Vec<Purchase>, bool), Failure> {
        let mut filter = scoped(scope);
        filter.insert("lines.sku", sku);
        filter.insert(
            "state",
            doc! {"$in": ["issued", "partly_received", "received"]},
        );
        let records: Vec<Record> = self
            .orders
            .find(filter)
            .sort(doc! {"issued.issuedAt": -1, "_id": -1})
            .limit(MAX_ORDERS + 1)
            .max_time(DB_TIMEOUT)
            .await
            .map_err(|_| Failure::Unavailable)?
            .try_collect()
            .await
            .map_err(|_| Failure::Unavailable)?;
        let more = records.len() > MAX_ORDERS as usize;
        let mut purchases = Vec::new();
        for record in records.iter().take(MAX_ORDERS as usize) {
            purchases.extend(record.purchases(sku)?);
        }
        Ok((purchases, more))
    }
}
