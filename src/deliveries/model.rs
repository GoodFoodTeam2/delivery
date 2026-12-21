//! Document d'une livraison, collection `deliveries`.

use chrono::{DateTime, Utc};
use mongodb::bson;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::deliveries::planning::Planned;
use crate::deliveries::status::DeliveryStatus;
use crate::events::order_events::{DeliveryAddress, DeliveryContact, DeliveryItem, OrderCreatedV1};

/// Livraison d'une commande. Les données de la commande utiles à la livraison (adresse,
/// contact, frais) sont copiées au moment de la création : historique figé.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    /// UUID v7 généré par la Livraison.
    #[serde(rename = "_id")]
    pub id: String,
    /// Référence externe vers la Commande (unique : une livraison par commande).
    pub order_id: String,
    pub order_number: String,
    pub restaurant_id: String,
    pub customer_id: String,
    pub status: DeliveryStatus,
    /// Créneau choisi par le client ; `null` : dès que possible.
    pub requested_at: Option<bson::DateTime>,
    /// Début du créneau de livraison retenu.
    pub scheduled_at: bson::DateTime,
    pub address: DeliveryAddress,
    pub contact: DeliveryContact,
    /// Vide pour les livraisons enregistrées avant la copie du contenu.
    #[serde(default)]
    pub items: Vec<DeliveryItem>,
    /// Frais de livraison, en centimes.
    pub delivery_fee_cents: i64,
    pub currency: String,
    /// Historique horodaté des statuts (frise de suivi du client).
    pub status_history: Vec<StatusChange>,
    /// Livreur affecté par le franchisé (SCRUM-105) ; `null` : pas encore affectée.
    /// Absent des documents écrits avant SCRUM-105.
    #[serde(default)]
    pub assignment: Option<Assignment>,
    pub created_at: bson::DateTime,
    pub updated_at: bson::DateTime,
}

/// Passage d'une livraison à un statut.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusChange {
    pub status: DeliveryStatus,
    pub at: bson::DateTime,
    /// Identifiant de l'événement de commande à l'origine du changement, s'il vient de la
    /// Commande.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    /// Identifiant de l'utilisateur à l'origine du changement, s'il vient de la route de
    /// statut (traçabilité ; jamais de donnée personnelle).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// Raison donnée (obligatoire pour un échec de livraison).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Affectation d'une livraison à un livreur.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Assignment {
    /// Identifiant (UUID) du livreur dans le service Auth.
    pub courier_id: String,
    pub assigned_at: bson::DateTime,
    /// Identifiant de l'utilisateur (franchisé ou administrateur) qui a affecté la livraison
    /// (traçabilité).
    pub assigned_by: String,
}

impl Assignment {
    pub fn new(courier_id: &str, at: DateTime<Utc>, by: &str) -> Self {
        Self {
            courier_id: courier_id.to_string(),
            assigned_at: to_bson(at),
            assigned_by: by.to_string(),
        }
    }
}

impl Delivery {
    /// Identifiant du livreur affecté, s'il y en a un.
    pub fn courier_id(&self) -> Option<&str> {
        self.assignment
            .as_ref()
            .map(|assignment| assignment.courier_id.as_str())
    }

    /// Heure de passage au statut `status`, d'après l'historique (le dernier passage).
    pub fn reached_at(&self, status: DeliveryStatus) -> Option<DateTime<Utc>> {
        self.status_history
            .iter()
            .rev()
            .find(|change| change.status == status)
            .map(|change| from_bson(change.at))
    }
}

impl StatusChange {
    /// Changement provoqué par un événement de la Commande.
    pub fn from_event(status: DeliveryStatus, at: DateTime<Utc>, event_id: &str) -> Self {
        Self {
            status,
            at: to_bson(at),
            event_id: Some(event_id.to_string()),
            by: None,
            reason: None,
        }
    }

    /// Changement demandé par un utilisateur sur la route de statut.
    pub fn by_user(
        status: DeliveryStatus,
        at: DateTime<Utc>,
        user_id: &str,
        reason: Option<String>,
    ) -> Self {
        Self {
            status,
            at: to_bson(at),
            event_id: None,
            by: Some(user_id.to_string()),
            reason,
        }
    }
}

