//! Parcours du livreur (application mobile) : commandes disponibles, réservation d'une
//! livraison par le livreur lui-même, désistement et livraisons en cours.
//!
//! Routes réservées au rôle `Courier`, sous `/v1/deliveries/...` comme les autres routes du
//! livreur (statut, position) : Kong n'a rien à filtrer de plus.
//!
//! Minimisation (ENF-05) : la liste des commandes disponibles ne montre ni l'adresse complète
//! ni le contact du client, seulement de quoi choisir (créneau, restaurant, code postal et
//! ville). Le détail complet n'est lisible qu'une fois la livraison réservée
//! (`GET /v1/deliveries/{id}`).

use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::AppState;
use crate::auth::{AuthenticatedUser, Role};
use crate::deliveries::back_office::DeliveryPage;
use crate::deliveries::logistics::{
    self, ClaimDecision, DEFAULT_PAGE_SIZE, ReleaseDecision, claim_decision, release_decision,
};
use crate::deliveries::model::{Assignment, Delivery, from_bson};
use crate::deliveries::repository::{self, DeliveryKey, Page};
use crate::deliveries::routes::{DeliveryResponse, database_unavailable, find, not_found};
use crate::deliveries::status::DeliveryStatus;
use crate::error::{ApiError, ErrorBody};

/// Nombre maximal de relectures quand la livraison est modifiée en parallèle.
const MAX_CONFLICT_RETRIES: usize = 3;

/// Routes du livreur, à monter sous `/v1`.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/deliveries/available", get(list_available))
        .route("/deliveries/mine", get(list_mine))
        .route(
            "/deliveries/{deliveryId}/claim",
            post(claim_delivery).delete(release_delivery),
        )
}

/// Commande disponible, telle que la voit un livreur avant de la réserver.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AvailableDelivery {
    pub id: String,
    pub order_number: String,
    pub restaurant_id: String,
    /// Toujours `ready` : commande prête au restaurant.
    pub status: DeliveryStatus,
    /// Début du créneau de livraison.
    pub scheduled_at: DateTime<Utc>,
    /// Code postal de livraison (l'adresse complète n'est montrée qu'après réservation).
    pub postal_code: String,
    pub city: String,
    pub country_iso_code: String,
    /// Créneau déjà dépassé.
    pub late: bool,
    /// Retard en minutes entamées ; `null` si la livraison est à l'heure.
    pub delay_minutes: Option<i64>,
}

impl AvailableDelivery {
    fn new(delivery: Delivery, now: DateTime<Utc>) -> Self {
        let delay_minutes = logistics::delay(&delivery, now).map(logistics::delay_minutes);
        Self {
            id: delivery.id,
            order_number: delivery.order_number,
            restaurant_id: delivery.restaurant_id,
            status: delivery.status,
            scheduled_at: from_bson(delivery.scheduled_at),
            postal_code: delivery.address.postal_code,
            city: delivery.address.city,
            country_iso_code: delivery.address.country_iso_code,
            late: delay_minutes.is_some(),
            delay_minutes,
        }
    }
}

/// Page de commandes disponibles, par créneau croissant.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AvailableDeliveryPage {
    pub items: Vec<AvailableDelivery>,
    /// Page courante, à partir de 1.
    pub page: u32,
    /// Taille de page demandée.
    pub limit: u32,
    /// Nombre total de commandes disponibles correspondant aux filtres.
    pub total: u64,
    /// Nombre total de pages (0 si aucune commande).
    pub total_pages: u64,
}

/// Filtre et pagination des commandes disponibles.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub struct AvailableQuery {
    /// Seulement les commandes de ce restaurant (UUID).
    #[param(value_type = Option<String>)]
    pub restaurant_id: Option<Uuid>,
    /// Page, à partir de 1 (défaut : 1).
    #[serde(default = "first_page")]
    pub page: u32,
    /// Taille de page, de 1 à 100 (défaut : 20).
    #[serde(default = "default_limit")]
    pub limit: u32,
}

/// Pagination de « mes livraisons ».
#[derive(Debug, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub struct PageQuery {
    /// Page, à partir de 1 (défaut : 1).
    #[serde(default = "first_page")]
    pub page: u32,
    /// Taille de page, de 1 à 100 (défaut : 20).
    #[serde(default = "default_limit")]
    pub limit: u32,
    /// Inclut les courses déjà livrées par ce livreur.
    #[serde(default)]
    pub include_delivered: bool,
}

fn first_page() -> u32 {
    1
}

fn default_limit() -> u32 {
    DEFAULT_PAGE_SIZE
}

