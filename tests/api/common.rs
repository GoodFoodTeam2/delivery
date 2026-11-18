//! Outils partagés par les tests d'intégration.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use delivery::config::{DEFAULT_MONGO_DB, DEFAULT_MONGO_URI};
use delivery::{AppState, database};
use http_body_util::BodyExt;
use tower::ServiceExt;

/// Application branchée sur la base de test : `MONGO_URI` si définie (CI), sinon la base
/// lancée par `docker compose up -d mongo`.
pub async fn app_with_database() -> Router {
    let uri = std::env::var("MONGO_URI").unwrap_or_else(|_| DEFAULT_MONGO_URI.to_string());
    let db = database::connect(&uri, DEFAULT_MONGO_DB).await.unwrap();
    assert!(
        database::ping(&db).await.is_ok(),
        "MongoDB injoignable sur {uri} : lancer `docker compose up -d mongo` avant les tests"
    );
    delivery::app(AppState { db })
}

/// Application branchée sur une base injoignable (port fermé, délai court).
pub async fn app_without_database() -> Router {
    let uri = "mongodb://127.0.0.1:1/?directConnection=true&serverSelectionTimeoutMS=200";
    let db = database::connect(uri, DEFAULT_MONGO_DB).await.unwrap();
    delivery::app(AppState { db })
}

/// Envoie une requête GET à l'application sans ouvrir de port.
pub async fn get(app: Router, uri: &str) -> (StatusCode, Vec<u8>) {
    let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, body)
}
