//! Une ligne de log par requête, avec l'identifiant de requête de Kong (traçabilité, ENF-11).
//!
//! Kong ajoute `X-Kong-Request-Id` à chaque requête, l'écrit dans son propre journal et le
//! renvoie au client : le même identifiant dans nos logs permet de suivre une requête de bout
//! en bout (fiche d'intégration de l'API Gateway).

use axum::body::Body;
use axum::http::{HeaderMap, Request};
use tracing::Span;

/// En-tête ajouté par Kong.
pub const REQUEST_ID_HEADER: &str = "x-kong-request-id";
/// Longueur maximale gardée : Kong envoie 32 caractères hexadécimaux. Une valeur plus longue
/// (requête qui ne vient pas de Kong) n'est pas écrite dans les logs.
pub const MAX_REQUEST_ID_LENGTH: usize = 64;

/// Identifiant de requête de Kong, s'il est présent et lisible : caractères ASCII visibles
/// seulement (pas de retour à la ligne ni de caractère de contrôle dans les logs).
pub fn request_id(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(REQUEST_ID_HEADER)?.to_str().ok()?;
    let valid = !value.is_empty()
        && value.len() <= MAX_REQUEST_ID_LENGTH
        && value.bytes().all(|byte| byte.is_ascii_graphic());
    valid.then_some(value)
}

/// Span de la requête : méthode, chemin, version HTTP et `request_id` (vide hors de Kong).
pub fn make_span(request: &Request<Body>) -> Span {
    let span = tracing::info_span!(
        "request",
        method = %request.method(),
        uri = %request.uri(),
        version = ?request.version(),
        request_id = tracing::field::Empty,
    );
    if let Some(request_id) = request_id(request.headers()) {
        span.record("request_id", request_id);
    }
    span
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(REQUEST_ID_HEADER, HeaderValue::from_str(value).unwrap());
        headers
    }

    #[test]
    fn reads_the_kong_request_id() {
        let id = "3c6c2a1e9f0b4d6a8e7f5c4b3a2d1e0f";
        assert_eq!(request_id(&headers(id)), Some(id));
    }

    #[test]
    fn no_request_id_outside_kong() {
        assert_eq!(request_id(&HeaderMap::new()), None);
        assert_eq!(request_id(&headers("")), None);
    }

    #[test]
    fn ignores_unexpected_values() {
        // Trop long, espaces, caractère non ASCII.
        let too_long = "a".repeat(MAX_REQUEST_ID_LENGTH + 1);
        for value in [too_long.as_str(), "id avec espaces", "\t"] {
            assert_eq!(request_id(&headers(value)), None, "{value:?}");
        }
        let mut non_ascii = HeaderMap::new();
        non_ascii.insert(
            REQUEST_ID_HEADER,
            HeaderValue::from_bytes("identifiant-é".as_bytes()).unwrap(),
        );
        assert_eq!(request_id(&non_ascii), None);
    }

    #[test]
    fn accepts_the_maximum_length() {
        let longest = "a".repeat(MAX_REQUEST_ID_LENGTH);
        assert_eq!(request_id(&headers(&longest)), Some(longest.as_str()));
    }
}
