//! Microservice Livraison de GoodFood.

pub mod catalogue;
pub mod clock;
pub mod config;
pub mod database;
pub mod error;
pub mod health;
pub mod openapi;
pub mod slots;

use axum::Router;
use mongodb::Database;
use tower_http::trace::{DefaultMakeSpan, DefaultOnResponse, TraceLayer};
use tracing::Level;

use crate::catalogue::CatalogueClient;
use crate::clock::Clock;

/// État partagé par toutes les routes. Il ne contient que des accès à des ressources
/// externes : le service ne garde aucune donnée en mémoire entre deux requêtes.
#[derive(Clone)]
pub struct AppState {
    pub db: Database,
    pub catalogue: CatalogueClient,
    pub clock: Clock,
}

/// Construit le routeur de l'application. Toutes les routes métier sont versionnées sous
/// `/v1` ; la documentation est servie sur `/docs`.
pub fn app(state: AppState) -> Router {
    let v1 = Router::new().merge(health::router()).merge(slots::router());

    Router::new()
        .nest("/v1", v1)
        .merge(openapi::swagger_ui())
        // Une ligne de log par requête : méthode, chemin, statut et durée.
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(DefaultMakeSpan::new().level(Level::INFO))
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        )
        .with_state(state)
}
