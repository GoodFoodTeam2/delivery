//! Routes du suivi sur carte (SCRUM-135). Toutes demandent un jeton (`auth`).

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;

use crate::AppState;
use crate::auth::{AuthenticatedUser, Role};
use crate::deliveries;
use crate::deliveries::model::{Delivery, from_bson};
use crate::deliveries::repository::DeliveryKey;
use crate::deliveries::routes::{database_unavailable, find, not_found};
use crate::deliveries::status::DeliveryStatus;
use crate::error::{ApiError, ErrorBody};
use crate::events::order_events::DeliveryAddress;
use crate::tracking::model::{CourierPosition, Position};
use crate::tracking::repository::{self, SaveOutcome};
use crate::tracking::{access, rules};

/// Routes du suivi, à monter sous `/v1`.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/deliveries/{deliveryId}/position", post(report_position))
        .route("/deliveries/{deliveryId}/tracking", get(get_tracking))
}

/// Suivi de la livraison sur la carte, tel que le voit le client.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TrackingResponse {
    pub delivery_id: String,
    pub order_id: String,
    pub status: DeliveryStatus,
    /// Suivi ouvert (livraison en cours). Faux : le client peut cesser d'interroger la route.
    pub tracking_open: bool,
    /// Dernière position du livreur ; `null` si le suivi est fermé ou si le livreur n'a encore
    /// rien envoyé.
    pub courier_position: Option<TrackedPosition>,
    /// Adresse de livraison, à placer sur la carte.
    pub address: DeliveryAddress,
}

/// Position du livreur affichée au client.
#[derive(Debug, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TrackedPosition {
    pub latitude: f64,
    pub longitude: f64,
    /// Heure de la mesure : permet au front de signaler une position qui n'est plus à jour.
    pub recorded_at: DateTime<Utc>,
}

impl TrackingResponse {
    /// Suivi d'une livraison. La position n'est donnée que si le suivi est ouvert : une
    /// position restée en base après la fin de la livraison n'est jamais montrée.
    pub fn new(delivery: Delivery, position: Option<CourierPosition>) -> Self {
        let tracking_open = rules::is_tracking_open(delivery.status);
        let courier_position = position
            .filter(|_| tracking_open)
            .map(|position| TrackedPosition {
                latitude: position.latitude,
                longitude: position.longitude,
                recorded_at: from_bson(position.recorded_at),
            });
        Self {
            delivery_id: delivery.id,
            order_id: delivery.order_id,
            status: delivery.status,
            tracking_open,
            courier_position,
            address: delivery.address,
        }
    }
}

/// Suit la livraison sur la carte (client) : position du livreur et adresse de livraison.
///
/// À interroger régulièrement (quelques secondes) tant que `trackingOpen` est vrai. Réservé au
/// client de la commande.
#[utoipa::path(
    get,
    path = "/v1/deliveries/{deliveryId}/tracking",
    tag = "Suivi sur carte",
    security(("bearer" = [])),
    params(("deliveryId" = String, Path, description = "Identifiant de la livraison")),
    responses(
        (status = 200, description = "Suivi de la livraison", body = TrackingResponse),
        (status = 401, description = "Jeton absent ou invalide", body = ErrorBody),
        (status = 403, description = "Réservé au client de la commande", body = ErrorBody),
        (status = 404, description = "Livraison introuvable (ou d'un autre client)", body = ErrorBody),
        (status = 503, description = "Base de données indisponible", body = ErrorBody),
    )
)]
pub async fn get_tracking(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    Path(delivery_id): Path<String>,
) -> Result<Json<TrackingResponse>, ApiError> {
    if user.role != Role::Client {
        return Err(ApiError::forbidden(
            "Le suivi sur carte est réservé au client de la commande",
        ));
    }
    let delivery = find(&state, DeliveryKey::Id(&delivery_id)).await?;
    // 404 plutôt que 403 : ne pas révéler l'existence de la livraison d'un autre client.
    if !access::can_track(&user, &delivery) {
        return Err(not_found());
    }
    // Pas de lecture de la position quand le suivi est fermé.
    let position = if rules::is_tracking_open(delivery.status) {
        repository::find(&state.db, &delivery.id)
            .await
            .map_err(database_unavailable)?
    } else {
        None
    };
    Ok(Json(TrackingResponse::new(delivery, position)))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deliveries::model::tests::delivery;
    use crate::deliveries::model::to_bson;

    fn utc(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value).unwrap().to_utc()
    }

    fn stored_position(delivery_id: &str) -> CourierPosition {
        CourierPosition {
            delivery_id: delivery_id.to_string(),
            courier_id: "courier-1".to_string(),
            latitude: 43.6045,
            longitude: 1.444,
            recorded_at: to_bson(utc("2026-11-18T11:20:00Z")),
            updated_at: to_bson(utc("2026-11-18T11:20:01Z")),
        }
    }

    #[test]
    fn shows_the_position_during_the_delivery() {
        let mut delivery = delivery();
        delivery.status = DeliveryStatus::InDelivery;
        let position = stored_position(&delivery.id);

        let response = TrackingResponse::new(delivery, Some(position));

        assert!(response.tracking_open);
        assert_eq!(
            response.courier_position,
            Some(TrackedPosition {
                latitude: 43.6045,
                longitude: 1.444,
                recorded_at: utc("2026-11-18T11:20:00Z"),
            })
        );
    }

    #[test]
    fn no_position_yet_during_the_delivery() {
        let mut delivery = delivery();
        delivery.status = DeliveryStatus::InDelivery;

        let response = TrackingResponse::new(delivery, None);

        assert!(response.tracking_open);
        assert_eq!(response.courier_position, None);
    }

    #[test]
    fn hides_a_leftover_position_once_the_delivery_is_over() {
        for status in [
            DeliveryStatus::Preparing,
            DeliveryStatus::Delivered,
            DeliveryStatus::Failed,
        ] {
            let mut delivery = delivery();
            delivery.status = status;
            let position = stored_position(&delivery.id);

            let response = TrackingResponse::new(delivery, Some(position));

            assert!(!response.tracking_open, "{status:?}");
            assert_eq!(response.courier_position, None, "{status:?}");
            assert_eq!(response.status, status);
        }
    }

    #[test]
    fn response_uses_camel_case() {
        let mut delivery = delivery();
        delivery.status = DeliveryStatus::InDelivery;
        let position = stored_position(&delivery.id);

        let json = serde_json::to_value(TrackingResponse::new(delivery, Some(position))).unwrap();

        assert_eq!(json["trackingOpen"], true);
        assert_eq!(json["status"], "in_delivery");
        assert_eq!(
            json["courierPosition"]["recordedAt"],
            "2026-11-18T11:20:00Z"
        );
        assert_eq!(json["address"]["city"], "Toulouse");
        // Le livreur n'est pas exposé dans le suivi.
        assert!(json["courierPosition"].get("courierId").is_none());
    }
}
