//! Logistique des livraisons côté franchisé (SCRUM-105) : liste par créneau et par statut,
//! retards, affectation d'un livreur. Chaque test a sa base. Heure figée : `common::NOW`
//! (10:00 UTC).

use axum::http::{Method, StatusCode};
use delivery::deliveries::model::{Assignment, Delivery, StatusChange, to_bson};
use delivery::deliveries::planning::Planned;
use delivery::deliveries::repository;
use delivery::deliveries::status::DeliveryStatus;
use mongodb::Database;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::common::{self, RESTAURANT_ID, send_json, token};
use crate::deliveries::{
    COURIER_ID, FRANCHISEE_ID, OTHER_COURIER_ID, OTHER_RESTAURANT_ID, TestApi, courier, franchisee,
    order, other_franchisee, utc,
};

/// Base propre au test, remplie de livraisons au besoin (aussi utilisée par `courier`).
pub struct Restaurant {
    pub db: Database,
}

impl Restaurant {
    pub async fn new() -> Self {
        let suffix = Uuid::now_v7().simple().to_string();
        let db = common::named_test_database(&format!("delivery_test_{suffix}")).await;
        repository::ensure_indexes(&db).await.unwrap();
        Self { db }
    }

    /// Ajoute une livraison du restaurant `restaurant_id` au créneau et au statut donnés.
    pub async fn add(
        &self,
        restaurant_id: &str,
        scheduled_at: &str,
        status: DeliveryStatus,
        courier_id: Option<&str>,
    ) -> Delivery {
        let mut order = order();
        order.restaurant_id = restaurant_id.to_string();
        let mut delivery = Delivery::from_order(
            "event-1",
            &order,
            Planned {
                requested_at: None,
                scheduled_at: utc(scheduled_at),
            },
            utc("2026-11-18T08:00:00Z"),
        );
        delivery.status = status;
        if status != DeliveryStatus::PendingPayment {
            delivery.status_history.push(StatusChange::from_event(
                status,
                utc("2026-11-18T08:01:00Z"),
                "event-2",
            ));
        }
        delivery.assignment =
            courier_id.map(|id| Assignment::new(id, utc("2026-11-18T08:02:00Z"), FRANCHISEE_ID));
        repository::insert(&self.db, &delivery).await.unwrap();
        delivery
    }

    async fn list(&self, query: &str, token: Option<&str>) -> (StatusCode, Value) {
        let uri = format!("/v1/back-office/restaurants/{RESTAURANT_ID}/deliveries{query}");
        send_json(
            common::app_on(self.db.clone()),
            Method::GET,
            &uri,
            token,
            None,
        )
        .await
    }

    pub async fn cleanup(self) {
        self.db.drop().await.unwrap();
    }
}

pub fn ids(body: &Value) -> Vec<String> {
    body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap().to_string())
        .collect()
}

fn courier_uri(api: &TestApi) -> String {
    format!(
        "/v1/back-office/restaurants/{RESTAURANT_ID}/deliveries/{}/courier",
        api.delivery.id
    )
}

async fn assign(api: &TestApi, token: &str, courier_id: &str) -> (StatusCode, Value) {
    send_json(
        api.app(),
        Method::PUT,
        &courier_uri(api),
        Some(token),
        Some(json!({ "courierId": courier_id })),
    )
    .await
}

async fn unassign(api: &TestApi, token: &str) -> (StatusCode, Value) {
    send_json(
        api.app(),
        Method::DELETE,
        &courier_uri(api),
        Some(token),
        None,
    )
    .await
}

