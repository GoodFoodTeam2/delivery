//! Documentation OpenAPI de l'API, servie par Swagger UI.
//!
//! Toute nouvelle route doit être ajoutée dans `paths(...)` pour apparaître dans `/docs`.

use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};
use utoipa_swagger_ui::SwaggerUi;

use crate::{deliveries, health, slots, tracking};

/// Chemin de l'interface Swagger UI.
pub const DOCS_PATH: &str = "/docs";
/// Chemin de la spécification OpenAPI brute (JSON).
pub const SPEC_PATH: &str = "/docs-json";

#[derive(OpenApi)]
#[openapi(
    info(
        title = "GoodFood — Microservice Livraison",
        description = "Prise en charge des commandes par les livreurs, suivi de livraison pour \
                       les clients et logistique côté franchisé."
    ),
    paths(
        health::health,
        slots::routes::delivery_slots,
        deliveries::routes::get_delivery,
        deliveries::routes::get_order_delivery,
        deliveries::routes::change_status,
        deliveries::back_office::list_restaurant_deliveries,
        deliveries::back_office::assign_courier,
        deliveries::back_office::unassign_courier,
        deliveries::courier::list_available,
        deliveries::courier::list_mine,
        deliveries::courier::claim_delivery,
        deliveries::courier::release_delivery,
        tracking::routes::report_position,
        tracking::routes::get_tracking,
    ),
    modifiers(&BearerAuth)
)]
pub struct ApiDoc;

/// Schéma de sécurité `bearer` (JWT) des routes authentifiées.
struct BearerAuth;

impl Modify for BearerAuth {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "bearer",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("JWT")
                    .build(),
            ),
        );
    }
}

/// Swagger UI sur `/docs` et spécification OpenAPI sur `/docs-json`.
pub fn swagger_ui() -> SwaggerUi {
    SwaggerUi::new(DOCS_PATH).url(SPEC_PATH, ApiDoc::openapi())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_health_route() {
        let spec = ApiDoc::openapi();
        assert!(spec.paths.paths.contains_key("/v1/health"));
    }

    #[test]
    fn documents_delivery_routes_with_bearer_security() {
        let spec = ApiDoc::openapi();
        for path in [
            "/v1/deliveries/{deliveryId}",
            "/v1/orders/{orderId}/delivery",
            "/v1/deliveries/{deliveryId}/status",
            "/v1/back-office/restaurants/{restaurantId}/deliveries",
            "/v1/back-office/restaurants/{restaurantId}/deliveries/{deliveryId}/courier",
            "/v1/deliveries/{deliveryId}/position",
            "/v1/deliveries/{deliveryId}/tracking",
            "/v1/deliveries/available",
            "/v1/deliveries/mine",
            "/v1/deliveries/{deliveryId}/claim",
        ] {
            assert!(spec.paths.paths.contains_key(path), "{path}");
        }
        let components = spec.components.unwrap();
        assert!(components.security_schemes.contains_key("bearer"));
    }

    #[test]
    fn uses_crate_version() {
        let spec = ApiDoc::openapi();
        assert_eq!(spec.info.version, env!("CARGO_PKG_VERSION"));
    }
}
