//! Réception des événements de commande, de bout en bout : RabbitMQ, MongoDB et un faux
//! Catalogue. Chaque test a son exchange, sa file et sa base (exécution en parallèle).

use std::time::Duration;

use chrono::{DateTime, Utc};
use delivery::catalogue::CatalogueClient;
use delivery::config::DEFAULT_EVENT_BUS_URL;
use delivery::deliveries::model::{Delivery, from_bson};
use delivery::deliveries::repository;
use delivery::deliveries::status::DeliveryStatus;
use delivery::events::consumer::{EventBusStatus, OrderEventsConsumer};
use delivery::events::handler::{OrderEventHandler, RetryDelays};
use delivery::events::topology::Topology;
use lapin::options::{BasicPublishOptions, QueueDeclareOptions, QueueDeleteOptions};
use lapin::types::FieldTable;
use lapin::{BasicProperties, Channel, Connection, ConnectionProperties};
use mongodb::Database;
use mongodb::bson::doc;
use reqwest::Url;
use serde_json::json;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::common::{self, RESTAURANT_ID};

/// Délai maximal d'attente d'un résultat.
const TIMEOUT: Duration = Duration::from_secs(20);

/// Commande validée le mercredi 18 novembre 2026 à 11:00 (Paris).
const SUBMITTED_AT: &str = "2026-11-18T10:00:00.000Z";

/// Environnement de test : consommateur lancé sur une topologie et une base propres au test.
struct TestBus {
    topology: Topology,
    db: Database,
    channel: Channel,
    consumer: JoinHandle<()>,
}

impl TestBus {
    async fn start() -> Self {
        let suffix = Uuid::now_v7().simple().to_string();
        let topology = Topology::new(
            format!("test.{suffix}.events"),
            format!("test.{suffix}.order-events"),
        );
        let db = common::named_test_database(&format!("delivery_test_{suffix}")).await;

        let catalogue_url = common::spawn_catalogue(common::restaurant_fixture()).await;
        let catalogue =
            CatalogueClient::new(Url::parse(&catalogue_url).unwrap(), Duration::from_secs(2))
                .unwrap();
        let delays = RetryDelays {
            initial: Duration::from_millis(50),
            max: Duration::from_millis(200),
            requeue: Duration::from_millis(20),
        };
        let handler = OrderEventHandler::new(db.clone(), catalogue, delays);
        let status = EventBusStatus::default();
        let url = event_bus_url();
        let consumer =
            OrderEventsConsumer::new(url.clone(), topology.clone(), handler, status.clone());
        let consumer = tokio::spawn(consumer.run());

        wait_until("connexion du consommateur à RabbitMQ", || {
            let status = status.clone();
            async move { status.is_up() }
        })
        .await;

        let connection = Connection::connect(&url, ConnectionProperties::default())
            .await
            .unwrap();
        let channel = connection.create_channel().await.unwrap();

        Self {
            topology,
            db,
            channel,
            consumer,
        }
    }

    async fn publish(&self, routing_key: &str, payload: serde_json::Value) {
        self.channel
            .basic_publish(
                self.topology.exchange.as_str().into(),
                routing_key.into(),
                BasicPublishOptions::default(),
                &serde_json::to_vec(&payload).unwrap(),
                BasicProperties::default().with_content_type("application/json".into()),
            )
            .await
            .unwrap()
            .await
            .unwrap();
    }

    async fn publish_raw(&self, routing_key: &str, payload: &[u8]) {
        self.channel
            .basic_publish(
                self.topology.exchange.as_str().into(),
                routing_key.into(),
                BasicPublishOptions::default(),
                payload,
                BasicProperties::default(),
            )
            .await
            .unwrap()
            .await
            .unwrap();
    }

    async fn delivery(&self, order_id: &str) -> Option<Delivery> {
        repository::find_by_order_id(&self.db, order_id)
            .await
            .unwrap()
    }

    /// Attend que la livraison de la commande soit dans le statut donné.
    async fn wait_for_status(&self, order_id: &str, status: DeliveryStatus) -> Delivery {
        wait_until(
            &format!("livraison {order_id} au statut {status:?}"),
            || async {
                self.delivery(order_id)
                    .await
                    .is_some_and(|delivery| delivery.status == status)
            },
        )
        .await;
        self.delivery(order_id).await.unwrap()
    }

    async fn dead_letter_count(&self) -> u32 {
        let queue = self
            .channel
            .queue_declare(
                self.topology.dead_letter().as_str().into(),
                QueueDeclareOptions {
                    passive: true,
                    ..QueueDeclareOptions::default()
                },
                FieldTable::default(),
            )
            .await
            .unwrap();
        queue.message_count()
    }

    async fn wait_for_dead_letters(&self, expected: u32) {
        wait_until(
            &format!("{expected} message(s) dans la file d'erreurs"),
            || async { self.dead_letter_count().await == expected },
        )
        .await;
    }

    async fn delivery_count(&self) -> u64 {
        repository::collection(&self.db)
            .count_documents(doc! {})
            .await
            .unwrap()
    }

