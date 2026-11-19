//! Événements publiés par la Livraison sur l'Event Bus (SCRUM-104).
//!
//! Même enveloppe que la Commande (`order/src/messaging/event-envelope.ts`), clé de routage
//! égale au type. Format **provisoire** en attendant le catalogue commun (SCRUM-110).
//! Contrat détaillé : `docs/EVENTS.md`.

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::deliveries::model::{Delivery, StatusChange, from_bson};
use crate::deliveries::status::DeliveryStatus;

/// Clé de routage d'un changement de statut d'une livraison.
pub const DELIVERY_STATUS_CHANGED: &str = "delivery.status_changed";

/// Service émetteur, dans l'enveloppe.
pub const EVENT_SOURCE: &str = "delivery-service";

/// Contenu de `delivery.status_changed` (version 1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryStatusChangedV1 {
    pub delivery_id: String,
    pub order_id: String,
    pub order_number: String,
    pub restaurant_id: String,
    pub customer_id: String,
    pub from: DeliveryStatus,
    pub to: DeliveryStatus,
    pub changed_at: DateTime<Utc>,
    /// Raison donnée (échec de livraison) ; absente sinon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl DeliveryStatusChangedV1 {
    pub const VERSION: u32 = 1;

    /// Événement du passage de `delivery` (déjà modifiée) du statut `from` à `change.status`.
    pub fn new(delivery: &Delivery, from: DeliveryStatus, change: &StatusChange) -> Self {
        Self {
            delivery_id: delivery.id.clone(),
            order_id: delivery.order_id.clone(),
            order_number: delivery.order_number.clone(),
            restaurant_id: delivery.restaurant_id.clone(),
            customer_id: delivery.customer_id.clone(),
            from,
            to: change.status,
            changed_at: from_bson(change.at),
            reason: change.reason.clone(),
        }
    }
}

/// Enveloppe d'un événement publié.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingEnvelope<'a, T> {
    pub id: &'a str,
    #[serde(rename = "type")]
    pub event_type: &'a str,
    pub version: u32,
    /// ISO 8601 en UTC, à la milliseconde (comme la Commande).
    pub occurred_at: String,
    pub source: &'static str,
    pub data: &'a T,
}

impl<'a, T> OutgoingEnvelope<'a, T> {
    pub fn new(
        id: &'a str,
        event_type: &'a str,
        version: u32,
        occurred_at: DateTime<Utc>,
        data: &'a T,
    ) -> Self {
        Self {
            id,
            event_type,
            version,
            occurred_at: occurred_at.to_rfc3339_opts(SecondsFormat::Millis, true),
            source: EVENT_SOURCE,
            data,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deliveries::model::tests::delivery;

    fn utc(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value).unwrap().to_utc()
    }

    #[test]
    fn envelope_matches_the_order_service_format() {
        let mut delivery = delivery();
        delivery.status = DeliveryStatus::Failed;
        let change = StatusChange::by_user(
            DeliveryStatus::Failed,
            utc("2026-11-18T12:05:00Z"),
            "courier-1",
            Some("Client absent".to_string()),
        );
        let data = DeliveryStatusChangedV1::new(&delivery, DeliveryStatus::InDelivery, &change);
        let envelope = OutgoingEnvelope::new(
            "event-1",
            DELIVERY_STATUS_CHANGED,
            DeliveryStatusChangedV1::VERSION,
            utc("2026-11-18T12:05:00Z"),
            &data,
        );

        assert_eq!(
            serde_json::to_value(&envelope).unwrap(),
            serde_json::json!({
                "id": "event-1",
                "type": "delivery.status_changed",
                "version": 1,
                "occurredAt": "2026-11-18T12:05:00.000Z",
                "source": "delivery-service",
                "data": {
                    "deliveryId": delivery.id,
                    "orderId": "order-1",
                    "orderNumber": "GF-1",
                    "restaurantId": "restaurant-1",
                    "customerId": "customer-1",
                    "from": "in_delivery",
                    "to": "failed",
                    "changedAt": "2026-11-18T12:05:00Z",
                    "reason": "Client absent"
                }
            })
        );
    }

    #[test]
    fn reason_is_omitted_when_absent() {
        let change =
            StatusChange::from_event(DeliveryStatus::Scheduled, utc("2026-11-18T10:01:00Z"), "e");
        let data =
            DeliveryStatusChangedV1::new(&delivery(), DeliveryStatus::PendingPayment, &change);
        let json = serde_json::to_value(data).unwrap();
        assert!(json.get("reason").is_none());
        assert_eq!(json["from"], "pending_payment");
        assert_eq!(json["to"], "scheduled");
    }
}
