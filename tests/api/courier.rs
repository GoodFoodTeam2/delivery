//! Parcours du livreur : commandes disponibles, réservation, désistement, livraisons en cours.
//! Chaque test a sa base. Heure figée : `common::NOW` (10:00 UTC).

use axum::http::{Method, StatusCode};
use delivery::deliveries::status::DeliveryStatus;
use serde_json::{Value, json};
use tokio::task::JoinSet;

use crate::back_office::{Restaurant, ids};
use crate::common::{self, RESTAURANT_ID, send_json, token};
use crate::deliveries::{
    COURIER_ID, CUSTOMER_ID, OTHER_COURIER_ID, OTHER_RESTAURANT_ID, TestApi, courier, franchisee,
};

async fn get(db: &mongodb::Database, uri: &str, token: Option<&str>) -> (StatusCode, Value) {
    send_json(common::app_on(db.clone()), Method::GET, uri, token, None).await
}

fn claim_uri(api: &TestApi) -> String {
    format!("/v1/deliveries/{}/claim", api.delivery.id)
}

async fn claim(api: &TestApi, token: &str) -> (StatusCode, Value) {
    send_json(api.app(), Method::POST, &claim_uri(api), Some(token), None).await
}

async fn release(api: &TestApi, token: &str) -> (StatusCode, Value) {
    send_json(
        api.app(),
        Method::DELETE,
        &claim_uri(api),
        Some(token),
        None,
    )
    .await
}

fn other_courier() -> String {
    token("courier", OTHER_COURIER_ID)
}

#[tokio::test]
async fn courier_lists_ready_deliveries_without_courier_by_slot() {
    let restaurant = Restaurant::new().await;
    let noon = restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T12:00:00Z",
            DeliveryStatus::Ready,
            None,
        )
        .await;
    let eleven = restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T11:00:00Z",
            DeliveryStatus::Ready,
            None,
        )
        .await;
    let elsewhere = restaurant
        .add(
            OTHER_RESTAURANT_ID,
            "2026-11-18T11:30:00Z",
            DeliveryStatus::Ready,
            None,
        )
        .await;
    // Pas disponibles : déjà affectée, pas prête, déjà partie.
    restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T10:30:00Z",
            DeliveryStatus::Ready,
            Some(OTHER_COURIER_ID),
        )
        .await;
    restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T10:30:00Z",
            DeliveryStatus::Preparing,
            None,
        )
        .await;
    restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T10:30:00Z",
            DeliveryStatus::InDelivery,
            Some(OTHER_COURIER_ID),
        )
        .await;

    let (status, body) = get(&restaurant.db, "/v1/deliveries/available", Some(&courier())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        ids(&body),
        [eleven.id.as_str(), elsewhere.id.as_str(), noon.id.as_str()]
    );
    assert_eq!(body["total"], 3);
    assert_eq!(body["totalPages"], 1);
    let item = &body["items"][0];
    assert_eq!(item["status"], "ready");
    assert_eq!(item["orderNumber"], "GF-20261118-0001");
    assert_eq!(item["restaurantId"], RESTAURANT_ID);
    assert_eq!(item["scheduledAt"], "2026-11-18T11:00:00Z");
    assert_eq!(item["postalCode"], "31000");
    assert_eq!(item["city"], "Toulouse");
    assert_eq!(item["late"], false);
    // Ni adresse complète ni contact du client avant la réservation (ENF-05).
    let text = body.to_string();
    for hidden in ["rue de la Paix", "Dupont", "+336", CUSTOMER_ID] {
        assert!(!text.contains(hidden), "{hidden}");
    }

    // Filtre par restaurant et pagination.
    let uri = format!("/v1/deliveries/available?restaurantId={RESTAURANT_ID}");
    let (status, body) = get(&restaurant.db, &uri, Some(&courier())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(ids(&body), [eleven.id.as_str(), noon.id.as_str()]);
    let (_, body) = get(
        &restaurant.db,
        "/v1/deliveries/available?limit=1&page=2",
        Some(&courier()),
    )
    .await;
    assert_eq!(ids(&body), [elsewhere.id.as_str()]);
    assert_eq!(body["totalPages"], 3);

    restaurant.cleanup().await;
}

