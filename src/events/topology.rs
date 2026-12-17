//! Exchanges et files RabbitMQ de la Livraison, déclarés au démarrage (sans effet s'ils
//! existent déjà). Noms **provisoires** en attendant les conventions communes (SCRUM-110).
//!
//! ```text
//! goodfood.events (topic) ──order.created────────┐
//!                         ──order.status_changed─┴─▶ delivery.order-events (quorum)
//!                                                       │ refus, ou 10 essais
//!                                                       ▼
//!                      delivery.order-events.dead-letter (fanout) ─▶ delivery.order-events.dead-letter
//! ```

use lapin::options::{ExchangeDeclareOptions, QueueBindOptions, QueueDeclareOptions};
use lapin::types::{AMQPValue, FieldTable};
use lapin::{Channel, ExchangeKind};

use crate::events::order_events::{ORDER_CREATED, ORDER_STATUS_CHANGED};

/// File de la Livraison pour les événements de commande.
pub const ORDER_EVENTS_QUEUE: &str = "delivery.order-events";

/// Nombre de livraisons échouées d'un message (service arrêté ou planté pendant son
/// traitement) avant son envoi dans la file d'erreurs. Les remises en file volontaires
/// sont limitées par le consommateur (`consumer::MAX_REQUEUES`).
pub const DELIVERY_LIMIT: i32 = 10;

/// Noms des exchanges et des files. Paramétrables pour isoler les tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topology {
    /// Exchange commun des événements (`goodfood.events`).
    pub exchange: String,
    /// File des événements de commande.
    pub queue: String,
}

impl Topology {
    pub fn new(exchange: impl Into<String>, queue: impl Into<String>) -> Self {
        Self {
            exchange: exchange.into(),
            queue: queue.into(),
        }
    }

    /// Exchange et file des messages refusés (même nom).
    pub fn dead_letter(&self) -> String {
        format!("{}.dead-letter", self.queue)
    }

    pub async fn declare(&self, channel: &Channel) -> lapin::Result<()> {
        let durable = ExchangeDeclareOptions {
            durable: true,
            ..ExchangeDeclareOptions::default()
        };
        channel
            .exchange_declare(
                self.exchange.as_str().into(),
                ExchangeKind::Topic,
                durable,
                FieldTable::default(),
            )
            .await?;
        channel
            .exchange_declare(
                self.dead_letter().as_str().into(),
                ExchangeKind::Fanout,
                durable,
                FieldTable::default(),
            )
            .await?;

        let durable_queue = QueueDeclareOptions {
            durable: true,
            ..QueueDeclareOptions::default()
        };

        let mut dead_letter_arguments = FieldTable::default();
        dead_letter_arguments.insert(
            "x-queue-type".into(),
            AMQPValue::LongString("quorum".into()),
        );
        channel
            .queue_declare(
                self.dead_letter().as_str().into(),
                durable_queue,
                dead_letter_arguments,
            )
            .await?;
        channel
            .queue_bind(
                self.dead_letter().as_str().into(),
                self.dead_letter().as_str().into(),
                "".into(),
                QueueBindOptions::default(),
                FieldTable::default(),
            )
            .await?;

        let mut arguments = FieldTable::default();
        arguments.insert(
            "x-queue-type".into(),
            AMQPValue::LongString("quorum".into()),
        );
        arguments.insert(
            "x-dead-letter-exchange".into(),
            AMQPValue::LongString(self.dead_letter().as_str().into()),
        );
        arguments.insert(
            "x-delivery-limit".into(),
            AMQPValue::LongInt(DELIVERY_LIMIT),
        );
        channel
            .queue_declare(self.queue.as_str().into(), durable_queue, arguments)
            .await?;

        for routing_key in [ORDER_CREATED, ORDER_STATUS_CHANGED] {
            channel
                .queue_bind(
                    self.queue.as_str().into(),
                    self.exchange.as_str().into(),
                    routing_key.into(),
                    QueueBindOptions::default(),
                    FieldTable::default(),
                )
                .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dead_letter_name_derives_from_queue() {
        let topology = Topology::new("goodfood.events", ORDER_EVENTS_QUEUE);
        assert_eq!(topology.dead_letter(), "delivery.order-events.dead-letter");
    }
}
