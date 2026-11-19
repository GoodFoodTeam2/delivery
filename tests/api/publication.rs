//! Publication des changements d'état des livraisons (outbox + relais, SCRUM-104).

use std::time::Duration;

use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use delivery::config::DEFAULT_EVENT_BUS_URL;
use delivery::deliveries::model::StatusChange;
use delivery::deliveries::repository::DeliveryKey;
use delivery::deliveries::service;
use delivery::deliveries::status::DeliveryStatus;
use delivery::events::outbox::{self, LOCK_DURATION, OutboxEvent};
use delivery::events::relay::OutboxRelay;
use lapin::options::{
    BasicGetOptions, ExchangeDeclareOptions, QueueBindOptions, QueueDeclareOptions,
    QueueDeleteOptions,
};
use lapin::types::FieldTable;
use lapin::{Channel, Connection, ConnectionProperties, ExchangeKind};
use mongodb::Database;
use mongodb::bson::doc;
use serde_json::json;
use uuid::Uuid;

use crate::deliveries::{TestApi, courier};

const TIMEOUT: Duration = Duration::from_secs(20);

fn utc(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value).unwrap().to_utc()
}

async fn outbox_events(db: &Database) -> Vec<OutboxEvent> {
    use futures_lite::StreamExt;
    outbox::collection(db)
        .find(doc! {})
        .sort(doc! { "occurredAt": 1 })
        .await
        .unwrap()
        .map(Result::unwrap)
        .collect()
        .await
}

