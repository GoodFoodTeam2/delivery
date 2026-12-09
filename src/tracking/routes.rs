//! Routes du suivi sur carte (SCRUM-135). Toutes demandent un jeton (`auth`).

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};

use crate::AppState;
use crate::auth::{AuthenticatedUser, Role};
use crate::deliveries;
use crate::deliveries::repository::DeliveryKey;
use crate::deliveries::routes::{database_unavailable, find, not_found};
use crate::error::{ApiError, ErrorBody};
use crate::tracking::model::Position;
use crate::tracking::repository::{self, SaveOutcome};
use crate::tracking::{access, rules};

/// Routes du suivi, à monter sous `/v1`.
pub fn router() -> Router<AppState> {
    Router::new().route("/deliveries/{deliveryId}/position", post(report_position))
}

/// Envoie la position du livreur pendant la livraison (application mobile du livreur).
///
/// Seul le livreur affecté envoie sa position, et seulement quand la livraison est en cours
/// (`in_delivery`). Une position plus ancienne que la dernière reçue est ignorée : la route
/// répond quand même `204`, un nouvel envoi est sans effet.
#[utoipa::path(
    post,
    path = "/v1/deliveries/{deliveryId}/position",
    tag = "Suivi sur carte",
    security(("bearer" = [])),
    params(("deliveryId" = String, Path, description = "Identifiant de la livraison")),
    request_body = Position,
    responses(
        (status = 204, description = "Position enregistrée (ou plus ancienne que la dernière reçue : ignorée)"),
        (status = 401, description = "Jeton absent ou invalide", body = ErrorBody),
        (status = 403, description = "Pas le rôle livreur, ou livraison non affectée à ce livreur", body = ErrorBody),
        (status = 404, description = "Livraison introuvable (ou affectée à un autre livreur)", body = ErrorBody),
        (status = 409, description = "Livraison pas en cours : suivi fermé", body = ErrorBody),
        (status = 422, description = "Coordonnées invalides, position trop ancienne ou dans le futur", body = ErrorBody),
        (status = 503, description = "Base de données indisponible", body = ErrorBody),
    )
)]
pub async fn report_position(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    Path(delivery_id): Path<String>,
    body: Result<Json<Position>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    if user.role != Role::Courier {
        return Err(ApiError::forbidden(
            "Seul le livreur affecté à la livraison peut envoyer sa position",
        ));
    }
    // Le message d'erreur décrit le champ refusé, jamais sa valeur : pas de position en clair.
    let Json(position) = body.map_err(|rejection| {
        ApiError::new(
            rejection.status(),
            format!("Corps de requête invalide : {}", rejection.body_text()),
        )
    })?;

    let delivery = find(&state, DeliveryKey::Id(&delivery_id)).await?;
    // 404 plutôt que 403 : ne pas révéler une livraison affectée à un autre livreur.
    if !deliveries::access::can_read(&user, &delivery) {
        return Err(not_found());
    }
    if !access::can_report_position(&user, &delivery) {
        return Err(ApiError::forbidden(
            "Cette livraison n'est pas affectée à ce livreur",
        ));
    }
    if !rules::is_tracking_open(delivery.status) {
        return Err(ApiError::conflict(format!(
            "Livraison pas en cours ({}) : position non enregistrée",
            delivery.status.as_str()
        )));
    }
    let now = state.clock.now();
    rules::check_recorded_at(position.recorded_at(), now)
        .map_err(|err| ApiError::unprocessable(format!("Position refusée : {err}")))?;

    let outcome = repository::save(&state.db, &delivery.id, &user.id, &position, now)
        .await
        .map_err(database_unavailable)?;
    // Niveau debug : une position toutes les quelques secondes par livreur. Jamais les
    // coordonnées (ENF-05).
    tracing::debug!(
        delivery_id = %delivery.id,
        outdated = outcome == SaveOutcome::Outdated,
        "position du livreur reçue"
    );
    Ok(StatusCode::NO_CONTENT)
}
