//! Routes du back-office : logistique des livraisons d'un restaurant par son franchisé
//! (SCRUM-105). Réservées au franchisé du restaurant et à l'administrateur.
//!
//! Sous `/v1/back-office/...` : Kong s'appuie sur ce préfixe pour réserver ces routes aux
//! franchisés et administrateurs (fiche d'intégration Kong, règle 3). Le service vérifie
//! quand même le jeton et le restaurant.

use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Json, Router};
use axum_extra::extract::Query;
use axum_extra::extract::QueryRejection;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::AppState;
use crate::auth::AuthenticatedUser;
use crate::deliveries::access;
use crate::deliveries::logistics::{self, DEFAULT_PAGE_SIZE, ListFilter};
use crate::deliveries::model::{Assignment, Delivery};
use crate::deliveries::repository::{self, DeliveryKey};
use crate::deliveries::routes::{DeliveryResponse, database_unavailable, find, not_found};
use crate::deliveries::status::DeliveryStatus;
use crate::error::{ApiError, ErrorBody};

/// Routes du back-office, à monter sous `/v1`.
pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/back-office/restaurants/{restaurantId}/deliveries",
            get(list_restaurant_deliveries),
        )
        .route(
            "/back-office/restaurants/{restaurantId}/deliveries/{deliveryId}/courier",
            axum::routing::put(assign_courier).delete(unassign_courier),
        )
}

/// Filtres et pagination de la liste des livraisons d'un restaurant.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub struct ListDeliveriesQuery {
    /// Statut recherché, répétable : `?status=scheduled&status=preparing`.
    #[serde(default)]
    #[param(inline)]
    pub status: Vec<DeliveryStatus>,
    /// Créneaux qui commencent à partir de cette heure (ISO 8601, incluse).
    pub from: Option<DateTime<Utc>>,
    /// Créneaux qui commencent avant cette heure (ISO 8601, exclue).
    pub to: Option<DateTime<Utc>>,
    /// `false` : livraisons à affecter ; `true` : livraisons déjà affectées.
    pub assigned: Option<bool>,
    /// `true` : seulement les livraisons pas encore livrées dont le créneau est dépassé.
    #[serde(default)]
    pub late: bool,
    /// Page, à partir de 1 (défaut : 1).
    #[serde(default = "first_page")]
    pub page: u32,
    /// Taille de page, de 1 à 100 (défaut : 20).
    #[serde(default = "default_limit")]
    pub limit: u32,
}

fn first_page() -> u32 {
    1
}

fn default_limit() -> u32 {
    DEFAULT_PAGE_SIZE
}

impl From<ListDeliveriesQuery> for ListFilter {
    fn from(query: ListDeliveriesQuery) -> Self {
        Self {
            statuses: query.status,
            from: query.from,
            to: query.to,
            assigned: query.assigned,
            late: query.late,
            page: query.page,
            limit: query.limit,
        }
    }
}

/// Page de livraisons, par créneau croissant (même format que les listes de la Commande).
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryPage {
    pub items: Vec<DeliveryResponse>,
    /// Page courante, à partir de 1.
    pub page: u32,
    /// Taille de page demandée.
    pub limit: u32,
    /// Nombre total de livraisons correspondant aux filtres.
    pub total: u64,
    /// Nombre total de pages (0 si aucune livraison).
    pub total_pages: u64,
}

/// Livreur à affecter.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssignCourierRequest {
    /// Identifiant (UUID) du livreur dans le service Auth.
    #[schema(value_type = String, example = "0194f3b0-4444-7000-8000-000000000001")]
    pub courier_id: Uuid,
}