/// Commandes disponibles : prêtes au restaurant et sans livreur.
///
/// Par créneau croissant (les plus urgentes d'abord). À interroger régulièrement : une
/// commande disparaît de la liste dès qu'un livreur la réserve.
#[utoipa::path(
    get,
    path = "/v1/deliveries/available",
    tag = "Livreur",
    security(("bearer" = [])),
    params(AvailableQuery),
    responses(
        (status = 200, description = "Commandes disponibles", body = AvailableDeliveryPage),
        (status = 400, description = "Paramètres invalides", body = ErrorBody),
        (status = 401, description = "Jeton absent ou invalide", body = ErrorBody),
        (status = 403, description = "Réservé aux livreurs", body = ErrorBody),
        (status = 503, description = "Base de données indisponible", body = ErrorBody),
    )
)]
pub async fn list_available(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    query: Result<Query<AvailableQuery>, QueryRejection>,
) -> Result<Json<AvailableDeliveryPage>, ApiError> {
    check_courier(&user)?;
    let Query(query) = query.map_err(invalid_query)?;
    check_pagination(query.page, query.limit)?;

    let restaurant_id = query.restaurant_id.map(|id| id.to_string());
    let page =
        repository::list_available(&state.db, restaurant_id.as_deref(), query.page, query.limit)
            .await
            .map_err(database_unavailable)?;
    let now = state.clock.now();
    let Page { items, total } = page;
    Ok(Json(AvailableDeliveryPage {
        items: items
            .into_iter()
            .map(|delivery| AvailableDelivery::new(delivery, now))
            .collect(),
        page: query.page,
        limit: query.limit,
        total,
        total_pages: total.div_ceil(u64::from(query.limit)),
    }))
}

/// Livraisons du livreur qui ne sont pas terminées : à récupérer ou en cours.
///
/// Permet à l'application de reprendre le parcours (après un redémarrage, par exemple).
/// Détail complet, adresse et contact du client compris.
#[utoipa::path(
    get,
    path = "/v1/deliveries/mine",
    tag = "Livreur",
    security(("bearer" = [])),
    params(PageQuery),
    responses(
        (status = 200, description = "Livraisons en cours du livreur", body = DeliveryPage),
        (status = 400, description = "Paramètres invalides", body = ErrorBody),
        (status = 401, description = "Jeton absent ou invalide", body = ErrorBody),
        (status = 403, description = "Réservé aux livreurs", body = ErrorBody),
        (status = 503, description = "Base de données indisponible", body = ErrorBody),
    )
)]
pub async fn list_mine(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<DeliveryPage>, ApiError> {
    check_courier(&user)?;
    let Query(query) = query.map_err(invalid_query)?;
    check_pagination(query.page, query.limit)?;

    let Page { items, total } = repository::list_for_courier(
        &state.db,
        &user.id,
        query.page,
        query.limit,
        query.include_delivered,
    )
    .await
    .map_err(database_unavailable)?;
    let now = state.clock.now();
    Ok(Json(DeliveryPage {
        items: items
            .into_iter()
            .map(|delivery| DeliveryResponse::new(delivery, now))
            .collect(),
        page: query.page,
        limit: query.limit,
        total,
        total_pages: total.div_ceil(u64::from(query.limit)),
    }))
}

/// Réserve une commande disponible : le livreur en devient le livreur affecté.
///
/// Seule une commande prête et sans livreur se réserve. De deux livreurs qui réservent en
/// même temps, un seul réussit ; l'autre reçoit `409`. Répéter la requête est sans effet.
#[utoipa::path(
    post,
    path = "/v1/deliveries/{deliveryId}/claim",
    tag = "Livreur",
    security(("bearer" = [])),
    params(("deliveryId" = String, Path, description = "Identifiant de la livraison")),
    responses(
        (status = 200, description = "Livraison réservée (ou déjà réservée par ce livreur)", body = DeliveryResponse),
        (status = 401, description = "Jeton absent ou invalide", body = ErrorBody),
        (status = 403, description = "Réservé aux livreurs", body = ErrorBody),
        (status = 404, description = "Livraison introuvable", body = ErrorBody),
        (status = 409, description = "Déjà réservée par un autre livreur, ou commande pas prête", body = ErrorBody),
        (status = 503, description = "Base de données indisponible", body = ErrorBody),
    )
)]
pub async fn claim_delivery(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    Path(delivery_id): Path<String>,
) -> Result<Json<DeliveryResponse>, ApiError> {
    check_courier(&user)?;

    for _ in 0..MAX_CONFLICT_RETRIES {
        let delivery = find(&state, DeliveryKey::Id(&delivery_id)).await?;
        let now = state.clock.now();
        match claim_decision(&delivery, &user.id) {
            ClaimDecision::AlreadyClaimed => {
                return Ok(Json(DeliveryResponse::new(delivery, now)));
            }
            ClaimDecision::TakenByAnother => return Err(taken()),
            ClaimDecision::NotAvailable(status) => {
                return Err(ApiError::conflict(format!(
                    "Livraison non disponible ({}) : seule une commande prête se réserve",
                    status.as_str()
                )));
            }
            ClaimDecision::Claim => {}
        }

        let assignment = Assignment::new(&user.id, now, &user.id);
        let claimed = repository::claim(&state.db, &delivery_id, &assignment, now)
            .await
            .map_err(database_unavailable)?;
        if let Some(claimed) = claimed {
            tracing::info!(
                delivery_id = %claimed.id,
                order_id = %claimed.order_id,
                restaurant_id = %claimed.restaurant_id,
                courier_id = %user.id,
                "livraison réservée par le livreur"
            );
            return Ok(Json(DeliveryResponse::new(claimed, now)));
        }
        // Réservée ou modifiée entre-temps : relire et décider à nouveau.
    }
    Err(ApiError::conflict(
        "Livraison modifiée en parallèle, réessayer",
    ))
}

