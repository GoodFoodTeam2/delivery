use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

use crate::common::{self, RESTAURANT_ID, RESTAURANT_SLUG};

fn slots_uri(restaurant: &str, query: &str) -> String {
    format!("/v1/restaurants/{restaurant}/delivery-slots{query}")
}

async fn app() -> axum::Router {
    let catalogue = common::spawn_catalogue(common::restaurant_fixture()).await;
    common::app_with_catalogue(&catalogue).await
}

#[tokio::test]
async fn returns_todays_slots_by_default() {
    let (status, body) = common::get_json(app().await, &slots_uri(RESTAURANT_ID, "")).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["restaurantId"], RESTAURANT_ID);
    assert_eq!(body["date"], "2026-11-18");
    assert_eq!(body["timezone"], "Europe/Paris");
    let slots = body["slots"].as_array().unwrap();
    // 11 créneaux le midi (12:00 → 14:30) et 15 le soir (19:00 → 22:30).
    assert_eq!(slots.len(), 26);
    assert_eq!(
        slots[0],
        json!({
            "startsAt": "2026-11-18T12:00:00+01:00",
            "endsAt": "2026-11-18T12:15:00+01:00"
        })
    );
    assert_eq!(slots[25]["startsAt"], "2026-11-18T22:30:00+01:00");
}

#[tokio::test]
async fn accepts_restaurant_slug() {
    let (status, body) = common::get_json(app().await, &slots_uri(RESTAURANT_SLUG, "")).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["restaurantId"], RESTAURANT_ID);
}

#[tokio::test]
async fn returns_slots_of_requested_date() {
    let uri = slots_uri(RESTAURANT_ID, "?date=2026-11-20");
    let (status, body) = common::get_json(app().await, &uri).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["date"], "2026-11-20");
    assert_eq!(body["slots"].as_array().unwrap().len(), 26);
    assert_eq!(body["slots"][0]["startsAt"], "2026-11-20T12:00:00+01:00");
}

#[tokio::test]
async fn closed_day_returns_no_slot() {
    // Dimanche 22 novembre : le restaurant est fermé.
    let uri = slots_uri(RESTAURANT_ID, "?date=2026-11-22");
    let (status, body) = common::get_json(app().await, &uri).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["slots"], json!([]));
}

#[tokio::test]
async fn rejects_date_outside_seven_days() {
    for date in ["2026-11-17", "2026-11-25"] {
        let uri = slots_uri(RESTAURANT_ID, &format!("?date={date}"));
        let (status, body) = common::get_json(app().await, &uri).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "date {date}");
        assert_eq!(body["statusCode"], 422);
        assert_eq!(body["error"], "Unprocessable Entity");
    }
}

#[tokio::test]
async fn rejects_malformed_date() {
    let uri = slots_uri(RESTAURANT_ID, "?date=18-11-2026");
    let (status, _) = common::get(app().await, &uri).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn unknown_restaurant_returns_not_found() {
    let uri = slots_uri("restaurant-inconnu", "");
    let (status, body) = common::get_json(app().await, &uri).await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        json!({ "statusCode": 404, "message": "Restaurant introuvable", "error": "Not Found" })
    );
}

#[tokio::test]
async fn unreachable_catalogue_returns_service_unavailable() {
    let app = common::app_with_catalogue(common::UNREACHABLE_CATALOGUE).await;
    let (status, body) = common::get_json(app, &slots_uri(RESTAURANT_ID, "")).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["statusCode"], 503);
}

#[tokio::test]
async fn failing_catalogue_returns_service_unavailable() {
    let catalogue = common::spawn_failing_catalogue().await;
    let app = common::app_with_catalogue(&catalogue).await;
    let (status, _) = common::get(app, &slots_uri(RESTAURANT_ID, "")).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn invalid_catalogue_response_returns_service_unavailable() {
    let mut restaurant = common::restaurant_fixture();
    restaurant["timezone"] = "Europe/Atlantis".into();
    let catalogue = common::spawn_catalogue(restaurant).await;
    let app = common::app_with_catalogue(&catalogue).await;
    let (status, _) = common::get(app, &slots_uri(RESTAURANT_ID, "")).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn forwards_the_kong_request_id_to_the_catalogue() {
    let (catalogue, received) =
        common::spawn_recording_catalogue(common::restaurant_fixture()).await;
    let app = common::app_with_catalogue(&catalogue).await;
    let request_id = "3c6c2a1e9f0b4d6a8e7f5c4b3a2d1e0f";

    let request = Request::builder()
        .uri(slots_uri(RESTAURANT_ID, ""))
        .header("x-kong-request-id", request_id)
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // Sans Kong (ou valeur illisible) : rien n'est transmis.
    let request = Request::builder()
        .uri(slots_uri(RESTAURANT_ID, ""))
        .header("x-kong-request-id", "id avec espaces")
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    assert_eq!(
        *received.lock().unwrap(),
        vec![Some(request_id.to_owned()), None]
    );
}