/// Livraisons d'un restaurant, par créneau et par statut.
///
/// Filtres combinables : `?status=failed` pour les échecs, `?late=true` pour les retards,
/// `?assigned=false` pour les livraisons à affecter, `from` / `to` pour une période de
/// créneaux (ex. le service du midi).
#[utoipa::path(
    get,
    path = "/v1/back-office/restaurants/{restaurantId}/deliveries",
    tag = "Back-office — Logistique",
    security(("bearer" = [])),
    params(
        ("restaurantId" = String, Path, description = "Identifiant (UUID) du restaurant"),
        ListDeliveriesQuery,
    ),
    responses(
        (status = 200, description = "Livraisons du restaurant", body = DeliveryPage),
        (status = 400, description = "Paramètres invalides", body = ErrorBody),
        (status = 401, description = "Jeton absent ou invalide", body = ErrorBody),
        (status = 403, description = "Rôle non autorisé, ou restaurant dont le franchisé n'a pas la charge", body = ErrorBody),
        (status = 503, description = "Base de données indisponible", body = ErrorBody),
    )
)]
pub async fn list_restaurant_deliveries(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    path: Result<Path<Uuid>, PathRejection>,
    query: Result<Query<ListDeliveriesQuery>, QueryRejection>,
) -> Result<Json<DeliveryPage>, ApiError> {
    let restaurant_id = restaurant_id(path)?;
    check_restaurant(&user, &restaurant_id)?;
    let Query(query) = query.map_err(|rejection| {
        ApiError::bad_request(format!("Paramètres invalides : {}", rejection.body_text()))
    })?;
    let filter = ListFilter::from(query)
        .validate()
        .map_err(|err| ApiError::bad_request(format!("Paramètres invalides : {err}")))?;

    let now = state.clock.now();
    let page = repository::list_for_restaurant(&state.db, &restaurant_id, &filter, now)
        .await
        .map_err(database_unavailable)?;
    Ok(Json(DeliveryPage {
        items: page
            .items
            .into_iter()
            .map(|delivery| DeliveryResponse::new(delivery, now))
            .collect(),
        page: filter.page,
        limit: filter.limit,
        total: page.total,
        total_pages: page.total.div_ceil(u64::from(filter.limit)),
    }))
}

/// Affecte un livreur à une livraison du restaurant (ou le remplace).
///
/// Possible tant que le livreur n'est pas parti : livraison planifiée, en préparation ou prête.
#[utoipa::path(
    put,
    path = "/v1/back-office/restaurants/{restaurantId}/deliveries/{deliveryId}/courier",
    tag = "Back-office — Logistique",
    security(("bearer" = [])),
    params(
        ("restaurantId" = String, Path, description = "Identifiant (UUID) du restaurant"),
        ("deliveryId" = String, Path, description = "Identifiant de la livraison"),
    ),
    request_body = AssignCourierRequest,
    responses(
        (status = 200, description = "Livreur affecté (ou déjà affecté)", body = DeliveryResponse),
        (status = 400, description = "Identifiant de restaurant invalide", body = ErrorBody),
        (status = 401, description = "Jeton absent ou invalide", body = ErrorBody),
        (status = 403, description = "Rôle non autorisé, ou restaurant dont le franchisé n'a pas la charge", body = ErrorBody),
        (status = 404, description = "Livraison introuvable dans ce restaurant", body = ErrorBody),
        (status = 409, description = "Livraison pas encore payée, déjà partie ou terminée", body = ErrorBody),
        (status = 422, description = "Identifiant de livreur absent ou invalide", body = ErrorBody),
        (status = 503, description = "Base de données indisponible", body = ErrorBody),
    )
)]
pub async fn assign_courier(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    path: Result<Path<(Uuid, String)>, PathRejection>,
    body: Result<Json<AssignCourierRequest>, JsonRejection>,
) -> Result<Json<DeliveryResponse>, ApiError> {
    let (restaurant_id, delivery_id) = restaurant_and_delivery(path)?;
    check_restaurant(&user, &restaurant_id)?;
    let Json(request) = body.map_err(|rejection| {
        ApiError::new(
            rejection.status(),
            format!("Corps de requête invalide : {}", rejection.body_text()),
        )
    })?;
    let courier_id = request.courier_id.to_string();

    let now = state.clock.now();
    let delivery = find_in_restaurant(&state, &delivery_id, &restaurant_id).await?;
    if delivery.courier_id() == Some(courier_id.as_str()) {
        return Ok(Json(DeliveryResponse::new(delivery, now)));
    }
    check_assignable(&delivery)?;

    let assignment = Assignment::new(&courier_id, now, &user.id);
    let updated = repository::set_assignment(
        &state.db,
        &delivery_id,
        &restaurant_id,
        Some(&assignment),
        now,
    )
    .await
    .map_err(database_unavailable)?
    .ok_or_else(changed_meanwhile)?;
    tracing::info!(
        delivery_id = %updated.id,
        restaurant_id = %updated.restaurant_id,
        courier_id = %courier_id,
        previous_courier_id = delivery.courier_id(),
        by = %user.id,
        "livreur affecté à la livraison"
    );
    Ok(Json(DeliveryResponse::new(updated, now)))
}

