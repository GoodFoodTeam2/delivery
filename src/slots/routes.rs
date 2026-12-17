//! Route des créneaux de livraison proposés au client lors de la commande.

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::{Json, Router, routing::get};
use chrono::{DateTime, FixedOffset, NaiveDate};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::AppState;
use crate::catalogue::CatalogueError;
use crate::error::{ApiError, ErrorBody};
use crate::request_log::request_id;
use crate::slots::rules;

/// Routes des créneaux, à monter sous `/v1`.
pub fn router() -> Router<AppState> {
    Router::new().route(
        "/restaurants/{restaurantId}/delivery-slots",
        get(delivery_slots),
    )
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DeliverySlotsQuery {
    /// Jour souhaité (`AAAA-MM-JJ`), dans le fuseau du restaurant. Par défaut : aujourd'hui.
    pub date: Option<NaiveDate>,
}

/// Créneaux de livraison d'un restaurant pour un jour donné.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeliverySlotsResponse {
    pub restaurant_id: String,
    pub date: NaiveDate,
    /// Fuseau IANA du restaurant, dans lequel les heures sont affichées.
    pub timezone: String,
    /// Créneaux encore disponibles, triés. Vide : restaurant fermé ou plus de créneau ce jour-là.
    pub slots: Vec<DeliverySlot>,
}

/// Créneau de 15 minutes. `startsAt` est la valeur à transmettre à la commande.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeliverySlot {
    pub starts_at: DateTime<FixedOffset>,
    pub ends_at: DateTime<FixedOffset>,
}

/// Créneaux de livraison disponibles pour un restaurant.
#[utoipa::path(
    get,
    path = "/v1/restaurants/{restaurantId}/delivery-slots",
    tag = "Créneaux de livraison",
    params(
        ("restaurantId" = String, Path, description = "Identifiant (UUID) ou slug du restaurant dans le Catalogue"),
        DeliverySlotsQuery,
    ),
    responses(
        (status = 200, description = "Créneaux disponibles (toutes les 15 min, jusqu'à 7 jours à l'avance)", body = DeliverySlotsResponse),
        (status = 400, description = "Date mal formée"),
        (status = 404, description = "Restaurant inconnu ou inactif", body = ErrorBody),
        (status = 422, description = "Date passée ou au-delà de 7 jours", body = ErrorBody),
        (status = 503, description = "Catalogue indisponible", body = ErrorBody),
    )
)]
pub async fn delivery_slots(
    State(state): State<AppState>,
    Path(restaurant_id): Path<String>,
    Query(query): Query<DeliverySlotsQuery>,
    headers: HeaderMap,
) -> Result<Json<DeliverySlotsResponse>, ApiError> {
    let restaurant = state
        .catalogue
        .get_restaurant(&restaurant_id, request_id(&headers))
        .await
        .map_err(|err| {
            tracing::error!(error = %err, "lecture du restaurant dans le Catalogue impossible");
            match err {
                CatalogueError::Unavailable(_) | CatalogueError::InvalidResponse(_) => {
                    ApiError::service_unavailable("Catalogue indisponible, réessayer plus tard")
                }
            }
        })?
        .ok_or_else(|| ApiError::not_found("Restaurant introuvable"))?;

    let schedule = restaurant.schedule();
    let now = state.clock.now();
    let date = query.date.unwrap_or_else(|| rules::today(&schedule, now));
    if !rules::is_within_horizon(&schedule, date, now) {
        return Err(ApiError::unprocessable(
            "La date doit être comprise entre aujourd'hui et les 6 jours suivants",
        ));
    }

    let slots = rules::available_slots(&schedule, date, now)
        .into_iter()
        .map(|starts_at| {
            let local = starts_at.with_timezone(&schedule.timezone).fixed_offset();
            DeliverySlot {
                starts_at: local,
                ends_at: local + rules::slot_duration(),
            }
        })
        .collect();

    Ok(Json(DeliverySlotsResponse {
        restaurant_id: restaurant.id,
        date,
        timezone: schedule.timezone.name().to_string(),
        slots,
    }))
}