#[tokio::test]
async fn franchisee_lists_restaurant_deliveries_by_slot() {
    let restaurant = Restaurant::new().await;
    let noon = restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T12:00:00Z",
            DeliveryStatus::Failed,
            Some(COURIER_ID),
        )
        .await;
    let half_past_ten = restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T10:30:00Z",
            DeliveryStatus::Preparing,
            None,
        )
        .await;
    let eleven = restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T11:00:00Z",
            DeliveryStatus::Scheduled,
            None,
        )
        .await;
    restaurant
        .add(
            OTHER_RESTAURANT_ID,
            "2026-11-18T11:00:00Z",
            DeliveryStatus::Scheduled,
            None,
        )
        .await;

    let (status, body) = restaurant.list("", Some(&franchisee())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Par créneau croissant, sans la livraison de l'autre restaurant.
    assert_eq!(
        ids(&body),
        [
            half_past_ten.id.as_str(),
            eleven.id.as_str(),
            noon.id.as_str()
        ]
    );
    assert_eq!(body["total"], 3);
    assert_eq!(body["page"], 1);
    assert_eq!(body["limit"], 20);
    assert_eq!(body["totalPages"], 1);
    assert_eq!(body["items"][2]["courierId"], COURIER_ID);
    assert_eq!(body["items"][2]["status"], "failed");

    // Créneaux du service de 10:30 à 12:00 (exclu).
    let (status, body) = restaurant
        .list(
            "?from=2026-11-18T10:30:00Z&to=2026-11-18T12:00:00Z",
            Some(&franchisee()),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(ids(&body), [half_past_ten.id.as_str(), eleven.id.as_str()]);

    restaurant.cleanup().await;
}

#[tokio::test]
async fn franchisee_filters_by_status_and_assignment() {
    let restaurant = Restaurant::new().await;
    let scheduled = restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T11:00:00Z",
            DeliveryStatus::Scheduled,
            None,
        )
        .await;
    let preparing = restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T11:15:00Z",
            DeliveryStatus::Preparing,
            Some(COURIER_ID),
        )
        .await;
    let failed = restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T11:30:00Z",
            DeliveryStatus::Failed,
            Some(COURIER_ID),
        )
        .await;

    let (_, body) = restaurant
        .list("?status=scheduled&status=preparing", Some(&franchisee()))
        .await;
    assert_eq!(ids(&body), [scheduled.id.as_str(), preparing.id.as_str()]);

    // Les échecs de livraison.
    let (_, body) = restaurant.list("?status=failed", Some(&franchisee())).await;
    assert_eq!(ids(&body), [failed.id.as_str()]);

    // Les livraisons à affecter, puis celles déjà affectées.
    let (_, body) = restaurant
        .list("?assigned=false", Some(&franchisee()))
        .await;
    assert_eq!(ids(&body), [scheduled.id.as_str()]);
    let (_, body) = restaurant
        .list("?assigned=true&status=preparing", Some(&franchisee()))
        .await;
    assert_eq!(ids(&body), [preparing.id.as_str()]);

    restaurant.cleanup().await;
}

#[tokio::test]
async fn franchisee_sees_late_deliveries() {
    let restaurant = Restaurant::new().await;
    // Il est 10:00 : créneau 09:30–09:45 dépassé de 15 minutes.
    let late = restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T09:30:00Z",
            DeliveryStatus::Preparing,
            Some(COURIER_ID),
        )
        .await;
    // Créneau 09:50–10:05 : pas encore en retard.
    let on_time = restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T09:50:00Z",
            DeliveryStatus::Scheduled,
            None,
        )
        .await;
    // Créneau passé, mais livraison terminée en échec : pas un retard.
    restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T09:00:00Z",
            DeliveryStatus::Failed,
            Some(COURIER_ID),
        )
        .await;

    let (status, body) = restaurant.list("?late=true", Some(&franchisee())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(ids(&body), [late.id.as_str()]);
    assert_eq!(body["items"][0]["late"], true);
    assert_eq!(body["items"][0]["delayMinutes"], 15);

    let (_, body) = restaurant
        .list("?status=scheduled", Some(&franchisee()))
        .await;
    assert_eq!(ids(&body), [on_time.id.as_str()]);
    assert_eq!(body["items"][0]["late"], false);
    assert!(body["items"][0]["delayMinutes"].is_null());

    restaurant.cleanup().await;
}

#[tokio::test]
async fn restaurant_deliveries_are_paginated() {
    let restaurant = Restaurant::new().await;
    let mut created = Vec::new();
    for slot in ["11:00", "11:15", "11:30", "11:45", "12:00"] {
        let delivery = restaurant
            .add(
                RESTAURANT_ID,
                &format!("2026-11-18T{slot}:00Z"),
                DeliveryStatus::Scheduled,
                None,
            )
            .await;
        created.push(delivery.id);
    }

    let (status, body) = restaurant
        .list("?page=2&limit=2", Some(&franchisee()))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(ids(&body), created[2..4]);
    assert_eq!(body["total"], 5);
    assert_eq!(body["totalPages"], 3);

    let (_, body) = restaurant
        .list("?page=4&limit=2", Some(&franchisee()))
        .await;
    assert!(ids(&body).is_empty());
    assert_eq!(body["total"], 5);

    restaurant.cleanup().await;
}