/// Retire le livreur affecté à une livraison du restaurant : elle redevient à affecter.
#[utoipa::path(
    delete,
    path = "/v1/back-office/restaurants/{restaurantId}/deliveries/{deliveryId}/courier",
    tag = "Back-office — Logistique",
    security(("bearer" = [])),
    params(
        ("restaurantId" = String, Path, description = "Identifiant (UUID) du restaurant"),
        ("deliveryId" = String, Path, description = "Identifiant de la livraison"),
    ),
    responses(
        (status = 200, description = "Livreur retiré (ou aucun livreur affecté)", body = DeliveryResponse),
        (status = 400, description = "Identifiant de restaurant invalide", body = ErrorBody),
        (status = 401, description = "Jeton absent ou invalide", body = ErrorBody),
        (status = 403, description = "Rôle non autorisé, ou restaurant dont le franchisé n'a pas la charge", body = ErrorBody),
        (status = 404, description = "Livraison introuvable dans ce restaurant", body = ErrorBody),
        (status = 409, description = "Livraison déjà partie ou terminée", body = ErrorBody),
        (status = 503, description = "Base de données indisponible", body = ErrorBody),
    )
)]
pub async fn unassign_courier(
    State(state): State<AppState>,
    user: AuthenticatedUser,
    path: Result<Path<(Uuid, String)>, PathRejection>,
) -> Result<Json<DeliveryResponse>, ApiError> {
    let (restaurant_id, delivery_id) = restaurant_and_delivery(path)?;
    check_restaurant(&user, &restaurant_id)?;

    let now = state.clock.now();
    let delivery = find_in_restaurant(&state, &delivery_id, &restaurant_id).await?;
    let Some(previous_courier_id) = delivery.courier_id().map(str::to_string) else {
        return Ok(Json(DeliveryResponse::new(delivery, now)));
    };
    check_assignable(&delivery)?;

    let updated = repository::set_assignment(&state.db, &delivery_id, &restaurant_id, None, now)
        .await
        .map_err(database_unavailable)?
        .ok_or_else(changed_meanwhile)?;
    tracing::info!(
        delivery_id = %updated.id,
        restaurant_id = %updated.restaurant_id,
        previous_courier_id = %previous_courier_id,
        by = %user.id,
        "livreur retiré de la livraison"
    );
    Ok(Json(DeliveryResponse::new(updated, now)))
}

/// Identifiant du restaurant de l'URL, qui doit être un UUID.
fn restaurant_id(path: Result<Path<Uuid>, PathRejection>) -> Result<String, ApiError> {
    let Path(restaurant_id) = path.map_err(|_| invalid_restaurant_id())?;
    Ok(restaurant_id.to_string())
}

fn restaurant_and_delivery(
    path: Result<Path<(Uuid, String)>, PathRejection>,
) -> Result<(String, String), ApiError> {
    let Path((restaurant_id, delivery_id)) = path.map_err(|_| invalid_restaurant_id())?;
    Ok((restaurant_id.to_string(), delivery_id))
}

fn invalid_restaurant_id() -> ApiError {
    ApiError::bad_request("Identifiant de restaurant invalide : UUID attendu")
}

/// Le franchisé n'accède qu'à son restaurant (`403`, comme la Commande) ; client et livreur
/// n'ont pas accès au back-office.
fn check_restaurant(user: &AuthenticatedUser, restaurant_id: &str) -> Result<(), ApiError> {
    if access::manages_restaurant(user, restaurant_id) {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "Réservé au franchisé du restaurant et à l'administrateur",
        ))
    }
}

/// Livraison du restaurant ; une livraison d'un autre restaurant est introuvable.
async fn find_in_restaurant(
    state: &AppState,
    delivery_id: &str,
    restaurant_id: &str,
) -> Result<Delivery, ApiError> {
    let delivery = find(state, DeliveryKey::Id(delivery_id)).await?;
    if delivery.restaurant_id != restaurant_id {
        return Err(not_found());
    }
    Ok(delivery)
}

fn check_assignable(delivery: &Delivery) -> Result<(), ApiError> {
    if logistics::is_assignable(delivery.status) {
        Ok(())
    } else {
        Err(ApiError::conflict(format!(
            "Affectation impossible pour une livraison au statut {} : seulement planifiée, en préparation ou prête",
            delivery.status.as_str()
        )))
    }
}

/// Statut changé entre la lecture et l'écriture (départ, annulation…).
fn changed_meanwhile() -> ApiError {
    ApiError::conflict("Livraison modifiée en parallèle, réessayer")
}
