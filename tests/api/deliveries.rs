//! Consultation et changement de statut des livraisons (SCRUM-104). Chaque test a sa base.

use axum::Router;
use axum::http::{Method, StatusCode};
use chrono::{DateTime, Utc};
use delivery::deliveries::model::{Assignment, Delivery, StatusChange};
use delivery::deliveries::planning::Planned;
use delivery::deliveries::repository;
use delivery::deliveries::status::DeliveryStatus;
use delivery::events::order_events::OrderCreatedV1;
use mongodb::Database;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::common::{self, RESTAURANT_ID, franchisee_token, send_json, token};

pub const CUSTOMER_ID: &str = "0194f3b0-3333-7000-8000-000000000001";
pub const OTHER_CUSTOMER_ID: &str = "0194f3b0-3333-7000-8000-000000000002";
pub const COURIER_ID: &str = "0194f3b0-4444-7000-8000-000000000001";
pub const OTHER_COURIER_ID: &str = "0194f3b0-4444-7000-8000-000000000002";
pub const FRANCHISEE_ID: &str = "0194f3b0-5555-7000-8000-000000000001";
pub const OTHER_RESTAURANT_ID: &str = "0194f3b0-0000-7000-8000-000000000002";

pub struct TestApi {
    pub db: Database,
    pub delivery: Delivery,
}

impl TestApi {
    /// Base propre au test avec une livraison du client `CUSTOMER_ID` au statut donné,
    /// affectée au livreur `COURIER_ID` une fois payée.
    pub async fn with_delivery(status: DeliveryStatus) -> Self {
        let assigned = status != DeliveryStatus::PendingPayment;
        Self::new(status, assigned).await
    }

    /// Comme `with_delivery`, mais sans livreur affecté.
    pub async fn with_unassigned_delivery(status: DeliveryStatus) -> Self {
        Self::new(status, false).await
    }

    async fn new(status: DeliveryStatus, assigned: bool) -> Self {
        let suffix = Uuid::now_v7().simple().to_string();
        let db = common::named_test_database(&format!("delivery_test_{suffix}")).await;
        let mut delivery = Delivery::from_order(
            "event-1",
            &order(),
            Planned {
                requested_at: None,
                scheduled_at: utc("2026-11-18T11:00:00Z"),
            },
            utc("2026-11-18T10:00:05Z"),
        );
        if status != DeliveryStatus::PendingPayment {
            delivery.status = status;
            delivery.status_history.push(StatusChange::from_event(
                status,
                utc("2026-11-18T10:01:00Z"),
                "event-2",
            ));
        }
        if assigned {
            delivery.assignment = Some(Assignment::new(
                COURIER_ID,
                utc("2026-11-18T10:02:00Z"),
                FRANCHISEE_ID,
            ));
        }
        repository::ensure_indexes(&db).await.unwrap();
        repository::insert(&db, &delivery).await.unwrap();
        Self { db, delivery }
    }

    pub fn app(&self) -> Router {
        common::app_on(self.db.clone())
    }

    pub async fn get(&self, uri: &str, token: Option<&str>) -> (StatusCode, Value) {
        send_json(self.app(), Method::GET, uri, token, None).await
    }

    pub async fn change_status(&self, token: Option<&str>, body: Value) -> (StatusCode, Value) {
        let uri = format!("/v1/deliveries/{}/status", self.delivery.id);
        send_json(self.app(), Method::POST, &uri, token, Some(body)).await
    }

    pub async fn stored(&self) -> Delivery {
        repository::find_by_order_id(&self.db, &self.delivery.order_id)
            .await
            .unwrap()
            .unwrap()
    }

    pub async fn cleanup(self) {
        self.db.drop().await.unwrap();
    }
}

pub fn utc(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value).unwrap().to_utc()
}

pub fn order() -> OrderCreatedV1 {
    serde_json::from_value(json!({
        "orderId": Uuid::now_v7().to_string(),
        "orderNumber": "GF-20261118-0001",
        "customerId": CUSTOMER_ID,
        "restaurantId": RESTAURANT_ID,
        "submittedAt": "2026-11-18T10:00:00Z",
        "currency": "EUR",
        "items": [{ "name": "Burger", "quantity": 2 }],
        "totals": { "shippingTotalCents": 290 },
        "delivery": {
            "address": {
                "line1": "12 rue de la Paix",
                "postalCode": "31000",
                "city": "Toulouse",
                "countryIsoCode": "FR"
            },
            "contact": { "firstName": "Jean", "lastName": "Dupont", "phone": "+33612345678" }
        }
    }))
    .unwrap()
}

fn client() -> String {
    token("client", CUSTOMER_ID)
}

pub fn courier() -> String {
    token("courier", COURIER_ID)
}

pub fn franchisee() -> String {
    franchisee_token(FRANCHISEE_ID, RESTAURANT_ID)
}

pub fn other_franchisee() -> String {
    franchisee_token(FRANCHISEE_ID, OTHER_RESTAURANT_ID)
}

