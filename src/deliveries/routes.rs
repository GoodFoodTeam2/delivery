//! Routes des livraisons : consultation (suivi client) et changement de statut (SCRUM-104).
//! Toutes demandent un jeton (`auth`).

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::AppState;
use crate::auth::AuthenticatedUser;
use crate::deliveries::model::{Delivery, StatusChange, from_bson};
use crate::deliveries::repository::{self, DeliveryKey};
use crate::deliveries::status::{DeliveryStatus, ManualStatus, Transition, manual_transition};
use crate::deliveries::{access, service};
use crate::error::{ApiError, ErrorBody};
use crate::events::order_events::{DeliveryAddress, DeliveryContact};

/// Longueur maximale de la raison d'un changement de statut.
pub const MAX_REASON_LENGTH: usize = 500;

/// Nombre maximal de relectures quand la livraison est modifiée en parallèle.
const MAX_CONFLICT_RETRIES: usize = 3;

/// Routes des livraisons, à monter sous `/v1`.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/deliveries/{deliveryId}", get(get_delivery))
        .route("/orders/{orderId}/delivery", get(get_order_delivery))
        .route("/deliveries/{deliveryId}/status", post(change_status))
}

/// Livraison telle que la voient le client (suivi) et le livreur.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryResponse {
    pub id: String,
    pub order_id: String,
    pub order_number: String,
    pub restaurant_id: String,
    pub status: DeliveryStatus,
    /// Créneau choisi par le client ; `null` : dès que possible.
    pub requested_at: Option<DateTime<Utc>>,
    /// Début du créneau retenu : heure de livraison estimée.
    pub scheduled_at: DateTime<Utc>,
    /// Étapes franchies, de la plus ancienne à la plus récente (frise de suivi).
    pub status_history: Vec<StatusHistoryEntry>,
    pub address: DeliveryAddress,
    pub contact: DeliveryContact,
    /// Frais de livraison, en centimes.
    pub delivery_fee_cents: i64,
    pub currency: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Étape du suivi.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct StatusHistoryEntry {
    pub status: DeliveryStatus,
    pub at: DateTime<Utc>,
    /// Raison donnée (échec de livraison).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl From<Delivery> for DeliveryResponse {
    fn from(delivery: Delivery) -> Self {
        Self {
            id: delivery.id,
            order_id: delivery.order_id,
            order_number: delivery.order_number,
            restaurant_id: delivery.restaurant_id,
            status: delivery.status,
            requested_at: delivery.requested_at.map(from_bson),
            scheduled_at: from_bson(delivery.scheduled_at),
            status_history: delivery
                .status_history
                .into_iter()
                .map(|change| StatusHistoryEntry {
                    status: change.status,
                    at: from_bson(change.at),
                    reason: change.reason,
                })
                .collect(),
            address: delivery.address,
            contact: delivery.contact,
            delivery_fee_cents: delivery.delivery_fee_cents,
            currency: delivery.currency,
            created_at: from_bson(delivery.created_at),
            updated_at: from_bson(delivery.updated_at),
        }
    }
}

/// Nouveau statut d'une livraison.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChangeStatusRequest {
    pub status: ManualStatus,
    /// Raison du changement (500 caractères au plus). Obligatoire pour `failed`.
    #[serde(default)]
    pub reason: Option<String>,
}

/// Détail d'une livraison.
#[utoipa::path(
    get,
    path = "/v1/deliveries/{deliveryId}",
    tag = "Livraisons",
    security(("bearer" = [])),
    params(("deliveryId" = String, Path, description = "Identifiant de la livraison")),
    responses(
        (status = 200, description = "Livraison", body = DeliveryResponse),
        (status = 401, description = "Jeton absent ou invalide", body = ErrorBody),
        (status = 404, description = "Livraison introuvable (ou d'un autre client)", body = ErrorBody),
        (status = 503, description = "Base de données indisponible", body = ErrorBody),
    )
)]
pub async fn get_delivery(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    Path(delivery_id): Path<String>,
) -> Result<Json<DeliveryResponse>, ApiError> {
    read(&state, &user, DeliveryKey::Id(&delivery_id)).await
}

/// Livraison d'une commande (suivi client).
#[utoipa::path(
    get,
    path = "/v1/orders/{orderId}/delivery",
    tag = "Livraisons",
    security(("bearer" = [])),
    params(("orderId" = String, Path, description = "Identifiant de la commande")),
    responses(
        (status = 200, description = "Livraison de la commande", body = DeliveryResponse),
        (status = 401, description = "Jeton absent ou invalide", body = ErrorBody),
        (status = 404, description = "Pas de livraison pour cette commande (ou commande d'un autre client)", body = ErrorBody),
        (status = 503, description = "Base de données indisponible", body = ErrorBody),
    )
)]
pub async fn get_order_delivery(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    Path(order_id): Path<String>,
) -> Result<Json<DeliveryResponse>, ApiError> {
    read(&state, &user, DeliveryKey::OrderId(&order_id)).await
}

