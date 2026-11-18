use crate::common;

use axum::http::StatusCode;
use serde_json::json;

#[tokio::test]
async fn health_is_ok_when_database_and_event_bus_are_up() {
    let (status, json) =
        common::get_json(common::app_with_database(true).await, "/v1/health").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json,
        json!({ "status": "ok", "database": "up", "eventBus": "up" })
    );
}

#[tokio::test]
async fn health_is_degraded_but_available_when_event_bus_is_down() {
    let (status, json) =
        common::get_json(common::app_with_database(false).await, "/v1/health").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json,
        json!({ "status": "degraded", "database": "up", "eventBus": "down" })
    );
}

#[tokio::test]
async fn health_is_unavailable_when_database_is_down() {
    let (status, json) = common::get_json(common::app_without_database().await, "/v1/health").await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        json,
        json!({ "status": "degraded", "database": "down", "eventBus": "down" })
    );
}

#[tokio::test]
async fn routes_are_versioned() {
    let (status, _) = common::get(common::app_without_database().await, "/health").await;

    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn unknown_route_returns_not_found() {
    let (status, _) = common::get(common::app_without_database().await, "/v1/unknown").await;

    assert_eq!(status, StatusCode::NOT_FOUND);
}
