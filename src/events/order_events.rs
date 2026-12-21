//! Événements publiés par la Commande sur l'Event Bus et consommés par la Livraison.
//!
//! Contrat : catalogue d'événements commun du dépôt `gateway` (`docs/EVENTS.md`,
//! SCRUM-110). Seuls les champs utiles à la Livraison sont lus ; les autres sont ignorés.
//! Usage par la Livraison : `docs/EVENTS.md` de ce dépôt.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Clé de routage de la création d'une commande.
pub const ORDER_CREATED: &str = "order.created";
/// Clé de routage d'un changement de statut d'une commande.
pub const ORDER_STATUS_CHANGED: &str = "order.status_changed";

/// Enveloppe commune des messages de l'Event Bus.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Envelope<T> {
    /// Identifiant unique de l'événement (UUID v7).
    pub id: String,
    /// Type de l'événement, identique à la clé de routage.
    #[serde(rename = "type")]
    pub event_type: String,
    /// Version du contenu de `data` pour ce type.
    pub version: u32,
    pub occurred_at: DateTime<Utc>,
    /// Service émetteur.
    pub source: String,
    pub data: T,
}

/// Contenu de `order.created` (version 1).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderCreatedV1 {
    pub order_id: String,
    pub order_number: String,
    pub customer_id: String,
    pub restaurant_id: String,
    /// Validation de la commande : référence pour vérifier le créneau demandé.
    pub submitted_at: DateTime<Utc>,
    pub currency: String,
    pub totals: OrderTotals,
    #[serde(default)]
    pub items: Vec<DeliveryItem>,
    pub delivery: OrderDelivery,
}

/// Contenu du colis à emporter, sans prix ni données de paiement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryItem {
    pub name: String,
    pub quantity: u32,
    #[serde(default)]
    pub choices: Vec<DeliveryItemChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryItemChoice {
    pub option_label: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderTotals {
    /// Frais de livraison, en centimes.
    pub shipping_total_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderDelivery {
    pub address: DeliveryAddress,
    pub contact: DeliveryContact,
    /// Début du créneau choisi par le client (ISO 8601). Absent ou `null` : dès que possible.
    /// Champ demandé à la Commande (SCRUM-103), ajout compatible avec la version 1.
    #[serde(default)]
    pub requested_at: Option<DateTime<Utc>>,
}

/// Copié tel quel dans la livraison.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryAddress {
    pub line1: String,
    #[serde(default)]
    pub line2: Option<String>,
    pub postal_code: String,
    pub city: String,
    pub country_iso_code: String,
    /// Coordonnées facultatives de la destination (degrés décimaux).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latitude: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub longitude: Option<f64>,
    /// Indications pour le livreur (digicode, étage…).
    #[serde(default)]
    pub instructions: Option<String>,
}

/// Copié tel quel dans la livraison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryContact {
    pub first_name: String,
    pub last_name: String,
    pub phone: String,
}

/// Contenu de `order.status_changed` (version 1).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderStatusChangedV1 {
    pub order_id: String,
    pub from: OrderStatus,
    pub to: OrderStatus,
    pub changed_at: DateTime<Utc>,
}

