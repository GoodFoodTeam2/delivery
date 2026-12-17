//! Consommation des événements de commande sur RabbitMQ, en tâche de fond.
//!
//! - Reconnexion automatique (attente croissante jusqu'à 30 s) si RabbitMQ est indisponible.
//! - Au plus `PREFETCH` messages en cours ; un message n'est acquitté qu'une fois traité :
//!   un arrêt du service pendant un traitement ne perd pas le message (il sera relivré).
//! - Livraison « au moins une fois » : le traitement est idempotent (voir `handler`).
//! - Un message remis en file plus de `MAX_REQUEUES` fois part dans la file d'erreurs.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_lite::StreamExt;
use lapin::options::{
    BasicAckOptions, BasicConsumeOptions, BasicNackOptions, BasicQosOptions, BasicRejectOptions,
};
use lapin::types::{AMQPValue, FieldTable};
use lapin::{BasicProperties, Connection, ConnectionProperties};

use crate::deliveries::repository;
use crate::events::handler::{OrderEventHandler, Outcome};
use crate::events::topology::Topology;

/// Nombre maximal de messages reçus et pas encore acquittés.
const PREFETCH: u16 = 10;

/// Attente maximale entre deux tentatives de connexion.
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);

/// Nombre de remises en file d'un message avant son envoi dans la file d'erreurs.
///
/// Compté par le consommateur avec l'en-tête `x-acquired-count` : depuis RabbitMQ 4, un
/// `nack` avec remise en file n'incrémente pas `x-delivery-count`, donc `x-delivery-limit`
/// ne s'applique pas à ce cas (elle protège seulement d'un service qui plante en boucle).
pub const MAX_REQUEUES: i64 = 10;

/// État de la connexion à l'Event Bus, partagé avec la route de santé.
#[derive(Debug, Clone, Default)]
pub struct EventBusStatus(Arc<AtomicBool>);

impl EventBusStatus {
    pub fn is_up(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub fn set_up(&self, up: bool) {
        self.0.store(up, Ordering::Relaxed);
    }
}

/// Consommateur des événements de commande.
pub struct OrderEventsConsumer {
    url: String,
    topology: Topology,
    handler: OrderEventHandler,
    status: EventBusStatus,
}

impl OrderEventsConsumer {
    pub fn new(
        url: String,
        topology: Topology,
        handler: OrderEventHandler,
        status: EventBusStatus,
    ) -> Self {
        Self {
            url,
            topology,
            handler,
            status,
        }
    }

    /// Consomme les événements jusqu'à l'arrêt du service (tâche abandonnée par `main`).
    pub async fn run(self) {
        let mut delay = self.handler.delays().initial;
        loop {
            match self.consume().await {
                // Un consommateur arrêté côté RabbitMQ (file supprimée, arrêt du broker).
                Ok(()) => tracing::warn!("consommation des événements interrompue par RabbitMQ"),
                Err(err) => tracing::warn!(error = %err, "Event Bus (RabbitMQ) indisponible"),
            }
            if self.status.is_up() {
                // La connexion avait abouti : repartir d'une attente courte.
                delay = self.handler.delays().initial;
            }
            self.status.set_up(false);
            tracing::info!(
                retry_in_ms = delay.as_millis() as u64,
                "reconnexion à l'Event Bus"
            );
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(MAX_RECONNECT_DELAY);
        }
    }

