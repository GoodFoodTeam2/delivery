//! Route de santé : permet à Kong et à l'orchestrateur de vérifier que le service et sa
//! base répondent.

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
pub struct HealthResponse {
    pub status: ServiceStatus,
    pub database: DependencyStatus,
}

/// Routes de santé, à monter sous `/v1`.
pub fn router() -> Router<AppState> {
    Router::new().route("/health", get(health))
}

/// Vérifie que le service et sa base MongoDB répondent.
#[utoipa::path(
    get,
    path = "/v1/health",
    tag = "Santé",
    responses(
        (status = 200, description = "Le service et sa base répondent", body = HealthResponse),
        (status = 503, description = "La base MongoDB est injoignable", body = HealthResponse),
    )
)]
pub async fn health(State(state): State<AppState>) -> (StatusCode, Json<HealthResponse>) {
    match database::ping(&state.db).await {
        Ok(()) => (
            StatusCode::OK,
            Json(HealthResponse {
                status: ServiceStatus::Ok,
                database: DependencyStatus::Up,
            }),
        ),
        Err(err) => {
            tracing::warn!(error = %err, "base MongoDB injoignable");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(HealthResponse {
                    status: ServiceStatus::Degraded,
                    database: DependencyStatus::Down,
                }),
            )
        }
    }
}