#[tokio::test]
async fn only_the_franchisee_of_the_restaurant_and_admin_list_its_deliveries() {
    let restaurant = Restaurant::new().await;

    let (status, _) = restaurant.list("", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let outsiders = [
        other_franchisee(),
        courier(),
        token("client", "0194f3b0-3333-7000-8000-000000000001"),
    ];
    for outsider in outsiders {
        let (status, body) = restaurant.list("", Some(&outsider)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(
            body["message"],
            "Réservé au franchisé du restaurant et à l'administrateur"
        );
    }

    let admin = token("admin", "0194f3b0-6666-7000-8000-000000000001");
    let (status, body) = restaurant.list("", Some(&admin)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 0);
    assert_eq!(body["totalPages"], 0);

    restaurant.cleanup().await;
}

#[tokio::test]
async fn invalid_list_parameters_are_refused() {
    let restaurant = Restaurant::new().await;

    for query in [
        "?status=shipped",
        "?page=0",
        "?limit=0",
        "?limit=101",
        "?from=hier",
        "?from=2026-11-18T12:00:00Z&to=2026-11-18T11:00:00Z",
        "?customerId=autre-client",
    ] {
        let (status, body) = restaurant.list(query, Some(&franchisee())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query} : {body}");
        assert_eq!(body["statusCode"], 400);
    }

    let (status, body) = send_json(
        common::app_on(restaurant.db.clone()),
        Method::GET,
        "/v1/back-office/restaurants/capitole/deliveries",
        Some(&franchisee()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "Identifiant de restaurant invalide : UUID attendu"
    );

    restaurant.cleanup().await;
}

#[tokio::test]
async fn franchisee_assigns_a_courier_who_then_delivers() {
    let api = TestApi::with_unassigned_delivery(DeliveryStatus::Ready).await;

    let (status, body) = assign(&api, &franchisee(), COURIER_ID).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["courierId"], COURIER_ID);
    assert_eq!(body["courierAssignedAt"], common::NOW);

    let stored = api.stored().await.assignment.unwrap();
    assert_eq!(stored.courier_id, COURIER_ID);
    assert_eq!(stored.assigned_by, FRANCHISEE_ID);

    // Le livreur affecté récupère la commande prête et la livre.
    for step in ["in_delivery", "delivered"] {
        let (status, body) = api
            .change_status(Some(&courier()), json!({ "status": step }))
            .await;
        assert_eq!(status, StatusCode::OK, "{step} : {body}");
    }
    assert_eq!(api.stored().await.status, DeliveryStatus::Delivered);

    api.cleanup().await;
}

#[tokio::test]
async fn assigning_the_same_courier_twice_has_no_effect_and_another_replaces_them() {
    let api = TestApi::with_delivery(DeliveryStatus::Ready).await;
    let before = api.stored().await;

    let (status, body) = assign(&api, &franchisee(), COURIER_ID).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(api.stored().await, before);

    let (status, body) = assign(&api, &franchisee(), OTHER_COURIER_ID).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["courierId"], OTHER_COURIER_ID);

    // L'ancien livreur n'a plus accès à la livraison.
    let (status, _) = api
        .get(
            &format!("/v1/deliveries/{}", api.delivery.id),
            Some(&courier()),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = api
        .change_status(
            Some(&token("courier", OTHER_COURIER_ID)),
            json!({ "status": "in_delivery" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    api.cleanup().await;
}

#[tokio::test]
async fn courier_cannot_be_assigned_once_gone_or_before_payment() {
    for status in [
        DeliveryStatus::PendingPayment,
        DeliveryStatus::InDelivery,
        DeliveryStatus::Delivered,
        DeliveryStatus::Failed,
        DeliveryStatus::Cancelled,
    ] {
        let api = TestApi::with_unassigned_delivery(status).await;

        let (code, body) = assign(&api, &franchisee(), OTHER_COURIER_ID).await;
        assert_eq!(code, StatusCode::CONFLICT, "{status:?} : {body}");
        assert_eq!(
            body["message"],
            format!(
                "Affectation impossible pour une livraison au statut {} : seulement planifiée, en préparation ou prête",
                status.as_str()
            )
        );
        assert_eq!(api.stored().await.assignment, None);

        api.cleanup().await;
    }
}

#[tokio::test]
async fn assignment_is_limited_to_the_restaurant_of_the_franchisee() {
    let api = TestApi::with_unassigned_delivery(DeliveryStatus::Scheduled).await;

    // Restaurant d'un autre franchisé : 403.
    let (status, _) = assign(&api, &other_franchisee(), COURIER_ID).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for role in ["courier", "client"] {
        let (status, _) = assign(&api, &token(role, COURIER_ID), COURIER_ID).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{role}");
    }

    // Livraison d'un autre restaurant, par l'URL de son propre restaurant : introuvable.
    let uri = format!(
        "/v1/back-office/restaurants/{OTHER_RESTAURANT_ID}/deliveries/{}/courier",
        api.delivery.id
    );
    let (status, body) = send_json(
        api.app(),
        Method::PUT,
        &uri,
        Some(&other_franchisee()),
        Some(json!({ "courierId": COURIER_ID })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(api.stored().await.assignment, None);

    // L'administrateur affecte dans tous les restaurants.
    let admin = token("admin", "0194f3b0-6666-7000-8000-000000000001");
    let (status, body) = assign(&api, &admin, COURIER_ID).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    api.cleanup().await;
}

#[tokio::test]
async fn invalid_courier_or_unknown_delivery_is_refused() {
    let api = TestApi::with_unassigned_delivery(DeliveryStatus::Scheduled).await;

    for body in [
        json!({ "courierId": "jean" }),
        json!({}),
        json!({ "courierId": COURIER_ID, "name": "Jean" }),
    ] {
        let (status, response) = send_json(
            api.app(),
            Method::PUT,
            &courier_uri(&api),
            Some(&franchisee()),
            Some(body.clone()),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body} : {response}"
        );
    }

    let uri = format!(
        "/v1/back-office/restaurants/{RESTAURANT_ID}/deliveries/{}/courier",
        Uuid::now_v7()
    );
    let (status, _) = send_json(
        api.app(),
        Method::PUT,
        &uri,
        Some(&franchisee()),
        Some(json!({ "courierId": COURIER_ID })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    api.cleanup().await;
}

#[tokio::test]
async fn franchisee_removes_the_courier_before_departure() {
    let api = TestApi::with_delivery(DeliveryStatus::Preparing).await;

    let (status, body) = unassign(&api, &franchisee()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["courierId"].is_null());
    assert_eq!(api.stored().await.assignment, None);

    // Sans livreur : rien à faire.
    let (status, _) = unassign(&api, &franchisee()).await;
    assert_eq!(status, StatusCode::OK);

    // Le livreur retiré ne la voit plus et ne peut plus la faire avancer.
    let (status, _) = api
        .change_status(Some(&courier()), json!({ "status": "in_delivery" }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    api.cleanup().await;
}

#[tokio::test]
async fn courier_cannot_be_removed_once_gone() {
    let api = TestApi::with_delivery(DeliveryStatus::InDelivery).await;

    let (status, body) = unassign(&api, &franchisee()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(api.stored().await.courier_id(), Some(COURIER_ID));

    api.cleanup().await;
}

#[tokio::test]
async fn assignment_is_refused_if_the_status_changed_meanwhile() {
    let api = TestApi::with_unassigned_delivery(DeliveryStatus::Scheduled).await;

    // La livraison part entre la lecture et l'écriture : l'écriture conditionnelle échoue.
    let gone = repository::set_assignment(
        &api.db,
        &api.delivery.id,
        OTHER_RESTAURANT_ID,
        Some(&Assignment::new(COURIER_ID, common::now(), FRANCHISEE_ID)),
        common::now(),
    )
    .await
    .unwrap();
    assert_eq!(gone, None, "autre restaurant");

    api.db
        .collection::<Delivery>("deliveries")
        .update_one(
            mongodb::bson::doc! { "_id": &api.delivery.id },
            mongodb::bson::doc! { "$set": { "status": "in_delivery", "updatedAt": to_bson(common::now()) } },
        )
        .await
        .unwrap();
    let gone = repository::set_assignment(
        &api.db,
        &api.delivery.id,
        RESTAURANT_ID,
        Some(&Assignment::new(COURIER_ID, common::now(), FRANCHISEE_ID)),
        common::now(),
    )
    .await
    .unwrap();
    assert_eq!(gone, None, "livraison partie");
    assert_eq!(api.stored().await.assignment, None);

    api.cleanup().await;
}