#[tokio::test]
async fn client_follows_own_delivery_by_order() {
    let api = TestApi::with_delivery(DeliveryStatus::Scheduled).await;

    let uri = format!("/v1/orders/{}/delivery", api.delivery.order_id);
    let (status, body) = api.get(&uri, Some(&client())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["id"], api.delivery.id);
    assert_eq!(body["status"], "scheduled");
    assert_eq!(body["scheduledAt"], "2026-11-18T11:00:00Z");
    assert_eq!(body["deliveryFeeCents"], 290);
    assert_eq!(body["address"]["city"], "Toulouse");
    let history: Vec<&str> = body["statusHistory"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["status"].as_str().unwrap())
        .collect();
    assert_eq!(history, ["pending_payment", "scheduled"]);

    let (status, body) = api
        .get(
            &format!("/v1/deliveries/{}", api.delivery.id),
            Some(&client()),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["orderId"], api.delivery.order_id);

    api.cleanup().await;
}

#[tokio::test]
async fn client_cannot_see_someone_elses_delivery() {
    let api = TestApi::with_delivery(DeliveryStatus::Scheduled).await;

    let other = token("client", OTHER_CUSTOMER_ID);
    let (status, body) = api
        .get(&format!("/v1/deliveries/{}", api.delivery.id), Some(&other))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], "Livraison introuvable");

    // Le livreur affecté, le franchisé du restaurant et l'administrateur voient la livraison.
    for staff in [courier(), franchisee(), token("admin", COURIER_ID)] {
        let (status, body) = api
            .get(&format!("/v1/deliveries/{}", api.delivery.id), Some(&staff))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    api.cleanup().await;
}

