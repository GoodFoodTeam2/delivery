//! Microservice Livraison de GoodFood.

pub mod auth;
pub mod catalogue;
pub mod clock;
pub mod config;
pub mod database;
pub mod deliveries;
pub mod error;
pub mod events;
pub mod health;
pub mod openapi;
pub mod request_log;
pub mod slots;
pub mod tracking;

use axum::Router;
use mongodb::Database;
use tower_http::trace::{DefaultOnResponse, TraceLayer};
use tracing::Level;

use crate::auth::AuthVerifier;
use crate::catalogue::CatalogueClient;
use crate::clock::Clock;
use crate::events::consumer::EventBusStatus;

/// État partagé par toutes les routes. Il ne contient que des accès à des ressources
/// externes : le service ne garde aucune donnée en mémoire entre deux requêtes.
#[derive(Clone)]
pub struct AppState {
    pub db: Database,
    pub catalogue: CatalogueClient,
    pub clock: Clock,
    /// Connexion à l'Event Bus, tenue à jour par le consommateur d'événements.
    pub event_bus: EventBusStatus,
    /// Vérification des jetons d'authentification.
    pub auth: AuthVerifier,
}

/// Construit le routeur de l'application. Toutes les routes métier sont versionnées sous
/// `/v1` ; la documentation est servie sur `/docs`.
pub fn app(state: AppState) -> Router {
    let v1 = Router::new()
        .merge(health::router())
        .merge(slots::router())
        .merge(deliveries::router())
        .merge(tracking::router());

    Router::new()
        .nest("/v1", v1)
        .merge(openapi::swagger_ui())
        // Une ligne de log par requête : méthode, chemin, statut, durée et identifiant de
        // requête de Kong (`request_id`).
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(request_log::make_span)
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        )
        .with_state(state)
}