    /// Une session : connexion, déclaration de la topologie, puis traitement des messages
    /// jusqu'à la fermeture de la connexion.
    async fn consume(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let properties = ConnectionProperties::default().with_connection_name("delivery".into());
        let connection = Connection::connect(&self.url, properties).await?;
        let channel = connection.create_channel().await?;
        self.topology.declare(&channel).await?;
        // Index unique avant tout traitement : une seule livraison par commande.
        repository::ensure_indexes(self.handler.db()).await?;
        channel
            .basic_qos(PREFETCH, BasicQosOptions::default())
            .await?;

        let mut messages = channel
            .basic_consume(
                self.topology.queue.as_str().into(),
                "delivery".into(),
                BasicConsumeOptions::default(),
                FieldTable::default(),
            )
            .await?;
        self.status.set_up(true);
        tracing::info!(queue = %self.topology.queue, "connecté à l'Event Bus, en attente d'événements");

        while let Some(message) = messages.next().await {
            let message = message?;
            let routing_key = message.routing_key.as_str();
            match self.handler.handle(routing_key, &message.data).await {
                Outcome::Ack => {
                    message.ack(BasicAckOptions::default()).await?;
                }
                Outcome::Reject(reason) => {
                    tracing::error!(
                        routing_key,
                        message_id = ?message.properties.message_id(),
                        reason = %reason,
                        "événement refusé, envoyé dans la file d'erreurs"
                    );
                    message
                        .reject(BasicRejectOptions { requeue: false })
                        .await?;
                }
                Outcome::Requeue(reason) if acquired_count(&message.properties) >= MAX_REQUEUES => {
                    tracing::error!(
                        routing_key,
                        message_id = ?message.properties.message_id(),
                        reason = %reason,
                        attempts = MAX_REQUEUES,
                        "événement abandonné après plusieurs essais, envoyé dans la file d'erreurs"
                    );
                    message
                        .reject(BasicRejectOptions { requeue: false })
                        .await?;
                }
                Outcome::Requeue(reason) => {
                    tracing::warn!(
                        routing_key,
                        message_id = ?message.properties.message_id(),
                        reason = %reason,
                        "événement remis en file"
                    );
                    tokio::time::sleep(self.handler.delays().requeue).await;
                    message
                        .nack(BasicNackOptions {
                            requeue: true,
                            ..BasicNackOptions::default()
                        })
                        .await?;
                }
            }
        }
        Ok(())
    }
}

/// Nombre de fois où le message a déjà été remis en file (en-tête `x-acquired-count` ajouté
/// par RabbitMQ aux messages des files quorum ; absent à la première réception).
fn acquired_count(properties: &BasicProperties) -> i64 {
    properties
        .headers()
        .as_ref()
        .and_then(|headers| {
            headers
                .inner()
                .iter()
                .find(|(name, _)| name.as_str() == "x-acquired-count")
                .and_then(|(_, value)| integer(value))
        })
        .unwrap_or(0)
}

fn integer(value: &AMQPValue) -> Option<i64> {
    match value {
        AMQPValue::ShortShortInt(v) => Some(i64::from(*v)),
        AMQPValue::ShortShortUInt(v) => Some(i64::from(*v)),
        AMQPValue::ShortInt(v) => Some(i64::from(*v)),
        AMQPValue::ShortUInt(v) => Some(i64::from(*v)),
        AMQPValue::LongInt(v) => Some(i64::from(*v)),
        AMQPValue::LongUInt(v) => Some(i64::from(*v)),
        AMQPValue::LongLongInt(v) => Some(*v),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_header(value: AMQPValue) -> BasicProperties {
        let mut headers = FieldTable::default();
        headers.insert("x-acquired-count".into(), value);
        BasicProperties::default().with_headers(headers)
    }

    #[test]
    fn first_reception_has_no_acquired_count() {
        assert_eq!(acquired_count(&BasicProperties::default()), 0);
    }

    #[test]
    fn reads_acquired_count_of_any_integer_type() {
        assert_eq!(acquired_count(&with_header(AMQPValue::LongLongInt(7))), 7);
        assert_eq!(acquired_count(&with_header(AMQPValue::LongInt(3))), 3);
        assert_eq!(
            acquired_count(&with_header(AMQPValue::ShortShortUInt(2))),
            2
        );
    }

    #[test]
    fn ignores_non_integer_header() {
        assert_eq!(
            acquired_count(&with_header(AMQPValue::LongString("10".into()))),
            0
        );
    }

    #[test]
    fn event_bus_status_starts_down() {
        let status = EventBusStatus::default();
        assert!(!status.is_up());
        status.set_up(true);
        assert!(status.clone().is_up());
    }
}
