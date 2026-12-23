//! Working time on orders, one record per entry. A removed entry stays with who removed it and
//! when, but no read shows it.
use super::{Status, Store, after_timestamp, duplicate_key, order_filter, scoped};
use crate::working_time::{Entry, Work};
use futures_util::TryStreamExt;
use mongodb::{
    Collection, Database, IndexModel,
    bson::{Document, doc},
    error::Error,
    options::{CollectionOptions, IndexOptions, ReadConcern, WriteConcern},
};
use nabs_identity::Scope;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

/// Far above what an order of a small company takes, so one read stays small.
const MAX_ENTRIES: u64 = 1000;

#[derive(Deserialize, Serialize)]
struct Saved {
    tenant_id: String,
    organization_id: String,
    #[serde(with = "uuid::serde::hyphenated")]
    order_id: Uuid,
    entry: Entry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    removed: Option<Removed>,
}

#[derive(Deserialize, Serialize)]
struct Removed {
    at: String,
    by: String,
}

pub(crate) enum Recorded {
    Created(Entry),
    /// The same entry was recorded before.
    Before(Entry),
    /// No such order or line in the caller's scope.
    Missing,
    /// The ID was used for another entry.
    Conflict,
    /// The order is not confirmed or holds too many entries.
    Rejected,
}

pub(super) async fn indexes(db: &Database) -> Result<(), Error> {
    let index = |last: &str, unique| {
        IndexModel::builder()
            .keys(doc! {"tenant_id": 1, "organization_id": 1, last: 1})
            .options(IndexOptions::builder().unique(unique).build())
            .build()
    };
    collection(db)
        .create_indexes([index("entry.id", true), index("order_id", false)])
        .await?;
    Ok(())
}

fn collection(db: &Database) -> Collection<Saved> {
    db.collection_with_options(
        "working_time",
        CollectionOptions::builder()
            .read_concern(ReadConcern::majority())
            .write_concern(WriteConcern::majority())
            .build(),
    )
}

fn shown(scope: Scope, order: Uuid) -> Document {
    let mut filter = scoped(scope);
    filter.insert("order_id", order.to_string());
    filter.insert("removed", doc! {"$exists": false});
    filter
}

impl Store {
    /// The work on an order, the latest day first; `None` without such an order.
    pub(crate) async fn working_time(
        &self,
        scope: Scope,
        order: Uuid,
    ) -> Result<Option<Vec<Entry>>, Error> {
        if self.get(scope, order).await?.is_none() {
            return Ok(None);
        }
        let entries = collection(&self.db)
            .find(shown(scope, order))
            .sort(doc! {"entry.worked_on": -1, "entry.recorded_at": -1})
            .await?
            .map_ok(|saved| saved.entry)
            .try_collect()
            .await?;
        Ok(Some(entries))
    }

    pub(crate) async fn record_work(
        &self,
        (scope, name): (Scope, Option<String>),
        order: Uuid,
        work: Work,
    ) -> Result<Recorded, Error> {
        if let Some(before) = self.recorded_before(scope, order, &work).await? {
            return Ok(before);
        }
        let Some(current) = self
            .orders
            .find_one(order_filter(scope, order))
            .await?
            .map(|saved| saved.current())
        else {
            return Ok(Recorded::Missing);
        };
        let mut lines = current.offer().lines().iter();
        if !lines.any(|line| line.id == work.line_id) {
            return Ok(Recorded::Missing);
        }
        let entries = collection(&self.db);
        if current.status() != Status::Confirmed
            || entries.count_documents(shown(scope, order)).await? >= MAX_ENTRIES
        {
            return Ok(Recorded::Rejected);
        }
        let saved = Saved {
            tenant_id: scope.tenant.to_string(),
            organization_id: scope.organization.to_string(),
            order_id: order,
            entry: Entry {
                work,
                worked_by: scope.actor,
                worked_by_name: name,
                recorded_at: after_timestamp(OffsetDateTime::now_utc())?,
            },
            removed: None,
        };
        match entries.insert_one(&saved).await {
            Ok(_) => Ok(Recorded::Created(saved.entry)),
            Err(error) if duplicate_key(&error) => Ok(self
                .recorded_before(scope, order, &saved.entry.work)
                .await?
                .unwrap_or(Recorded::Conflict)),
            Err(error) => Err(error),
        }
    }

    async fn recorded_before(
        &self,
        scope: Scope,
        order: Uuid,
        work: &Work,
    ) -> Result<Option<Recorded>, Error> {
        let mut filter = scoped(scope);
        filter.insert("entry.id", work.id.to_string());
        Ok(collection(&self.db).find_one(filter).await?.map(|saved| {
            let same = saved.order_id == order
                && saved.removed.is_none()
                && saved.entry.worked_by == scope.actor
                && saved.entry.work == *work;
            if same {
                Recorded::Before(saved.entry)
            } else {
                Recorded::Conflict
            }
        }))
    }

    /// `false` without such an entry on the order.
    pub(crate) async fn remove_work(
        &self,
        scope: Scope,
        order: Uuid,
        entry: Uuid,
    ) -> Result<bool, Error> {
        let entries = collection(&self.db);
        let mut filter = shown(scope, order);
        filter.insert("entry.id", entry.to_string());
        let removed = doc! {"$set": {"removed": {
            "at": after_timestamp(OffsetDateTime::now_utc())?,
            "by": scope.actor.to_string(),
        }}};
        if entries
            .update_one(filter.clone(), removed)
            .await?
            .matched_count
            == 1
        {
            return Ok(true);
        }
        filter.remove("removed");
        Ok(entries.find_one(filter).await?.is_some())
    }
}