impl Delivery {
    /// Nouvelle livraison, en attente du paiement de la commande.
    pub fn from_order(
        event_id: &str,
        order: &OrderCreatedV1,
        planned: Planned,
        now: DateTime<Utc>,
    ) -> Self {
        let now = to_bson(now);
        Self {
            id: Uuid::now_v7().to_string(),
            order_id: order.order_id.clone(),
            order_number: order.order_number.clone(),
            restaurant_id: order.restaurant_id.clone(),
            customer_id: order.customer_id.clone(),
            status: DeliveryStatus::PendingPayment,
            requested_at: planned.requested_at.map(to_bson),
            scheduled_at: to_bson(planned.scheduled_at),
            address: order.delivery.address.clone(),
            contact: order.delivery.contact.clone(),
            items: order.items.clone(),
            delivery_fee_cents: order.totals.shipping_total_cents,
            currency: order.currency.clone(),
            status_history: vec![StatusChange {
                status: DeliveryStatus::PendingPayment,
                at: now,
                event_id: Some(event_id.to_string()),
                by: None,
                reason: None,
            }],
            assignment: None,
            created_at: now,
            updated_at: now,
        }
    }
}

/// Date chrono → date BSON (stockée comme une vraie date MongoDB, en UTC, à la milliseconde).
pub fn to_bson(at: DateTime<Utc>) -> bson::DateTime {
    bson::DateTime::from_millis(at.timestamp_millis())
}

