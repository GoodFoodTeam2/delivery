//! Publication sur RabbitMQ des événements en attente dans l'outbox (`delivery_events`), en
//! tâche de fond. Même modèle que la Commande (`order/src/orders/order-events.relay.ts`) :
//!
//! - plusieurs instances peuvent tourner : chaque événement est réservé (`lockedUntil`) avant
//!   publication, une seule instance le publie ;
//! - messages persistants, confirmés par RabbitMQ (publisher confirms) : un événement n'est
//!   marqué publié qu'une fois reçu par le broker ;
//! - en cas d'échec, l'événement est retenté plus tard (délai croissant), sans limite, et la
//!   connexion est rétablie (attente croissante jusqu'à 30 s) ;
//! - livraison « au moins une fois » : un consommateur peut recevoir deux fois le même
//!   événement (même `id`) et doit dédoublonner.

use std::time::Duration;

use chrono::Utc;
use lapin::options::{BasicPublishOptions, ConfirmSelectOptions, ExchangeDeclareOptions};
use lapin::types::FieldTable;
use lapin::{BasicProperties, Channel, Connection, ConnectionProperties, ExchangeKind};
use mongodb::Database;

use crate::events::delivery_events::OutgoingEnvelope;
use crate::events::outbox::{self, OutboxEvent};

/// Nombre maximal d'événements publiés à chaque passage.
const BATCH_SIZE: usize = 50;

/// Attente maximale entre deux tentatives de connexion.
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);

/// Mode de livraison AMQP « persistant » : le message survit à un redémarrage du broker.
const PERSISTENT: u8 = 2;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Relais de l'outbox vers l'exchange des événements.
pub struct OutboxRelay {
    url: String,
    exchange: String,
    db: Database,
    /// Attente entre deux passages quand il n'y a plus rien à publier.
    interval: Duration,
}

impl OutboxRelay {
    pub fn new(url: String, exchange: String, db: Database, interval: Duration) -> Self {
        Self {
            url,
            exchange,
            db,
            interval,
        }
    }

    /// Publie les événements jusqu'à l'arrêt du service (tâche abandonnée par `main`).
    pub async fn run(self) {
        let mut delay = self.interval;
        loop {
            if let Err(err) = self.session().await {
                tracing::warn!(error = %err, "publication des événements interrompue");
            }
            tracing::info!(
                retry_in_ms = delay.as_millis() as u64,
                "reconnexion du relais d'événements"
            );
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(MAX_RECONNECT_DELAY);
        }
    }

    /// Une session : connexion, canal avec confirmations, puis publication régulière jusqu'à
    /// une erreur (RabbitMQ ou MongoDB indisponible).
    async fn session(&self) -> Result<(), BoxError> {
        outbox::ensure_indexes(&self.db).await?;
        let properties =
            ConnectionProperties::default().with_connection_name("delivery-relay".into());
        let connection = Connection::connect(&self.url, properties).await?;
        let channel = connection.create_channel().await?;
        channel
            .confirm_select(ConfirmSelectOptions::default())
            .await?;
        channel
            .exchange_declare(
                self.exchange.as_str().into(),
                ExchangeKind::Topic,
                ExchangeDeclareOptions {
                    durable: true,
                    ..ExchangeDeclareOptions::default()
                },
                FieldTable::default(),
            )
            .await?;
        tracing::info!(exchange = %self.exchange, "relais d'événements connecté à l'Event Bus");

        loop {
            self.publish_pending(&channel).await?;
            tokio::time::sleep(self.interval).await;
        }
    }

    /// Publie les événements en attente, au plus `BATCH_SIZE`. Renvoie le nombre publié.
    pub async fn publish_pending(&self, channel: &Channel) -> Result<usize, BoxError> {
        let mut published = 0;
        while published < BATCH_SIZE {
            let Some(event) = outbox::claim_next(&self.db, Utc::now()).await? else {
                break;
            };
            if let Err(err) = self.publish(channel, &event).await {
                tracing::warn!(
                    event_id = %event.id,
                    event_type = %event.event_type,
                    attempt = event.publish_attempts + 1,
                    error = %err,
                    "publication d'un événement échouée, nouvel essai plus tard"
                );
                outbox::mark_failed(&self.db, &event, &err.to_string(), Utc::now()).await?;
                // RabbitMQ probablement indisponible : se reconnecter.
                return Err(err);
            }
            outbox::mark_published(&self.db, &event.id, Utc::now()).await?;
            tracing::info!(
                event_id = %event.id,
                event_type = %event.event_type,
                order_id = %event.payload.order_id,
                "événement publié"
            );
            published += 1;
        }
        Ok(published)
    }

    async fn publish(&self, channel: &Channel, event: &OutboxEvent) -> Result<(), BoxError> {
        let envelope = OutgoingEnvelope::new(
            &event.id,
            &event.event_type,
            event.version,
            event.occurred_at(),
            &event.payload,
        );
        let body = serde_json::to_vec(&envelope)?;
        let confirmation = channel
            .basic_publish(
                self.exchange.as_str().into(),
                event.event_type.as_str().into(),
                BasicPublishOptions::default(),
                &body,
                properties(event, envelope.source),
            )
            .await?
            .await?;
        if confirmation.is_nack() {
            return Err("message refusé par RabbitMQ".into());
        }
        Ok(())
    }
}

fn properties(event: &OutboxEvent, source: &str) -> BasicProperties {
    BasicProperties::default()
        .with_delivery_mode(PERSISTENT)
        .with_content_type("application/json".into())
        .with_message_id(event.id.as_str().into())
        .with_type(event.event_type.as_str().into())
        .with_app_id(source.into())
        .with_timestamp(event.occurred_at().timestamp().max(0) as u64)
}