#[tokio::test]
async fn franchisee_or_courier_of_someone_else_cannot_see_the_delivery() {
    let api = TestApi::with_delivery(DeliveryStatus::Scheduled).await;
    let uri = format!("/v1/deliveries/{}", api.delivery.id);

    // Franchisé d'un autre restaurant, livreur à qui la livraison n'est pas affectée : 404.
    for outsider in [other_franchisee(), token("courier", OTHER_COURIER_ID)] {
        let (status, body) = api.get(&uri, Some(&outsider)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    }

    api.cleanup().await;
}

#[tokio::test]
async fn courier_neither_reads_nor_moves_an_unassigned_delivery() {
    let api = TestApi::with_unassigned_delivery(DeliveryStatus::Scheduled).await;

    // Adresse et contact du client : seulement pour le livreur affecté (ENF-05).
    let other_courier = token("courier", OTHER_COURIER_ID);
    let (status, body) = api
        .get(
            &format!("/v1/deliveries/{}", api.delivery.id),
            Some(&other_courier),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _) = api
        .get(
            &format!("/v1/orders/{}/delivery", api.delivery.order_id),
            Some(&other_courier),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = api
        .change_status(Some(&other_courier), json!({ "status": "preparing" }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(api.stored().await.status, DeliveryStatus::Scheduled);

    api.cleanup().await;
}

#[tokio::test]
async fn franchisee_moves_deliveries_of_own_restaurant_only() {
    let api = TestApi::with_delivery(DeliveryStatus::Scheduled).await;

    let (status, body) = api
        .change_status(Some(&other_franchisee()), json!({ "status": "preparing" }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(api.stored().await.status, DeliveryStatus::Scheduled);

    let (status, body) = api
        .change_status(Some(&franchisee()), json!({ "status": "preparing" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let last = api.stored().await.status_history.pop().unwrap();
    assert_eq!(last.status, DeliveryStatus::Preparing);
    assert_eq!(last.by.as_deref(), Some(FRANCHISEE_ID));

    api.cleanup().await;
}

#[tokio::test]
async fn delivery_cannot_leave_without_a_courier() {
    let api = TestApi::with_unassigned_delivery(DeliveryStatus::Ready).await;

    let (status, body) = api
        .change_status(Some(&franchisee()), json!({ "status": "in_delivery" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["message"],
        "Aucun livreur affecté : affecter un livreur avant le départ en livraison"
    );
    assert_eq!(api.stored().await.status, DeliveryStatus::Ready);

    api.cleanup().await;
}

#[tokio::test]
async fn delivery_leaves_only_once_the_order_is_ready() {
    let api = TestApi::with_delivery(DeliveryStatus::Preparing).await;

    let (status, body) = api
        .change_status(Some(&courier()), json!({ "status": "in_delivery" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["message"],
        "Transition impossible : preparing → in_delivery"
    );
    // « Prête » vient de la Commande (`completed`) : pas de la route de statut.
    let (status, _) = api
        .change_status(Some(&franchisee()), json!({ "status": "ready" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(api.stored().await.status, DeliveryStatus::Preparing);

    api.cleanup().await;
}

#[tokio::test]
async fn reading_requires_a_valid_token() {
    let api = TestApi::with_delivery(DeliveryStatus::Scheduled).await;
    let uri = format!("/v1/deliveries/{}", api.delivery.id);

    let (status, body) = api.get(&uri, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["statusCode"], 401);
    assert_eq!(body["error"], "Unauthorized");

    let (status, _) = api.get(&uri, Some("pas.un.jeton")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    api.cleanup().await;
}

#[tokio::test]
async fn only_tokens_of_the_auth_service_are_accepted() {
    let api = TestApi::with_delivery(DeliveryStatus::Scheduled).await;
    let uri = format!("/v1/deliveries/{}", api.delivery.id);
    let now = Utc::now().timestamp();
    let valid = json!({
        "sub": CUSTOMER_ID,
        "role": "Client",
        "iss": "GoodFood.Auth",
        "aud": "GoodFood.Services",
        "exp": now + 3600,
    });

    let (status, _) = api.get(&uri, Some(&common::sign_exactly(&valid))).await;
    assert_eq!(status, StatusCode::OK);

    for (claim, value) in [
        ("iss", json!("Autre.Emetteur")),
        ("aud", json!("Autre.Audience")),
        ("exp", json!(now - 3600)),
        // Rôle des appels entre services, et ancien nom provisoire : sans accès.
        ("role", json!("InternalService")),
        ("role", json!("client")),
    ] {
        let mut claims = valid.clone();
        claims[claim] = value.clone();
        let (status, _) = api.get(&uri, Some(&common::sign_exactly(&claims))).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{claim} = {value}");
    }

    api.cleanup().await;
}

#[tokio::test]
async fn unknown_delivery_or_order_is_not_found() {
    let api = TestApi::with_delivery(DeliveryStatus::Scheduled).await;

    let (status, _) = api
        .get(
            &format!("/v1/deliveries/{}", Uuid::now_v7()),
            Some(&courier()),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = api
        .get(
            &format!("/v1/orders/{}/delivery", Uuid::now_v7()),
            Some(&client()),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    api.cleanup().await;
}

#[tokio::test]
async fn courier_takes_delivery_through_every_step() {
    let api = TestApi::with_delivery(DeliveryStatus::Ready).await;

    for step in ["in_delivery", "delivered"] {
        let (status, body) = api
            .change_status(Some(&courier()), json!({ "status": step }))
            .await;
        assert_eq!(status, StatusCode::OK, "{step} : {body}");
        assert_eq!(body["status"], step);
    }

    let stored = api.stored().await;
    assert_eq!(stored.status, DeliveryStatus::Delivered);
    let last = stored.status_history.last().unwrap();
    assert_eq!(last.by.as_deref(), Some(COURIER_ID));
    assert_eq!(last.event_id, None);
    // Horloge figée des tests.
    assert_eq!(
        delivery::deliveries::model::from_bson(last.at),
        common::now()
    );
    assert_eq!(stored.status_history.len(), 4);

    api.cleanup().await;
}

#[tokio::test]
async fn failure_is_recorded_with_its_reason() {
    let api = TestApi::with_delivery(DeliveryStatus::InDelivery).await;

    let (status, body) = api
        .change_status(Some(&courier()), json!({ "status": "failed" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body["message"],
        "Une raison est obligatoire pour signaler un échec de livraison"
    );

    let (status, body) = api
        .change_status(
            Some(&courier()),
            json!({ "status": "failed", "reason": "Client absent" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "failed");
    assert_eq!(body["statusHistory"][2]["reason"], "Client absent");

    api.cleanup().await;
}

#[tokio::test]
async fn forbidden_transition_is_a_conflict() {
    let api = TestApi::with_delivery(DeliveryStatus::Scheduled).await;

    let (status, body) = api
        .change_status(Some(&courier()), json!({ "status": "delivered" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body["message"],
        "Transition impossible : scheduled → delivered"
    );
    assert_eq!(api.stored().await.status, DeliveryStatus::Scheduled);

    api.cleanup().await;
}

#[tokio::test]
async fn repeated_status_change_has_no_effect() {
    let api = TestApi::with_delivery(DeliveryStatus::Scheduled).await;

    for _ in 0..2 {
        let (status, _) = api
            .change_status(Some(&courier()), json!({ "status": "preparing" }))
            .await;
        assert_eq!(status, StatusCode::OK);
    }
    assert_eq!(api.stored().await.status_history.len(), 3);

    api.cleanup().await;
}

#[tokio::test]
async fn client_cannot_change_status() {
    let api = TestApi::with_delivery(DeliveryStatus::Scheduled).await;

    let (status, _) = api
        .change_status(Some(&client()), json!({ "status": "preparing" }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = api
        .change_status(None, json!({ "status": "preparing" }))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(api.stored().await.status, DeliveryStatus::Scheduled);

    api.cleanup().await;
}

#[tokio::test]
async fn statuses_owned_by_the_order_are_refused() {
    let api = TestApi::with_delivery(DeliveryStatus::Scheduled).await;

    for value in ["cancelled", "scheduled", "inconnu"] {
        let (status, body) = api
            .change_status(Some(&courier()), json!({ "status": value }))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{value}");
        assert_eq!(body["statusCode"], 422);
    }

    api.cleanup().await;
}