#[tokio::test]
async fn status_change_and_its_event_are_written_together() {
    let api = TestApi::with_delivery(DeliveryStatus::InDelivery).await;
    let change = StatusChange::by_user(
        DeliveryStatus::Failed,
        utc("2026-11-18T12:05:00Z"),
        "courier-1",
        Some("Client absent".to_string()),
    );

    let updated = service::change_status(
        &api.db,
        DeliveryKey::Id(&api.delivery.id),
        DeliveryStatus::InDelivery,
        &change,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(updated.status, DeliveryStatus::Failed);

    let events = outbox_events(&api.db).await;
    assert_eq!(events.len(), 1);
    let event = &events[0];
    assert_eq!(event.event_type, "delivery.status_changed");
    assert_eq!(event.published_at, None);
    assert_eq!(event.payload.delivery_id, api.delivery.id);
    assert_eq!(event.payload.order_id, api.delivery.order_id);
    assert_eq!(event.payload.from, DeliveryStatus::InDelivery);
    assert_eq!(event.payload.to, DeliveryStatus::Failed);
    assert_eq!(event.payload.reason.as_deref(), Some("Client absent"));
    assert_eq!(event.occurred_at(), utc("2026-11-18T12:05:00Z"));

    api.cleanup().await;
}

#[tokio::test]
async fn no_event_when_the_delivery_already_changed() {
    let api = TestApi::with_delivery(DeliveryStatus::Scheduled).await;
    let change = StatusChange::by_user(DeliveryStatus::Delivered, Utc::now(), "courier-1", None);

    // La livraison n'est pas (ou plus) en cours : rien n'est écrit.
    let updated = service::change_status(
        &api.db,
        DeliveryKey::Id(&api.delivery.id),
        DeliveryStatus::InDelivery,
        &change,
    )
    .await
    .unwrap();
    assert!(updated.is_none());
    assert!(outbox_events(&api.db).await.is_empty());
    assert_eq!(api.stored().await.status, DeliveryStatus::Scheduled);

    api.cleanup().await;
}

#[tokio::test]
async fn concurrent_changes_produce_a_single_event() {
    let api = TestApi::with_delivery(DeliveryStatus::Scheduled).await;
    let key = DeliveryKey::Id(&api.delivery.id);
    let preparing = StatusChange::by_user(DeliveryStatus::Preparing, Utc::now(), "a", None);
    let cancelled = StatusChange::from_event(DeliveryStatus::Cancelled, Utc::now(), "e");

    // Deux changements depuis `scheduled` en même temps : un seul doit aboutir.
    let (first, second) = tokio::join!(
        service::change_status(&api.db, key, DeliveryStatus::Scheduled, &preparing),
        service::change_status(&api.db, key, DeliveryStatus::Scheduled, &cancelled),
    );
    let applied = [first.unwrap(), second.unwrap()]
        .into_iter()
        .flatten()
        .count();
    assert_eq!(applied, 1);
    assert_eq!(outbox_events(&api.db).await.len(), 1);
    assert_eq!(api.stored().await.status_history.len(), 3);

    api.cleanup().await;
}

#[tokio::test]
async fn an_event_is_claimed_by_one_relay_at_a_time() {
    let api = TestApi::with_delivery(DeliveryStatus::Scheduled).await;
    let change = StatusChange::by_user(DeliveryStatus::Preparing, Utc::now(), "a", None);
    service::change_status(
        &api.db,
        DeliveryKey::Id(&api.delivery.id),
        DeliveryStatus::Scheduled,
        &change,
    )
    .await
    .unwrap();
    let now = utc("2026-11-18T12:00:00Z");

    let claimed = outbox::claim_next(&api.db, now).await.unwrap().unwrap();
    // Réservé : une autre instance ne le prend pas…
    assert!(outbox::claim_next(&api.db, now).await.unwrap().is_none());
    // …sauf si la réservation a expiré (instance arrêtée pendant la publication).
    let later = now + LOCK_DURATION + chrono::Duration::seconds(1);
    let reclaimed = outbox::claim_next(&api.db, later).await.unwrap().unwrap();
    assert_eq!(reclaimed.id, claimed.id);

    // Échec : nouvel essai seulement après le délai.
    outbox::mark_failed(&api.db, &reclaimed, "broker indisponible", later)
        .await
        .unwrap();
    assert!(outbox::claim_next(&api.db, later).await.unwrap().is_none());
    let retry = later + outbox::MAX_RETRY_DELAY;
    let retried = outbox::claim_next(&api.db, retry).await.unwrap().unwrap();
    assert_eq!(retried.publish_attempts, 1);
    assert_eq!(retried.last_error.as_deref(), Some("broker indisponible"));

    outbox::mark_published(&api.db, &retried.id, retry)
        .await
        .unwrap();
    let far_later = retry + chrono::Duration::hours(1);
    assert!(
        outbox::claim_next(&api.db, far_later)
            .await
            .unwrap()
            .is_none()
    );

    api.cleanup().await;
}

/// File de test liée à un exchange propre au test, pour recevoir ce que publie le relais.
struct Listener {
    exchange: String,
    queue: String,
    channel: Channel,
}

impl Listener {
    async fn start() -> Self {
        let suffix = Uuid::now_v7().simple().to_string();
        let exchange = format!("test.{suffix}.events");
        let queue = format!("test.{suffix}.delivery-events");
        let url = event_bus_url();
        let connection = Connection::connect(&url, ConnectionProperties::default())
            .await
            .unwrap();
        let channel = connection.create_channel().await.unwrap();
        channel
            .exchange_declare(
                exchange.as_str().into(),
                ExchangeKind::Topic,
                ExchangeDeclareOptions {
                    durable: true,
                    ..ExchangeDeclareOptions::default()
                },
                FieldTable::default(),
            )
            .await
            .unwrap();
        channel
            .queue_declare(
                queue.as_str().into(),
                // Exclusive : file supprimée avec la connexion (les files non durables et
                // partagées sont refusées par RabbitMQ 4).
                QueueDeclareOptions {
                    exclusive: true,
                    ..QueueDeclareOptions::default()
                },
                FieldTable::default(),
            )
            .await
            .unwrap();
        channel
            .queue_bind(
                queue.as_str().into(),
                exchange.as_str().into(),
                "delivery.status_changed".into(),
                QueueBindOptions::default(),
                FieldTable::default(),
            )
            .await
            .unwrap();
        Self {
            exchange,
            queue,
            channel,
        }
    }

    /// Attend le prochain message de la file.
    async fn next(&self) -> (serde_json::Value, lapin::BasicProperties) {
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        loop {
            let message = self
                .channel
                .basic_get(self.queue.as_str().into(), BasicGetOptions { no_ack: true })
                .await
                .unwrap();
            if let Some(message) = message {
                let body = serde_json::from_slice(&message.delivery.data).unwrap();
                return (body, message.delivery.properties.clone());
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "aucun événement publié (RabbitMQ lancé ? `docker compose up -d rabbitmq`)"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn cleanup(self) {
        let _ = self
            .channel
            .queue_delete(self.queue.as_str().into(), QueueDeleteOptions::default())
            .await;
        let _ = self
            .channel
            .exchange_delete(self.exchange.as_str().into(), Default::default())
            .await;
    }
}

fn event_bus_url() -> String {
    std::env::var("EVENT_BUS_URL").unwrap_or_else(|_| DEFAULT_EVENT_BUS_URL.to_string())
}

#[tokio::test]
async fn courier_status_change_is_published_for_the_order_service() {
    let api = TestApi::with_delivery(DeliveryStatus::InDelivery).await;
    let listener = Listener::start().await;
    let relay = OutboxRelay::new(
        event_bus_url(),
        listener.exchange.clone(),
        api.db.clone(),
        Duration::from_millis(50),
    );
    let relay = tokio::spawn(relay.run());

    let (status, _) = api
        .change_status(Some(&courier()), json!({ "status": "delivered" }))
        .await;
    assert_eq!(status, StatusCode::OK);

    let (body, properties) = listener.next().await;
    assert_eq!(body["type"], "delivery.status_changed");
    assert_eq!(body["version"], 1);
    assert_eq!(body["source"], "delivery-service");
    assert_eq!(body["data"]["orderId"], api.delivery.order_id);
    assert_eq!(body["data"]["deliveryId"], api.delivery.id);
    assert_eq!(body["data"]["from"], "in_delivery");
    assert_eq!(body["data"]["to"], "delivered");
    assert_eq!(
        properties.message_id().as_ref().map(|id| id.as_str()),
        body["id"].as_str()
    );
    assert_eq!(properties.delivery_mode(), &Some(2));

    // Marqué publié une fois confirmé par RabbitMQ.
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    while outbox_events(&api.db).await[0].published_at.is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "événement jamais marqué publié"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    relay.abort();
    listener.cleanup().await;
    api.cleanup().await;
}
