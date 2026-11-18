//! Route de santé : permet à Kong et à l'orchestrateur de vérifier que le service répond.

use axum::{Json, Router, routing::get};
use serde::Serialize;

/// Corps de la réponse de `GET /v1/health`.
#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub status: &'static str,
}

/// Routes de santé, à monter sous `/v1`.
pub fn router() -> Router {
    Router::new().route("/health", get(health))
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok" })
}
