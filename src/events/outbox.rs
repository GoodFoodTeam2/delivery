//! Outbox transactionnel des événements de la Livraison, collection `delivery_events`.
//!
//! Un changement de statut et son événement sont écrits dans la **même transaction**
//! MongoDB (`deliveries::service`) : aucun événement perdu si RabbitMQ est indisponible, aucun
//! événement publié pour un changement annulé. Le relais (`events::relay`) publie ensuite les
//! événements en attente. Même modèle que la Commande (`order_events`).

use chrono::{DateTime, Duration, Utc};
use mongodb::bson::{self, doc};
use mongodb::options::{IndexOptions, ReturnDocument};
use mongodb::{ClientSession, Collection, Database, IndexModel};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::deliveries::model::{from_bson, to_bson};
use crate::events::delivery_events::{DELIVERY_STATUS_CHANGED, DeliveryStatusChangedV1};

pub const COLLECTION: &str = "delivery_events";

/// Durée de réservation d'un événement par une instance pendant sa publication.
pub const LOCK_DURATION: Duration = Duration::seconds(30);

/// Délai maximal entre deux tentatives de publication d'un événement en échec.
pub const MAX_RETRY_DELAY: Duration = Duration::seconds(60);

/// Événement en attente de publication (ou déjà publié).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxEvent {
    /// UUID v7, repris comme `id` de l'enveloppe et `messageId` AMQP.
    #[serde(rename = "_id")]
    pub id: String,
    /// Type de l'événement, utilisé comme clé de routage.
    #[serde(rename = "type")]
    pub event_type: String,
    pub version: u32,
    pub occurred_at: bson::DateTime,
    pub payload: DeliveryStatusChangedV1,
    /// `null` tant que l'événement n'est pas publié.
    pub published_at: Option<bson::DateTime>,
    /// Réservé par une instance jusqu'à cette date (publication en cours ou nouvel essai).
    pub locked_until: Option<bson::DateTime>,
    pub publish_attempts: u32,
    pub last_error: Option<String>,
}

impl OutboxEvent {
    pub fn status_changed(payload: DeliveryStatusChangedV1, occurred_at: DateTime<Utc>) -> Self {
        Self {
            id: Uuid::now_v7().to_string(),
            event_type: DELIVERY_STATUS_CHANGED.to_string(),
            version: DeliveryStatusChangedV1::VERSION,
            occurred_at: to_bson(occurred_at),
            payload,
            published_at: None,
            locked_until: None,
            publish_attempts: 0,
            last_error: None,
        }
    }

    pub fn occurred_at(&self) -> DateTime<Utc> {
        from_bson(self.occurred_at)
    }
}

pub fn collection(db: &Database) -> Collection<OutboxEvent> {
    db.collection(COLLECTION)
}

/// Index de recherche des événements en attente, dans l'ordre.
pub async fn ensure_indexes(db: &Database) -> mongodb::error::Result<()> {
    let pending = IndexModel::builder()
        .keys(doc! { "publishedAt": 1, "occurredAt": 1 })
        .options(
            IndexOptions::builder()
                .name("publishedAt_occurredAt".to_string())
                .build(),
        )
        .build();
    collection(db).create_index(pending).await?;
    Ok(())
}

/// Ajoute un événement dans la transaction en cours.
pub async fn insert(
    db: &Database,
    event: &OutboxEvent,
    session: &mut ClientSession,
) -> mongodb::error::Result<()> {
    collection(db).insert_one(event).session(session).await?;
    Ok(())
}

/// Réserve le plus ancien événement en attente et libre, pour `LOCK_DURATION`.
/// Plusieurs instances peuvent tourner : un événement n'est réservé que par une seule.
pub async fn claim_next(
    db: &Database,
    now: DateTime<Utc>,
) -> mongodb::error::Result<Option<OutboxEvent>> {
    let now_bson = to_bson(now);
    collection(db)
        .find_one_and_update(
            doc! {
                "publishedAt": null,
                "$or": [{ "lockedUntil": null }, { "lockedUntil": { "$lte": now_bson } }],
            },
            doc! { "$set": { "lockedUntil": to_bson(now + LOCK_DURATION) } },
        )
        .sort(doc! { "occurredAt": 1 })
        .return_document(ReturnDocument::After)
        .await
}

pub async fn mark_published(
    db: &Database,
    id: &str,
    now: DateTime<Utc>,
) -> mongodb::error::Result<()> {
    collection(db)
        .update_one(
            doc! { "_id": id },
            doc! { "$set": { "publishedAt": to_bson(now), "lockedUntil": null, "lastError": null } },
        )
        .await?;
    Ok(())
}

/// Publication échouée : nouvel essai après un délai croissant.
pub async fn mark_failed(
    db: &Database,
    event: &OutboxEvent,
    error: &str,
    now: DateTime<Utc>,
) -> mongodb::error::Result<()> {
    let attempts = event.publish_attempts + 1;
    collection(db)
        .update_one(
            doc! { "_id": &event.id },
            doc! {
                "$set": {
                    "lockedUntil": to_bson(now + retry_delay(attempts)),
                    "lastError": error,
                },
                "$inc": { "publishAttempts": 1 },
            },
        )
        .await?;
    Ok(())
}

/// Délai avant un nouvel essai : 2 s, 4 s, 8 s… jusqu'à `MAX_RETRY_DELAY`.
pub fn retry_delay(attempts: u32) -> Duration {
    let seconds = 2_i64.saturating_pow(attempts.min(16));
    Duration::seconds(seconds).min(MAX_RETRY_DELAY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deliveries::model::StatusChange;
    use crate::deliveries::model::tests::delivery;
    use crate::deliveries::status::DeliveryStatus;

    #[test]
    fn retry_delay_grows_up_to_one_minute() {
        assert_eq!(retry_delay(1), Duration::seconds(2));
        assert_eq!(retry_delay(2), Duration::seconds(4));
        assert_eq!(retry_delay(5), Duration::seconds(32));
        assert_eq!(retry_delay(6), MAX_RETRY_DELAY);
        assert_eq!(retry_delay(u32::MAX), MAX_RETRY_DELAY);
    }

    #[test]
    fn new_event_is_pending_and_stored_in_camel_case() {
        let at = DateTime::parse_from_rfc3339("2026-11-18T10:01:00Z")
            .unwrap()
            .to_utc();
        let change = StatusChange::from_event(DeliveryStatus::Scheduled, at, "e");
        let payload =
            DeliveryStatusChangedV1::new(&delivery(), DeliveryStatus::PendingPayment, &change);
        let event = OutboxEvent::status_changed(payload, at);

        let document = bson::to_document(&event).unwrap();
        assert_eq!(document.get_str("type").unwrap(), "delivery.status_changed");
        assert!(document.get_datetime("occurredAt").is_ok());
        assert!(document.is_null("publishedAt"));
        assert!(document.is_null("lockedUntil"));
        assert_eq!(
            document
                .get_document("payload")
                .unwrap()
                .get_str("to")
                .unwrap(),
            "scheduled"
        );
        assert_eq!(event.occurred_at(), at);
    }
}