/// Date BSON → date chrono.
pub fn from_bson(at: bson::DateTime) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(at.timestamp_millis()).unwrap_or(DateTime::UNIX_EPOCH)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::events::order_events::OrderDelivery;
    use crate::events::order_events::OrderTotals;

    fn utc(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value).unwrap().to_utc()
    }

    fn order() -> OrderCreatedV1 {
        OrderCreatedV1 {
            order_id: "order-1".to_string(),
            order_number: "GF-1".to_string(),
            customer_id: "customer-1".to_string(),
            restaurant_id: "restaurant-1".to_string(),
            submitted_at: utc("2026-11-18T10:00:00Z"),
            currency: "EUR".to_string(),
            totals: OrderTotals {
                shipping_total_cents: 290,
            },
            items: vec![],
            delivery: OrderDelivery {
                address: DeliveryAddress {
                    line1: "12 rue de la Paix".to_string(),
                    line2: None,
                    postal_code: "31000".to_string(),
                    city: "Toulouse".to_string(),
                    country_iso_code: "FR".to_string(),
                    latitude: None,
                    longitude: None,
                    instructions: None,
                },
                contact: DeliveryContact {
                    first_name: "Jean".to_string(),
                    last_name: "Dupont".to_string(),
                    phone: "+33612345678".to_string(),
                },
                requested_at: None,
            },
        }
    }

    /// Livraison de test : commande `order-1` du client `customer-1`, en attente du paiement.
    pub(crate) fn delivery() -> Delivery {
        let planned = Planned {
            requested_at: None,
            scheduled_at: utc("2026-11-18T11:00:00Z"),
        };
        Delivery::from_order("event-1", &order(), planned, utc("2026-11-18T10:00:05Z"))
    }

    #[test]
    fn new_delivery_waits_for_payment_with_copied_order_data() {
        let planned = Planned {
            requested_at: None,
            scheduled_at: utc("2026-11-18T11:00:00Z"),
        };
        let now = utc("2026-11-18T10:00:05Z");
        let delivery = Delivery::from_order("event-1", &order(), planned, now);

        assert_eq!(delivery.status, DeliveryStatus::PendingPayment);
        assert_eq!(delivery.order_id, "order-1");
        assert_eq!(delivery.delivery_fee_cents, 290);
        assert_eq!(delivery.requested_at, None);
        assert_eq!(from_bson(delivery.scheduled_at), planned.scheduled_at);
        assert_eq!(delivery.status_history.len(), 1);
        assert_eq!(
            delivery.status_history[0].event_id.as_deref(),
            Some("event-1")
        );
        assert_eq!(from_bson(delivery.created_at), now);
        assert!(Uuid::parse_str(&delivery.id).is_ok_and(|id| id.get_version_num() == 7));
    }

    #[test]
    fn stored_document_uses_camel_case_and_bson_dates() {
        let planned = Planned {
            requested_at: Some(utc("2026-11-18T11:00:00Z")),
            scheduled_at: utc("2026-11-18T11:00:00Z"),
        };
        let delivery =
            Delivery::from_order("event-1", &order(), planned, utc("2026-11-18T10:00:05Z"));
        let document = bson::to_document(&delivery).unwrap();

        assert!(document.contains_key("_id"));
        assert_eq!(document.get_str("orderId").unwrap(), "order-1");
        assert_eq!(document.get_str("status").unwrap(), "pending_payment");
        assert!(document.get_datetime("scheduledAt").is_ok());
        assert!(document.get_datetime("requestedAt").is_ok());
        assert_eq!(
            document
                .get_document("address")
                .unwrap()
                .get_str("postalCode")
                .unwrap(),
            "31000"
        );
    }

    #[test]
    fn status_change_omits_empty_fields_and_reads_old_documents() {
        let change = StatusChange::by_user(
            DeliveryStatus::Failed,
            utc("2026-11-18T11:00:00Z"),
            "user-1",
            Some("Client absent".to_string()),
        );
        let document = bson::to_document(&change).unwrap();
        assert!(!document.contains_key("eventId"));
        assert_eq!(document.get_str("by").unwrap(), "user-1");
        assert_eq!(document.get_str("reason").unwrap(), "Client absent");

        // Document écrit avant SCRUM-104 : seulement status, at et eventId.
        let old = bson::doc! {
            "status": "scheduled",
            "at": to_bson(utc("2026-11-18T10:00:00Z")),
            "eventId": "event-1",
        };
        let change: StatusChange = bson::from_document(old).unwrap();
        assert_eq!(change.event_id.as_deref(), Some("event-1"));
        assert_eq!(change.by, None);
        assert_eq!(change.reason, None);
    }

    #[test]
    fn assignment_is_stored_and_old_documents_have_none() {
        let mut delivery = delivery();
        assert_eq!(delivery.courier_id(), None);
        delivery.assignment = Some(Assignment::new(
            "courier-1",
            utc("2026-11-18T10:30:00Z"),
            "franchisee-1",
        ));
        let mut document = bson::to_document(&delivery).unwrap();
        let assignment = document.get_document("assignment").unwrap();
        assert_eq!(assignment.get_str("courierId").unwrap(), "courier-1");
        assert_eq!(assignment.get_str("assignedBy").unwrap(), "franchisee-1");
        assert!(assignment.get_datetime("assignedAt").is_ok());
        let read: Delivery = bson::from_document(document.clone()).unwrap();
        assert_eq!(read.courier_id(), Some("courier-1"));

        // Document écrit avant SCRUM-105 : pas de champ `assignment`.
        document.remove("assignment");
        let old: Delivery = bson::from_document(document).unwrap();
        assert_eq!(old.assignment, None);
    }

    #[test]
    fn reached_at_reads_the_status_history() {
        let mut delivery = delivery();
        assert_eq!(
            delivery.reached_at(DeliveryStatus::PendingPayment),
            Some(utc("2026-11-18T10:00:05Z"))
        );
        assert_eq!(delivery.reached_at(DeliveryStatus::Delivered), None);
        delivery.status_history.push(StatusChange::by_user(
            DeliveryStatus::Delivered,
            utc("2026-11-18T11:20:00Z"),
            "courier-1",
            None,
        ));
        assert_eq!(
            delivery.reached_at(DeliveryStatus::Delivered),
            Some(utc("2026-11-18T11:20:00Z"))
        );
    }

    #[test]
    fn bson_dates_round_trip_to_the_millisecond() {
        let at = utc("2026-11-18T10:00:05.123Z");
        assert_eq!(from_bson(to_bson(at)), at);
    }
}