#[tokio::test]
async fn available_list_is_reserved_to_couriers_and_checks_parameters() {
    let restaurant = Restaurant::new().await;
    let db = &restaurant.db;
    let uri = "/v1/deliveries/available";

    for other in [
        token("client", CUSTOMER_ID),
        franchisee(),
        token("admin", "0194f3b0-6666-7000-8000-000000000001"),
    ] {
        let (status, body) = get(db, uri, Some(&other)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["message"], "Réservé aux livreurs");
    }
    let (status, _) = get(db, uri, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    for query in [
        "?restaurantId=pas-un-uuid",
        "?limit=0",
        "?page=0",
        "?inconnu=1",
    ] {
        let (status, body) = get(db, &format!("{uri}{query}"), Some(&courier())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query} : {body}");
    }

    restaurant.cleanup().await;
}

#[tokio::test]
async fn courier_claims_a_ready_delivery_then_delivers_it() {
    let api = TestApi::with_unassigned_delivery(DeliveryStatus::Ready).await;

    let (status, body) = claim(&api, &courier()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["courierId"], COURIER_ID);
    assert_eq!(body["courierAssignedAt"], common::NOW);
    let assignment = api.stored().await.assignment.unwrap();
    assert_eq!(assignment.courier_id, COURIER_ID);
    assert_eq!(assignment.assigned_by, COURIER_ID);

    // Requête répétée : sans effet.
    let before = api.stored().await;
    let (status, _) = claim(&api, &courier()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(api.stored().await, before);

    // Un autre livreur arrive trop tard.
    let (status, body) = claim(&api, &other_courier()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["message"],
        "Livraison déjà réservée par un autre livreur"
    );
    assert_eq!(api.stored().await, before);

    // Plus dans la liste ; détail complet pour le livreur qui l'a réservée.
    let (_, body) = api
        .get("/v1/deliveries/available", Some(&other_courier()))
        .await;
    assert_eq!(body["total"], 0);
    let (status, body) = api
        .get(
            &format!("/v1/deliveries/{}", api.delivery.id),
            Some(&courier()),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["address"]["line1"], "12 rue de la Paix");
    assert_eq!(body["items"][0]["name"], "Burger");
    assert_eq!(body["items"][0]["quantity"], 2);

    for step in ["in_delivery", "delivered"] {
        let (status, body) = api
            .change_status(Some(&courier()), json!({ "status": step }))
            .await;
        assert_eq!(status, StatusCode::OK, "{step} : {body}");
    }

    let (status, body) = api
        .get(
            "/v1/deliveries/mine?includeDelivered=true",
            Some(&courier()),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["status"], "delivered");

    let (_, body) = api
        .get(
            "/v1/deliveries/mine?includeDelivered=true",
            Some(&other_courier()),
        )
        .await;
    assert_eq!(body["total"], 0);

    api.cleanup().await;
}

#[tokio::test]
async fn only_a_ready_delivery_can_be_claimed() {
    for status in [
        DeliveryStatus::PendingPayment,
        DeliveryStatus::Scheduled,
        DeliveryStatus::Preparing,
        DeliveryStatus::Cancelled,
    ] {
        let api = TestApi::with_unassigned_delivery(status).await;

        let (code, body) = claim(&api, &courier()).await;
        assert_eq!(code, StatusCode::CONFLICT, "{status:?} : {body}");
        assert_eq!(
            body["message"],
            format!(
                "Livraison non disponible ({}) : seule une commande prête se réserve",
                status.as_str()
            )
        );
        assert_eq!(api.stored().await.assignment, None);

        api.cleanup().await;
    }
}

#[tokio::test]
async fn claim_is_reserved_to_couriers() {
    let api = TestApi::with_unassigned_delivery(DeliveryStatus::Ready).await;

    for other in [token("client", CUSTOMER_ID), franchisee()] {
        let (status, _) = claim(&api, &other).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let (status, _) = send_json(api.app(), Method::POST, &claim_uri(&api), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = send_json(
        api.app(),
        Method::POST,
        "/v1/deliveries/inconnue/claim",
        Some(&courier()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(api.stored().await.assignment, None);

    api.cleanup().await;
}

#[tokio::test]
async fn simultaneous_claims_have_a_single_winner() {
    let api = TestApi::with_unassigned_delivery(DeliveryStatus::Ready).await;

    let mut claims = JoinSet::new();
    for n in 0..8 {
        let app = api.app();
        let uri = claim_uri(&api);
        let courier = token(
            "courier",
            &format!("0194f3b0-4444-7000-8000-0000000001{n:02}"),
        );
        claims.spawn(async move {
            send_json(app, Method::POST, &uri, Some(&courier), None)
                .await
                .0
        });
    }
    let statuses = claims.join_all().await;
    let winners = statuses.iter().filter(|s| **s == StatusCode::OK).count();
    let losers = statuses
        .iter()
        .filter(|s| **s == StatusCode::CONFLICT)
        .count();
    assert_eq!((winners, losers), (1, 7), "{statuses:?}");
    assert!(api.stored().await.assignment.is_some());

    api.cleanup().await;
}

#[tokio::test]
async fn courier_releases_a_delivery_before_leaving() {
    let api = TestApi::with_unassigned_delivery(DeliveryStatus::Ready).await;
    claim(&api, &courier()).await;

    // Un autre livreur ne peut pas le désister.
    let (status, _) = release(&api, &other_courier()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, body) = release(&api, &courier()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(api.stored().await.assignment, None);
    // De nouveau disponible pour tous.
    let (_, body) = api
        .get("/v1/deliveries/available", Some(&other_courier()))
        .await;
    assert_eq!(ids(&body), [api.delivery.id.as_str()]);
    // Plus la sienne : introuvable.
    let (status, _) = release(&api, &courier()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    api.cleanup().await;
}

#[tokio::test]
async fn courier_cannot_release_once_gone() {
    let api = TestApi::with_delivery(DeliveryStatus::InDelivery).await;

    let (status, body) = release(&api, &courier()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["message"],
        "Désistement impossible pour une livraison au statut in_delivery : livreur déjà parti"
    );
    assert!(api.stored().await.assignment.is_some());

    api.cleanup().await;
}

#[tokio::test]
async fn courier_lists_own_unfinished_deliveries() {
    let restaurant = Restaurant::new().await;
    let gone = restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T11:00:00Z",
            DeliveryStatus::InDelivery,
            Some(COURIER_ID),
        )
        .await;
    let ready = restaurant
        .add(
            OTHER_RESTAURANT_ID,
            "2026-11-18T11:30:00Z",
            DeliveryStatus::Ready,
            Some(COURIER_ID),
        )
        .await;
    // Terminées, ou d'un autre livreur : absentes.
    restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T09:00:00Z",
            DeliveryStatus::Delivered,
            Some(COURIER_ID),
        )
        .await;
    restaurant
        .add(
            RESTAURANT_ID,
            "2026-11-18T11:00:00Z",
            DeliveryStatus::Ready,
            Some(OTHER_COURIER_ID),
        )
        .await;

    let (status, body) = get(&restaurant.db, "/v1/deliveries/mine", Some(&courier())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(ids(&body), [gone.id.as_str(), ready.id.as_str()]);
    assert_eq!(body["total"], 2);
    // Détail complet : le livreur doit trouver l'adresse et joindre le client.
    assert_eq!(body["items"][0]["address"]["line1"], "12 rue de la Paix");
    assert_eq!(body["items"][0]["contact"]["phone"], "+33612345678");

    let (status, _) = get(&restaurant.db, "/v1/deliveries/mine", Some(&franchisee())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = get(
        &restaurant.db,
        "/v1/deliveries/mine?limit=101",
        Some(&courier()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    restaurant.cleanup().await;
}
