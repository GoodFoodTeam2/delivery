use crate::common;

use axum::http::StatusCode;
use serde_json::json;

#[tokio::test]
async fn health_is_ok_when_database_is_up() {
    let (status, body) = common::get(common::app_with_database().await, "/v1/health").await;

    assert_eq!(status, StatusCode::OK);
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json, json!({ "status": "ok", "database": "up" }));
}

#[tokio::test]
async fn health_is_degraded_when_database_is_down() {
    let (status, body) = common::get(common::app_without_database().await, "/v1/health").await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json, json!({ "status": "degraded", "database": "down" }));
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
