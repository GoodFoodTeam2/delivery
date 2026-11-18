//! Route de santé : permet à Kong et à l'orchestrateur de vérifier que le service et ses
//! dépendances (MongoDB, RabbitMQ) répondent.

use axum::extract::State;
use axum::http::StatusCode;
use axum::{Json, Router, routing::get};
use serde::Serialize;
use utoipa::ToSchema;

use crate::{AppState, database};

/// État global du service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ServiceStatus {
    /// Le service et toutes ses dépendances répondent.
    Ok,
    /// Le service répond mais une dépendance est injoignable.
    Degraded,
}

/// État d'une dépendance du service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum DependencyStatus {
    Up,
    Down,
}

/// Corps de la réponse de `GET /v1/health`.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub status: ServiceStatus,
    pub database: DependencyStatus,
    /// Connexion à RabbitMQ (réception des événements de commande).
    pub event_bus: DependencyStatus,
}

/// Routes de santé, à monter sous `/v1`.
pub fn router() -> Router<AppState> {
    Router::new().route("/health", get(health))
}

/// Vérifie que le service et ses dépendances répondent.
///
/// `503` seulement si MongoDB est injoignable : sans RabbitMQ, l'API (créneaux) fonctionne
/// encore, le service est alors `degraded`.
#[utoipa::path(
    get,
    path = "/v1/health",
    tag = "Santé",
    responses(
        (status = 200, description = "Le service répond (`degraded` si RabbitMQ est injoignable)", body = HealthResponse),
        (status = 503, description = "La base MongoDB est injoignable", body = HealthResponse),
    )
)]
pub async fn health(State(state): State<AppState>) -> (StatusCode, Json<HealthResponse>) {
    let database = match database::ping(&state.db).await {
        Ok(()) => DependencyStatus::Up,
        Err(err) => {
            tracing::warn!(error = %err, "base MongoDB injoignable");
            DependencyStatus::Down
        }
    };
    let event_bus = if state.event_bus.is_up() {
        DependencyStatus::Up
    } else {
        DependencyStatus::Down
    };

    let status = if database == DependencyStatus::Up && event_bus == DependencyStatus::Up {
        ServiceStatus::Ok
    } else {
        ServiceStatus::Degraded
    };
    let code = if database == DependencyStatus::Up {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };

    (
        code,
        Json(HealthResponse {
            status,
            database,
            event_bus,
        }),
    )
}