/// Fait avancer une livraison : en préparation, en cours, livrée ou échec.
#[utoipa::path(
    post,
    path = "/v1/deliveries/{deliveryId}/status",
    tag = "Livraisons",
    security(("bearer" = [])),
    params(("deliveryId" = String, Path, description = "Identifiant de la livraison")),
    request_body = ChangeStatusRequest,
    responses(
        (status = 200, description = "Livraison mise à jour (ou déjà dans ce statut)", body = DeliveryResponse),
        (status = 401, description = "Jeton absent ou invalide", body = ErrorBody),
        (status = 403, description = "Rôle non autorisé (client)", body = ErrorBody),
        (status = 404, description = "Livraison introuvable", body = ErrorBody),
        (status = 409, description = "Transition impossible depuis le statut actuel", body = ErrorBody),
        (status = 422, description = "Statut inconnu, raison manquante pour un échec ou trop longue", body = ErrorBody),
        (status = 503, description = "Base de données indisponible", body = ErrorBody),
    )
)]
pub async fn change_status(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    Path(delivery_id): Path<String>,
    body: Result<Json<ChangeStatusRequest>, JsonRejection>,
) -> Result<Json<DeliveryResponse>, ApiError> {
    if !access::can_change_status(&user) {
        return Err(ApiError::forbidden(
            "Seuls le livreur, le franchisé et l'administrateur peuvent modifier une livraison",
        ));
    }
    let Json(request) = body.map_err(|rejection| {
        ApiError::new(
            rejection.status(),
            format!("Corps de requête invalide : {}", rejection.body_text()),
        )
    })?;
    let reason = validate_reason(request.status, request.reason)?;

    let key = DeliveryKey::Id(&delivery_id);
    for _ in 0..MAX_CONFLICT_RETRIES {
        let delivery = find(&state, key).await?;
        let next = match manual_transition(delivery.status, request.status) {
            Transition::Apply(next) => next,
            Transition::AlreadyDone => return Ok(Json(delivery.into())),
            Transition::NotAllowed { from, to } => {
                return Err(ApiError::conflict(format!(
                    "Transition impossible : {} → {}",
                    from.as_str(),
                    to.as_str()
                )));
            }
            Transition::Ignored => {
                return Err(ApiError::conflict("Changement de statut sans effet"));
            }
        };

        let change = StatusChange::by_user(next, state.clock.now(), &user.id, reason.clone());
        let updated = service::change_status(&state.db, key, delivery.status, &change)
            .await
            .map_err(database_unavailable)?;
        if let Some(updated) = updated {
            tracing::info!(
                delivery_id = %updated.id,
                order_id = %updated.order_id,
                from = delivery.status.as_str(),
                to = next.as_str(),
                by = %user.id,
                "statut de la livraison mis à jour"
            );
            return Ok(Json(updated.into()));
        }
        // Modifiée entre-temps : relire et décider à nouveau.
    }
    Err(ApiError::conflict(
        "Livraison modifiée en parallèle, réessayer",
    ))
}

/// Raison nettoyée ; obligatoire pour un échec, limitée en longueur.
pub fn validate_reason(
    status: ManualStatus,
    reason: Option<String>,
) -> Result<Option<String>, ApiError> {
    let reason = reason
        .map(|reason| reason.trim().to_string())
        .filter(|reason| !reason.is_empty());
    if let Some(reason) = &reason
        && reason.chars().count() > MAX_REASON_LENGTH
    {
        return Err(ApiError::unprocessable(format!(
            "La raison ne doit pas dépasser {MAX_REASON_LENGTH} caractères"
        )));
    }
    if status == ManualStatus::Failed && reason.is_none() {
        return Err(ApiError::unprocessable(
            "Une raison est obligatoire pour signaler un échec de livraison",
        ));
    }
    Ok(reason)
}

async fn read(
    state: &AppState,
    user: &AuthenticatedUser,
    key: DeliveryKey<'_>,
) -> Result<Json<DeliveryResponse>, ApiError> {
    let delivery = find(state, key).await?;
    // 404 plutôt que 403 : ne pas révéler l'existence de la livraison d'un autre client.
    if !access::can_read(user, &delivery) {
        return Err(not_found());
    }
    Ok(Json(delivery.into()))
}

async fn find(state: &AppState, key: DeliveryKey<'_>) -> Result<Delivery, ApiError> {
    repository::find(&state.db, key)
        .await
        .map_err(database_unavailable)?
        .ok_or_else(not_found)
}

fn not_found() -> ApiError {
    ApiError::not_found("Livraison introuvable")
}

fn database_unavailable(err: mongodb::error::Error) -> ApiError {
    tracing::error!(error = %err, "MongoDB indisponible");
    ApiError::service_unavailable("Base de données indisponible, réessayer plus tard")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    #[test]
    fn failure_requires_a_reason() {
        for reason in [None, Some("   ".to_string())] {
            let err = validate_reason(ManualStatus::Failed, reason).unwrap_err();
            assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
        }
        assert_eq!(
            validate_reason(ManualStatus::Failed, Some("  Client absent ".to_string())).unwrap(),
            Some("Client absent".to_string())
        );
    }

    #[test]
    fn reason_is_optional_otherwise() {
        assert_eq!(
            validate_reason(ManualStatus::Delivered, None).unwrap(),
            None
        );
    }

    #[test]
    fn reason_length_is_limited() {
        let long = "é".repeat(MAX_REASON_LENGTH + 1);
        assert!(validate_reason(ManualStatus::Failed, Some(long)).is_err());
        let max = "é".repeat(MAX_REASON_LENGTH);
        assert!(validate_reason(ManualStatus::Failed, Some(max)).is_ok());
    }

    #[test]
    fn response_hides_internal_traceability_fields() {
        let mut delivery = crate::deliveries::model::tests::delivery();
        delivery.status_history.push(StatusChange::by_user(
            DeliveryStatus::Failed,
            Utc::now(),
            "courier-1",
            Some("Client absent".to_string()),
        ));
        let json = serde_json::to_value(DeliveryResponse::from(delivery)).unwrap();
        assert_eq!(json["status"], "pending_payment");
        assert_eq!(json["statusHistory"][1]["reason"], "Client absent");
        assert!(json["statusHistory"][0].get("eventId").is_none());
        assert!(json["statusHistory"][1].get("by").is_none());
        assert!(json["statusHistory"][0].get("reason").is_none());
    }
}