/// Statut d'une commande (cycle de vie défini par la Commande, SCRUM-99).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderStatus {
    Created,
    Paid,
    Preparing,
    Completed,
    Cancelled,
    /// Statut ajouté plus tard par la Commande : ignoré par la Livraison.
    #[serde(other)]
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Message `order.created` tel que publié par la Commande (champs en trop compris).
    fn order_created_json() -> serde_json::Value {
        serde_json::json!({
            "id": "0194f3b0-1111-7000-8000-000000000001",
            "type": "order.created",
            "version": 1,
            "occurredAt": "2026-11-18T10:00:00.000Z",
            "source": "order-service",
            "data": {
                "orderId": "0194f3b0-2222-7000-8000-000000000001",
                "orderNumber": "GF-20261118-0001",
                "status": "created",
                "customerId": "0194f3b0-3333-7000-8000-000000000001",
                "restaurantId": "0194f3b0-0000-7000-8000-000000000001",
                "restaurantName": "Smash Capitole",
                "submittedAt": "2026-11-18T10:00:00.000Z",
                "currency": "EUR",
                "totals": {
                    "itemsTotalCents": 2380,
                    "shippingTotalCents": 290,
                    "discountTotalCents": 0,
                    "taxTotalCents": 0,
                    "grandTotalCents": 2670
                },
                "items": [],
                "promotions": [],
                "delivery": {
                    "address": {
                        "line1": "12 rue de la Paix",
                        "line2": null,
                        "postalCode": "31000",
                        "city": "Toulouse",
                        "countryIsoCode": "FR",
                        "instructions": "Digicode 1234"
                    },
                    "contact": { "firstName": "Jean", "lastName": "Dupont", "phone": "+33612345678" },
                    "requestedAt": "2026-11-18T12:00:00+01:00"
                }
            }
        })
    }

    #[test]
    fn reads_order_created_and_ignores_other_fields() {
        let event: Envelope<OrderCreatedV1> = serde_json::from_value(order_created_json()).unwrap();
        assert_eq!(event.event_type, ORDER_CREATED);
        assert_eq!(event.version, 1);
        assert_eq!(event.data.order_number, "GF-20261118-0001");
        assert_eq!(event.data.totals.shipping_total_cents, 290);
        assert_eq!(event.data.delivery.address.line2, None);
        assert_eq!(
            event.data.delivery.address.instructions.as_deref(),
            Some("Digicode 1234")
        );
        assert_eq!(
            event.data.delivery.requested_at,
            Some("2026-11-18T11:00:00Z".parse().unwrap())
        );
    }

    #[test]
    fn requested_at_is_optional() {
        let mut json = order_created_json();
        json["data"]["delivery"]
            .as_object_mut()
            .unwrap()
            .remove("requestedAt");
        let event: Envelope<OrderCreatedV1> = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(event.data.delivery.requested_at, None);

        json["data"]["delivery"]["requestedAt"] = serde_json::Value::Null;
        let event: Envelope<OrderCreatedV1> = serde_json::from_value(json).unwrap();
        assert_eq!(event.data.delivery.requested_at, None);
    }

    #[test]
    fn reads_optional_destination_coordinates() {
        let json = order_created_json();
        let legacy: Envelope<OrderCreatedV1> = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(legacy.data.delivery.address.latitude, None);
        assert_eq!(legacy.data.delivery.address.longitude, None);

        let mut located = json;
        located["data"]["delivery"]["address"]["latitude"] = serde_json::json!(43.6);
        located["data"]["delivery"]["address"]["longitude"] = serde_json::json!(1.44);
        let event: Envelope<OrderCreatedV1> = serde_json::from_value(located).unwrap();
        assert_eq!(event.data.delivery.address.latitude, Some(43.6));
        assert_eq!(event.data.delivery.address.longitude, Some(1.44));
    }

    #[test]
    fn rejects_order_created_without_address() {
        let mut json = order_created_json();
        json["data"]["delivery"]
            .as_object_mut()
            .unwrap()
            .remove("address");
        assert!(serde_json::from_value::<Envelope<OrderCreatedV1>>(json).is_err());
    }

    #[test]
    fn reads_order_status_changed() {
        let json = serde_json::json!({
            "id": "0194f3b0-1111-7000-8000-000000000002",
            "type": "order.status_changed",
            "version": 1,
            "occurredAt": "2026-11-18T10:01:00.000Z",
            "source": "order-service",
            "data": {
                "orderId": "0194f3b0-2222-7000-8000-000000000001",
                "orderNumber": "GF-20261118-0001",
                "customerId": "0194f3b0-3333-7000-8000-000000000001",
                "restaurantId": "0194f3b0-0000-7000-8000-000000000001",
                "from": "created",
                "to": "paid",
                "changedAt": "2026-11-18T10:01:00.000Z",
                "currency": "EUR",
                "grandTotalCents": 2670
            }
        });
        let event: Envelope<OrderStatusChangedV1> = serde_json::from_value(json).unwrap();
        assert_eq!(event.data.from, OrderStatus::Created);
        assert_eq!(event.data.to, OrderStatus::Paid);
    }

    #[test]
    fn unknown_order_status_is_tolerated() {
        let status: OrderStatus = serde_json::from_value("refunded".into()).unwrap();
        assert_eq!(status, OrderStatus::Unknown);
    }
}
