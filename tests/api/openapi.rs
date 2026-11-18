use crate::common;

use axum::http::StatusCode;

#[tokio::test]
async fn serves_openapi_spec() {
    let (status, body) = common::get(common::app_without_database().await, "/docs-json").await;

    assert_eq!(status, StatusCode::OK);
    let spec: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert!(spec["paths"]["/v1/health"]["get"].is_object());
    assert!(spec["paths"]["/v1/restaurants/{restaurantId}/delivery-slots"]["get"].is_object());
}

#[tokio::test]
async fn serves_swagger_ui() {
    let (status, body) = common::get(common::app_without_database().await, "/docs/").await;

    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&body).contains("swagger"));
}