/// Le livreur se désiste d'une livraison qui lui est affectée : elle redevient disponible.
///
/// Possible tant qu'il n'est pas parti (livraison planifiée, en préparation ou prête).
#[utoipa::path(
    delete,
    path = "/v1/deliveries/{deliveryId}/claim",
    tag = "Livreur",
    security(("bearer" = [])),
    params(("deliveryId" = String, Path, description = "Identifiant de la livraison")),
    responses(
        (status = 204, description = "Désistement enregistré"),
        (status = 401, description = "Jeton absent ou invalide", body = ErrorBody),
        (status = 403, description = "Réservé aux livreurs", body = ErrorBody),
        (status = 404, description = "Livraison introuvable (ou non affectée à ce livreur)", body = ErrorBody),
        (status = 409, description = "Livreur déjà parti, ou livraison terminée", body = ErrorBody),
        (status = 503, description = "Base de données indisponible", body = ErrorBody),
    )
)]
pub async fn release_delivery(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    Path(delivery_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    check_courier(&user)?;

    for _ in 0..MAX_CONFLICT_RETRIES {
        let delivery = find(&state, DeliveryKey::Id(&delivery_id)).await?;
        match release_decision(&delivery, &user.id) {
            // 404 plutôt que 403 : ne pas révéler une livraison d'un autre livreur.
            ReleaseDecision::NotAssignedToCourier => return Err(not_found()),
            ReleaseDecision::TooLate(status) => {
                return Err(ApiError::conflict(format!(
                    "Désistement impossible pour une livraison au statut {} : livreur déjà parti",
                    status.as_str()
                )));
            }
            ReleaseDecision::Release => {}
        }

        let released = repository::release(&state.db, &delivery_id, &user.id, state.clock.now())
            .await
            .map_err(database_unavailable)?;
        if let Some(released) = released {
            tracing::info!(
                delivery_id = %released.id,
                order_id = %released.order_id,
                courier_id = %user.id,
                "livreur désisté de la livraison"
            );
            return Ok(StatusCode::NO_CONTENT);
        }
        // Partie ou réaffectée entre-temps : relire et décider à nouveau.
    }
    Err(ApiError::conflict(
        "Livraison modifiée en parallèle, réessayer",
    ))
}

fn check_courier(user: &AuthenticatedUser) -> Result<(), ApiError> {
    if user.role == Role::Courier {
        Ok(())
    } else {
        Err(ApiError::forbidden("Réservé aux livreurs"))
    }
}

fn check_pagination(page: u32, limit: u32) -> Result<(), ApiError> {
    logistics::check_pagination(page, limit)
        .map_err(|err| ApiError::bad_request(format!("Paramètres invalides : {err}")))
}

fn invalid_query(rejection: QueryRejection) -> ApiError {
    ApiError::bad_request(format!("Paramètres invalides : {}", rejection.body_text()))
}

fn taken() -> ApiError {
    ApiError::conflict("Livraison déjà réservée par un autre livreur")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deliveries::model::tests::delivery;

    #[test]
    fn available_delivery_hides_address_and_contact() {
        let mut delivery = delivery();
        delivery.status = DeliveryStatus::Ready;
        let now = DateTime::parse_from_rfc3339("2026-11-18T11:05:00Z")
            .unwrap()
            .to_utc();
        let json = serde_json::to_value(AvailableDelivery::new(delivery, now)).unwrap();
        assert_eq!(json["status"], "ready");
        assert_eq!(json["postalCode"], "31000");
        assert_eq!(json["city"], "Toulouse");
        assert_eq!(json["scheduledAt"], "2026-11-18T11:00:00Z");
        assert_eq!(json["late"], false);
        for hidden in ["address", "contact", "line1", "customerId", "orderId"] {
            assert!(json.get(hidden).is_none(), "{hidden}");
        }
        assert!(!json.to_string().contains("rue de la Paix"));
        assert!(!json.to_string().contains("+336"));
    }
}
