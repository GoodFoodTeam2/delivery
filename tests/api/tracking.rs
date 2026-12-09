//! Envoi de la position du livreur (SCRUM-135). Chaque test a sa base.

use axum::http::{Method, StatusCode};
use delivery::deliveries::status::DeliveryStatus;
use delivery::tracking::model::CourierPosition;
use delivery::tracking::repository;
use futures_lite::StreamExt;
use serde_json::{Value, json};

use crate::common::{send_json, token};
use crate::deliveries::{COURIER_ID, OTHER_COURIER_ID, TestApi, courier, franchisee, utc};

/// Position du livreur à Toulouse, mesurée `seconds_before_now` secondes avant `common::NOW`
/// (10:00:00Z).
fn position(seconds_before_now: i64, latitude: f64) -> Value {
    let recorded_at = utc(crate::common::NOW) - chrono::TimeDelta::seconds(seconds_before_now);
    json!({
        "latitude": latitude,
        "longitude": 1.444,
        "recordedAt": recorded_at.to_rfc3339(),
    })
}

async fn report(api: &TestApi, token: Option<&str>, body: Value) -> (StatusCode, Value) {
    let uri = format!("/v1/deliveries/{}/position", api.delivery.id);
    send_json(api.app(), Method::POST, &uri, token, Some(body)).await
}

async fn stored(api: &TestApi) -> Option<CourierPosition> {
    repository::find(&api.db, &api.delivery.id).await.unwrap()
}

#[tokio::test]
async fn assigned_courier_reports_position_during_delivery() {
    let api = TestApi::with_delivery(DeliveryStatus::InDelivery).await;

    let (status, body) = report(&api, Some(&courier()), position(10, 43.6045)).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let stored = stored(&api).await.unwrap();
    assert_eq!(stored.courier_id, COURIER_ID);
    assert_eq!(stored.latitude, 43.6045);
    assert_eq!(stored.longitude, 1.444);
    assert_eq!(
        stored.recorded_at.timestamp_millis(),
        (utc(crate::common::NOW) - chrono::TimeDelta::seconds(10)).timestamp_millis()
    );
    assert_eq!(
        stored.updated_at.timestamp_millis(),
        utc(crate::common::NOW).timestamp_millis()
    );
    api.cleanup().await;
}

#[tokio::test]
async fn newer_position_replaces_the_previous_one_and_older_is_ignored() {
    let api = TestApi::with_delivery(DeliveryStatus::InDelivery).await;

    report(&api, Some(&courier()), position(30, 43.60)).await;
    let (status, _) = report(&api, Some(&courier()), position(20, 43.61)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(stored(&api).await.unwrap().latitude, 43.61);

    // Arrivée en retard, puis envoyée deux fois : la dernière position reste en place.
    for body in [position(25, 43.99), position(20, 43.98)] {
        let (status, _) = report(&api, Some(&courier()), body).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    assert_eq!(stored(&api).await.unwrap().latitude, 43.61);

    let count = repository::collection(&api.db)
        .find(mongodb::bson::doc! {})
        .await
        .unwrap()
        .count()
        .await;
    assert_eq!(count, 1, "une seule position par livraison");
    api.cleanup().await;
}

#[tokio::test]
async fn reporting_requires_a_valid_token() {
    let api = TestApi::with_delivery(DeliveryStatus::InDelivery).await;

    let (status, _) = report(&api, None, position(10, 43.6)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = report(&api, Some("pas-un-jeton"), position(10, 43.6)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(stored(&api).await.is_none());
    api.cleanup().await;
}

#[tokio::test]
async fn only_couriers_report_a_position() {
    let api = TestApi::with_delivery(DeliveryStatus::InDelivery).await;

    for token in [
        token("client", "0194f3b0-3333-7000-8000-000000000001"),
        franchisee(),
        token("admin", "0194f3b0-6666-7000-8000-000000000001"),
    ] {
        let (status, body) = report(&api, Some(&token), position(10, 43.6)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }
    assert!(stored(&api).await.is_none());
    api.cleanup().await;
}

#[tokio::test]
async fn courier_of_another_delivery_cannot_report() {
    let api = TestApi::with_delivery(DeliveryStatus::InDelivery).await;

    let (status, _) = report(
        &api,
        Some(&token("courier", OTHER_COURIER_ID)),
        position(10, 43.6),
    )
    .await;

    // Livraison affectée à un autre livreur : invisible pour lui.
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(stored(&api).await.is_none());
    api.cleanup().await;
}

#[tokio::test]
async fn unassigned_delivery_refuses_positions() {
    let api = TestApi::with_unassigned_delivery(DeliveryStatus::Preparing).await;

    let (status, _) = report(&api, Some(&courier()), position(10, 43.6)).await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(stored(&api).await.is_none());
    api.cleanup().await;
}

#[tokio::test]
async fn positions_are_refused_outside_the_delivery() {
    for delivery_status in [
        DeliveryStatus::Scheduled,
        DeliveryStatus::Preparing,
        DeliveryStatus::Delivered,
        DeliveryStatus::Failed,
    ] {
        let api = TestApi::with_delivery(delivery_status).await;

        let (status, body) = report(&api, Some(&courier()), position(10, 43.6)).await;

        assert_eq!(status, StatusCode::CONFLICT, "{delivery_status:?} : {body}");
        assert!(stored(&api).await.is_none());
        api.cleanup().await;
    }
}

#[tokio::test]
async fn invalid_positions_are_refused_without_echoing_them() {
    let api = TestApi::with_delivery(DeliveryStatus::InDelivery).await;

    for body in [
        // Latitude hors limites.
        position(10, 95.123),
        // Trop ancienne (plus de 2 minutes).
        position(121, 43.6045),
        // Dans le futur (plus de 30 secondes d'avance).
        position(-31, 43.6045),
        // Champ manquant.
        json!({ "latitude": 43.6045, "longitude": 1.444 }),
    ] {
        let (status, response) = report(&api, Some(&courier()), body.clone()).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body} : {response}"
        );
        let message = response["message"].as_str().unwrap();
        assert!(
            !message.contains("95.123") && !message.contains("43.6045"),
            "{message}"
        );
    }
    assert!(stored(&api).await.is_none());
    api.cleanup().await;
}

#[tokio::test]
async fn unknown_delivery_is_not_found() {
    let api = TestApi::with_delivery(DeliveryStatus::InDelivery).await;

    let (status, _) = send_json(
        api.app(),
        Method::POST,
        "/v1/deliveries/inconnue/position",
        Some(&courier()),
        Some(position(10, 43.6)),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    api.cleanup().await;
}

#[tokio::test]
async fn abandoned_positions_expire() {
    let api = TestApi::with_delivery(DeliveryStatus::InDelivery).await;

    repository::ensure_indexes(&api.db).await.unwrap();
    // Deux fois : sans effet si l'index existe déjà.
    repository::ensure_indexes(&api.db).await.unwrap();

    let indexes = repository::collection(&api.db)
        .list_indexes()
        .await
        .unwrap()
        .collect::<Vec<_>>()
        .await;
    let ttl = indexes
        .into_iter()
        .map(Result::unwrap)
        .find(|index| {
            index
                .options
                .as_ref()
                .and_then(|options| options.name.as_deref())
                == Some("updatedAt_ttl")
        })
        .expect("index TTL sur updatedAt");
    assert_eq!(
        ttl.options.unwrap().expire_after,
        Some(repository::EXPIRE_AFTER)
    );
    api.cleanup().await;
}
