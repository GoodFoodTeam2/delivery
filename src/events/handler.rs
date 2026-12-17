//! Traitement d'un événement de commande reçu sur l'Event Bus (SCRUM-103, SCRUM-104).
//! Effet de chaque statut de commande sur la livraison : `deliveries::status`.
//!
//! | Situation                                                     | Décision            |
//! | ------------------------------------------------------------- | ------------------- |
//! | Traité, ou déjà traité (message rejoué)                       | acquitter           |
//! | Message illisible, version inconnue                           | file d'erreurs      |
//! | Restaurant inconnu, créneau incohérent, aucun créneau         | file d'erreurs      |
//! | Changement de statut d'une commande sans livraison (pas encore créée ou refusée) | remise en file, puis file d'erreurs après 10 essais |
//! | MongoDB ou Catalogue indisponible                             | nouvel essai sur place, sans limite |

use std::fmt::Display;
use std::time::Duration;

use chrono::Utc;
use mongodb::Database;
use serde::de::DeserializeOwned;

use crate::catalogue::{CatalogueClient, CatalogueError};
use crate::deliveries::model::{Delivery, StatusChange};
use crate::deliveries::repository::{self, DeliveryKey, InsertOutcome};
use crate::deliveries::status::{Transition, transition};
use crate::deliveries::{planning, service};
use crate::events::order_events::{
    Envelope, ORDER_CREATED, ORDER_STATUS_CHANGED, OrderCreatedV1, OrderStatusChangedV1,
};

/// Version des contenus d'événements prise en charge.
const SUPPORTED_VERSION: u32 = 1;

/// Nombre maximal de relectures quand une autre instance modifie la même livraison.
const MAX_CONFLICT_RETRIES: usize = 3;

/// Décision sur un message, appliquée par le consommateur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Traité (ou sans effet) : retirer le message de la file.
    Ack,
    /// Refusé définitivement : vers la file d'erreurs.
    Reject(String),
    /// Réessayer plus tard : remettre en file (vers la file d'erreurs après 10 essais).
    Requeue(String),
}

/// Délais des nouveaux essais.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryDelays {
    /// Premier délai avant un nouvel essai (MongoDB ou Catalogue indisponible), doublé à
    /// chaque essai jusqu'à `max`.
    pub initial: Duration,
    pub max: Duration,
    /// Attente avant de remettre un message en file.
    pub requeue: Duration,
}

impl Default for RetryDelays {
    fn default() -> Self {
        Self {
            initial: Duration::from_secs(1),
            max: Duration::from_secs(30),
            requeue: Duration::from_secs(2),
        }
    }
}

/// Traite les événements de commande.
#[derive(Debug, Clone)]
pub struct OrderEventHandler {
    db: Database,
    catalogue: CatalogueClient,
    delays: RetryDelays,
}

impl OrderEventHandler {
    pub fn new(db: Database, catalogue: CatalogueClient, delays: RetryDelays) -> Self {
        Self {
            db,
            catalogue,
            delays,
        }
    }

