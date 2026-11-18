//! Microservice Livraison de GoodFood.

pub mod config;
pub mod health;

use axum::Router;

/// Construit le routeur de l'application. Toutes les routes sont versionnées sous `/v1`.
pub fn app() -> Router {
    let v1 = Router::new().merge(health::router());

    Router::new().nest("/v1", v1)
}
