//! Documentation OpenAPI de l'API, servie par Swagger UI.
//!
//! Toute nouvelle route doit être ajoutée dans `paths(...)` pour apparaître dans `/docs`.

use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;

use crate::{health, slots};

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
    paths(health::health, slots::routes::delivery_slots)
)]
pub struct ApiDoc;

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
    fn uses_crate_version() {
        let spec = ApiDoc::openapi();
        assert_eq!(spec.info.version, env!("CARGO_PKG_VERSION"));
    }
}