    async fn cleanup(self) {
        self.consumer.abort();
        for queue in [self.topology.queue.clone(), self.topology.dead_letter()] {
            let _ = self
                .channel
                .queue_delete(queue.as_str().into(), QueueDeleteOptions::default())
                .await;
        }
        for exchange in [self.topology.exchange.clone(), self.topology.dead_letter()] {
            let _ = self
                .channel
                .exchange_delete(exchange.as_str().into(), Default::default())
                .await;
        }
        self.db.drop().await.unwrap();
    }
}

fn event_bus_url() -> String {
    std::env::var("EVENT_BUS_URL").unwrap_or_else(|_| DEFAULT_EVENT_BUS_URL.to_string())
}

async fn wait_until<F, Fut>(what: &str, mut condition: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    while !condition().await {
        assert!(
            tokio::time::Instant::now() < deadline,
            "délai dépassé en attendant : {what} (RabbitMQ et MongoDB lancés ? \
             `docker compose up -d mongo rabbitmq`)"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn new_id() -> String {
    Uuid::now_v7().to_string()
}

fn utc(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value).unwrap().to_utc()
}

/// `order.created` tel que publié par la Commande, avec le créneau demandé (ou sans).
fn order_created(event_id: &str, order_id: &str, requested_at: Option<&str>) -> serde_json::Value {
    json!({
        "id": event_id,
        "type": "order.created",
        "version": 1,
        "occurredAt": SUBMITTED_AT,
        "source": "order-service",
        "data": {
            "orderId": order_id,
            "orderNumber": "GF-20261118-0001",
            "status": "created",
            "customerId": "0194f3b0-3333-7000-8000-000000000001",
            "restaurantId": RESTAURANT_ID,
            "restaurantName": "Smash Capitole",
            "submittedAt": SUBMITTED_AT,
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
                "requestedAt": requested_at
            }
        }
    })
}

fn order_status_changed(event_id: &str, order_id: &str, from: &str, to: &str) -> serde_json::Value {
    json!({
        "id": event_id,
        "type": "order.status_changed",
        "version": 1,
        "occurredAt": "2026-11-18T10:01:00.000Z",
        "source": "order-service",
        "data": {
            "orderId": order_id,
            "orderNumber": "GF-20261118-0001",
            "customerId": "0194f3b0-3333-7000-8000-000000000001",
            "restaurantId": RESTAURANT_ID,
            "from": from,
            "to": to,
            "changedAt": "2026-11-18T10:01:00.000Z",
            "currency": "EUR",
            "grandTotalCents": 2670
        }
    })
}

#[tokio::test]
async fn creates_delivery_on_order_created_then_schedules_it_when_paid() {
    let bus = TestBus::start().await;
    let order_id = new_id();
    let created_event = new_id();

    bus.publish(
        "order.created",
        order_created(&created_event, &order_id, Some("2026-11-18T13:00:00+01:00")),
    )
    .await;
    let delivery = bus
        .wait_for_status(&order_id, DeliveryStatus::PendingPayment)
        .await;
    assert_eq!(
        from_bson(delivery.scheduled_at),
        utc("2026-11-18T12:00:00Z")
    );
    assert_eq!(
        delivery.requested_at.map(from_bson),
        Some(utc("2026-11-18T12:00:00Z"))
    );
    assert_eq!(delivery.restaurant_id, RESTAURANT_ID);
    assert_eq!(delivery.address.city, "Toulouse");
    assert_eq!(delivery.contact.phone, "+33612345678");
    assert_eq!(delivery.delivery_fee_cents, 290);
    assert_eq!(delivery.status_history[0].event_id, Some(created_event));

    bus.publish(
        "order.status_changed",
        order_status_changed(&new_id(), &order_id, "created", "paid"),
    )
    .await;
    let delivery = bus
        .wait_for_status(&order_id, DeliveryStatus::Scheduled)
        .await;
    let history: Vec<_> = delivery
        .status_history
        .iter()
        .map(|change| change.status)
        .collect();
    assert_eq!(
        history,
        [DeliveryStatus::PendingPayment, DeliveryStatus::Scheduled]
    );

    bus.cleanup().await;
}

#[tokio::test]
async fn order_preparation_moves_delivery_to_preparing() {
    let bus = TestBus::start().await;
    let order_id = new_id();

    bus.publish("order.created", order_created(&new_id(), &order_id, None))
        .await;
    bus.publish(
        "order.status_changed",
        order_status_changed(&new_id(), &order_id, "created", "paid"),
    )
    .await;
    bus.publish(
        "order.status_changed",
        order_status_changed(&new_id(), &order_id, "paid", "preparing"),
    )
    .await;
    let delivery = bus
        .wait_for_status(&order_id, DeliveryStatus::Preparing)
        .await;
    assert_eq!(delivery.status_history.len(), 3);

    bus.cleanup().await;
}

#[tokio::test]
async fn completed_order_makes_delivery_ready_once() {
    let bus = TestBus::start().await;
    let order_id = new_id();

    bus.publish("order.created", order_created(&new_id(), &order_id, None))
        .await;
    for (from, to) in [("created", "paid"), ("paid", "preparing")] {
        bus.publish(
            "order.status_changed",
            order_status_changed(&new_id(), &order_id, from, to),
        )
        .await;
    }
    let completed = order_status_changed(&new_id(), &order_id, "preparing", "completed");
    bus.publish("order.status_changed", completed.clone()).await;
    // Message rejoué : sans effet.
    bus.publish("order.status_changed", completed).await;
    // Les messages sont traités dans l'ordre : quand ce témoin existe, tout est traité.
    let marker = new_id();
    bus.publish("order.created", order_created(&new_id(), &marker, None))
        .await;
    bus.wait_for_status(&marker, DeliveryStatus::PendingPayment)
        .await;

    let delivery = bus.delivery(&order_id).await.unwrap();
    assert_eq!(delivery.status, DeliveryStatus::Ready);
    // Créée, planifiée, en préparation, prête : une seule étape « prête » malgré le rejeu.
    assert_eq!(delivery.status_history.len(), 4);
    assert!(delivery.status_history[3].event_id.is_some());
    assert_eq!(bus.dead_letter_count().await, 0);

    bus.cleanup().await;
}

#[tokio::test]
async fn asap_order_is_scheduled_on_earliest_slot() {
    let bus = TestBus::start().await;
    let order_id = new_id();

    bus.publish("order.created", order_created(&new_id(), &order_id, None))
        .await;
    let delivery = bus
        .wait_for_status(&order_id, DeliveryStatus::PendingPayment)
        .await;
    // Validée à 11:00 : ouverture 11:30 + 20 min de préparation → premier créneau 12:00 (Paris).
    assert_eq!(
        from_bson(delivery.scheduled_at),
        utc("2026-11-18T11:00:00Z")
    );
    assert_eq!(delivery.requested_at, None);

    bus.cleanup().await;
}

#[tokio::test]
async fn cancelled_order_cancels_its_delivery() {
    let bus = TestBus::start().await;
    let order_id = new_id();

    bus.publish("order.created", order_created(&new_id(), &order_id, None))
        .await;
    bus.publish(
        "order.status_changed",
        order_status_changed(&new_id(), &order_id, "created", "cancelled"),
    )
    .await;
    bus.wait_for_status(&order_id, DeliveryStatus::Cancelled)
        .await;

    bus.cleanup().await;
}

#[tokio::test]
async fn replayed_events_do_not_duplicate_delivery() {
    let bus = TestBus::start().await;
    let order_id = new_id();
    let created = order_created(&new_id(), &order_id, None);
    let paid = order_status_changed(&new_id(), &order_id, "created", "paid");

    // Livraison « au moins une fois » : chaque événement peut arriver deux fois.
    bus.publish("order.created", created.clone()).await;
    bus.publish("order.created", created).await;
    bus.publish("order.status_changed", paid.clone()).await;
    bus.publish("order.status_changed", paid).await;
    // Les messages sont traités dans l'ordre : quand ce témoin existe, tout est traité.
    let marker = new_id();
    bus.publish("order.created", order_created(&new_id(), &marker, None))
        .await;
    bus.wait_for_status(&marker, DeliveryStatus::PendingPayment)
        .await;

    let delivery = bus.delivery(&order_id).await.unwrap();
    assert_eq!(delivery.status, DeliveryStatus::Scheduled);
    assert_eq!(delivery.status_history.len(), 2);
    assert_eq!(bus.delivery_count().await, 2);
    assert_eq!(bus.dead_letter_count().await, 0);
    // Un seul changement de statut (paiement) : un seul événement à publier.
    let events = delivery::events::outbox::collection(&bus.db)
        .count_documents(doc! { "payload.orderId": &order_id })
        .await
        .unwrap();
    assert_eq!(events, 1);

    bus.cleanup().await;
}

#[tokio::test]
async fn incoherent_slot_is_refused_and_sent_to_dead_letter() {
    let bus = TestBus::start().await;
    let order_id = new_id();

    // Dimanche 22 novembre : le restaurant est fermé.
    bus.publish(
        "order.created",
        order_created(&new_id(), &order_id, Some("2026-11-22T12:00:00+01:00")),
    )
    .await;
    bus.wait_for_dead_letters(1).await;
    assert!(bus.delivery(&order_id).await.is_none());

    bus.cleanup().await;
}

#[tokio::test]
async fn unreadable_message_is_sent_to_dead_letter() {
    let bus = TestBus::start().await;

    bus.publish_raw("order.created", b"pas du json").await;
    bus.wait_for_dead_letters(1).await;
    assert_eq!(bus.delivery_count().await, 0);

    bus.cleanup().await;
}

#[tokio::test]
async fn status_change_without_delivery_ends_in_dead_letter_after_retries() {
    let bus = TestBus::start().await;

    // Aucune livraison pour cette commande : remis en file 10 fois, puis file d'erreurs.
    bus.publish(
        "order.status_changed",
        order_status_changed(&new_id(), &new_id(), "created", "paid"),
    )
    .await;
    bus.wait_for_dead_letters(1).await;

    bus.cleanup().await;
}