    pub fn delays(&self) -> RetryDelays {
        self.delays
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    /// Traite un message reçu avec la clé de routage `routing_key`.
    pub async fn handle(&self, routing_key: &str, payload: &[u8]) -> Outcome {
        match routing_key {
            ORDER_CREATED => match parse::<OrderCreatedV1>(payload) {
                Ok(event) => self.on_order_created(event).await,
                Err(outcome) => outcome,
            },
            ORDER_STATUS_CHANGED => match parse::<OrderStatusChangedV1>(payload) {
                Ok(event) => self.on_order_status_changed(event).await,
                Err(outcome) => outcome,
            },
            // La file n'est liée qu'aux deux clés ci-dessus : rien d'autre ne devrait arriver.
            other => {
                tracing::warn!(routing_key = other, "événement ignoré");
                Outcome::Ack
            }
        }
    }

    async fn on_order_created(&self, event: Envelope<OrderCreatedV1>) -> Outcome {
        let order = &event.data;

        let mut backoff = Backoff::new(self.delays);
        let restaurant = loop {
            match self
                .catalogue
                .get_restaurant(&order.restaurant_id, None)
                .await
            {
                Ok(restaurant) => break restaurant,
                Err(CatalogueError::Unavailable(err)) => backoff.wait("Catalogue", &err).await,
                Err(err @ CatalogueError::InvalidResponse(_)) => {
                    return Outcome::Reject(err.to_string());
                }
            }
        };
        let Some(restaurant) = restaurant else {
            return Outcome::Reject(format!(
                "restaurant {} inconnu du Catalogue",
                order.restaurant_id
            ));
        };

        let planned = match planning::plan(
            &restaurant.schedule(),
            order.delivery.requested_at,
            order.submitted_at,
        ) {
            Ok(planned) => planned,
            Err(err) => return Outcome::Reject(err.to_string()),
        };

        let delivery = Delivery::from_order(&event.id, order, planned, Utc::now());
        let mut backoff = Backoff::new(self.delays);
        let inserted = loop {
            match repository::insert(&self.db, &delivery).await {
                Ok(inserted) => break inserted,
                Err(err) => backoff.wait("MongoDB", &err).await,
            }
        };

        match inserted {
            InsertOutcome::Created => tracing::info!(
                order_id = %order.order_id,
                delivery_id = %delivery.id,
                scheduled_at = %planned.scheduled_at,
                asap = planned.requested_at.is_none(),
                "livraison créée, en attente du paiement"
            ),
            InsertOutcome::AlreadyExists => tracing::info!(
                order_id = %order.order_id,
                "livraison déjà créée pour cette commande (événement rejoué)"
            ),
        }
        Outcome::Ack
    }

    async fn on_order_status_changed(&self, event: Envelope<OrderStatusChangedV1>) -> Outcome {
        let order_id = &event.data.order_id;

        for _ in 0..MAX_CONFLICT_RETRIES {
            let mut backoff = Backoff::new(self.delays);
            let delivery = loop {
                match repository::find_by_order_id(&self.db, order_id).await {
                    Ok(delivery) => break delivery,
                    Err(err) => backoff.wait("MongoDB", &err).await,
                }
            };
            let Some(delivery) = delivery else {
                return Outcome::Requeue(format!("aucune livraison pour la commande {order_id}"));
            };

            let next = match transition(delivery.status, event.data.to) {
                Transition::Apply(next) => next,
                Transition::AlreadyDone | Transition::Ignored => return Outcome::Ack,
                Transition::NotAllowed { from, to } => {
                    tracing::warn!(
                        order_id = %order_id,
                        from = from.as_str(),
                        to = to.as_str(),
                        "changement de statut de livraison impossible, ignoré"
                    );
                    return Outcome::Ack;
                }
            };

            let change = StatusChange::from_event(next, Utc::now(), &event.id);
            let mut backoff = Backoff::new(self.delays);
            let updated = loop {
                let key = DeliveryKey::OrderId(order_id);
                match service::change_status(&self.db, key, delivery.status, &change).await {
                    Ok(updated) => break updated.is_some(),
                    Err(err) => backoff.wait("MongoDB", &err).await,
                }
            };
            if updated {
                tracing::info!(
                    order_id = %order_id,
                    delivery_id = %delivery.id,
                    status = next.as_str(),
                    "statut de la livraison mis à jour"
                );
                return Outcome::Ack;
            }
            // Modifiée entre-temps par une autre instance : relire et décider à nouveau.
        }
        Outcome::Requeue(format!(
            "livraison de la commande {order_id} modifiée en parallèle"
        ))
    }
}

/// Lit l'enveloppe et son contenu. Un message illisible ou d'une version inconnue est refusé.
fn parse<T: DeserializeOwned>(payload: &[u8]) -> Result<Envelope<T>, Outcome> {
    let event: Envelope<T> = serde_json::from_slice(payload)
        .map_err(|err| Outcome::Reject(format!("message illisible : {err}")))?;
    if event.version != SUPPORTED_VERSION {
        return Err(Outcome::Reject(format!(
            "version {} de {} non prise en charge",
            event.version, event.event_type
        )));
    }
    Ok(event)
}

/// Attente croissante entre deux essais d'une opération sur une dépendance indisponible.
struct Backoff {
    next: Duration,
    max: Duration,
}

impl Backoff {
    fn new(delays: RetryDelays) -> Self {
        Self {
            next: delays.initial,
            max: delays.max,
        }
    }

    async fn wait(&mut self, dependency: &str, error: &(dyn Display + Sync)) {
        tracing::warn!(
            error = %error,
            retry_in_ms = self.next.as_millis() as u64,
            "{dependency} indisponible, nouvel essai"
        );
        tokio::time::sleep(self.next).await;
        self.next = (self.next * 2).min(self.max);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unreadable_message() {
        let outcome = parse::<OrderCreatedV1>(b"pas du json").unwrap_err();
        assert!(
            matches!(outcome, Outcome::Reject(reason) if reason.starts_with("message illisible"))
        );
    }

    #[test]
    fn rejects_unsupported_version() {
        let payload = serde_json::json!({
            "id": "event-1",
            "type": "order.status_changed",
            "version": 2,
            "occurredAt": "2026-11-18T10:00:00Z",
            "source": "order-service",
            "data": {
                "orderId": "order-1",
                "from": "created",
                "to": "paid",
                "changedAt": "2026-11-18T10:00:00Z"
            }
        });
        let outcome =
            parse::<OrderStatusChangedV1>(&serde_json::to_vec(&payload).unwrap()).unwrap_err();
        assert_eq!(
            outcome,
            Outcome::Reject("version 2 de order.status_changed non prise en charge".to_string())
        );
    }

    #[tokio::test]
    async fn backoff_doubles_up_to_max() {
        let mut backoff = Backoff::new(RetryDelays {
            initial: Duration::from_millis(1),
            max: Duration::from_millis(3),
            requeue: Duration::ZERO,
        });
        backoff.wait("test", &"indisponible").await;
        assert_eq!(backoff.next, Duration::from_millis(2));
        backoff.wait("test", &"indisponible").await;
        assert_eq!(backoff.next, Duration::from_millis(3));
    }
}
