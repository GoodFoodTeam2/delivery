//! Authentification des requêtes par JWT.
//!
//! **Provisoire**, alignée sur la Commande (`order/src/auth`) en attendant la méthode retenue
//! par le microservice Auth : jeton `Authorization: Bearer <JWT>` signé en RS256, vérifié avec
//! la clé publique `AUTH_JWT_PUBLIC_KEY`. Le jeton porte l'identifiant de l'utilisateur (`sub`,
//! UUID), son rôle (`role`) et, pour un franchisé, son restaurant (`restaurant_id`, UUID : nom
//! du claim publié par le service Auth, SCRUM-93). Sans clé configurée, toutes les routes
//! authentifiées répondent 401.

use std::collections::HashSet;
use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use uuid::Uuid;

use crate::AppState;
use crate::error::ApiError;

/// Rôles reconnus. **Provisoire** : noms supposés, à aligner avec le microservice Auth
/// (`courier` n'existe pas encore côté Auth).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Client,
    Franchisee,
    Admin,
    Courier,
}

/// Utilisateur à l'origine de la requête, extrait du jeton.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedUser {
    /// Identifiant (UUID) de l'utilisateur dans le service Auth.
    pub id: String,
    pub role: Role,
    /// Restaurant dont le franchisé a la charge (claim `restaurant_id`). Toujours renseigné
    /// pour un franchisé, `None` pour les autres rôles.
    pub restaurant_id: Option<String>,
}

/// Jeton refusé. Le détail est journalisé mais jamais renvoyé au client.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum AuthError {
    #[error("aucune clé publique configurée (AUTH_JWT_PUBLIC_KEY)")]
    NotConfigured,
    #[error("jeton invalide : {0}")]
    InvalidToken(String),
    #[error("contenu du jeton invalide : {0}")]
    InvalidClaims(&'static str),
}

/// Clé publique invalide au démarrage.
#[derive(Debug, thiserror::Error)]
#[error("AUTH_JWT_PUBLIC_KEY invalide : clé publique RSA au format PEM attendue ({0})")]
pub struct AuthConfigError(String);

#[derive(Debug, Deserialize)]
struct Claims {
    sub: String,
    role: String,
    #[serde(default)]
    restaurant_id: Option<String>,
}

/// Vérifie les jetons. Partagé par toutes les routes (`AppState`).
#[derive(Clone)]
pub struct AuthVerifier {
    key: Option<Arc<DecodingKey>>,
    validation: Validation,
}

impl std::fmt::Debug for AuthVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthVerifier")
            .field("configured", &self.key.is_some())
            .finish()
    }
}

impl AuthVerifier {
    /// Vérificateur avec la clé publique PEM donnée ; `None` : tout jeton est refusé.
    pub fn new(public_key_pem: Option<&str>) -> Result<Self, AuthConfigError> {
        let key = match public_key_pem {
            None => None,
            Some(pem) => Some(Arc::new(
                DecodingKey::from_rsa_pem(pem.as_bytes())
                    .map_err(|err| AuthConfigError(err.to_string()))?,
            )),
        };
        let mut validation = Validation::new(Algorithm::RS256);
        // Comme la Commande : `exp` vérifié s'il est présent, mais pas obligatoire.
        validation.required_spec_claims = HashSet::new();
        Ok(Self { key, validation })
    }

    pub fn is_configured(&self) -> bool {
        self.key.is_some()
    }

    pub fn verify(&self, token: &str) -> Result<AuthenticatedUser, AuthError> {
        let key = self.key.as_ref().ok_or(AuthError::NotConfigured)?;
        let claims = jsonwebtoken::decode::<Claims>(token, key, &self.validation)
            .map_err(|err| AuthError::InvalidToken(err.to_string()))?
            .claims;
        if Uuid::parse_str(&claims.sub).is_err() {
            return Err(AuthError::InvalidClaims("sub n'est pas un UUID"));
        }
        let role = serde_json::from_value(claims.role.into())
            .map_err(|_| AuthError::InvalidClaims("rôle inconnu"))?;
        // Le restaurant ne compte que pour un franchisé, qui en a forcément un : sans lui, il
        // ne pourrait accéder à rien.
        let restaurant_id = match role {
            Role::Franchisee => match claims.restaurant_id {
                Some(id) if Uuid::parse_str(&id).is_ok() => Some(id),
                Some(_) => {
                    return Err(AuthError::InvalidClaims("restaurant_id n'est pas un UUID"));
                }
                None => return Err(AuthError::InvalidClaims("franchisé sans restaurant_id")),
            },
            Role::Client | Role::Admin | Role::Courier => None,
        };
        Ok(AuthenticatedUser {
            id: claims.sub,
            role,
            restaurant_id,
        })
    }
}

impl FromRequestParts<AppState> for AuthenticatedUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let token = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .filter(|token| !token.is_empty())
            .ok_or_else(|| ApiError::unauthorized("Authentification requise"))?;
        state.auth.verify(token).map_err(|err| {
            tracing::warn!(error = %err, "jeton refusé");
            ApiError::unauthorized("Authentification requise")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jsonwebtoken::{EncodingKey, Header, encode};
    use serde_json::json;

    const PRIVATE_KEY: &str = include_str!("../tests/fixtures/jwt-test-private.pem");
    const PUBLIC_KEY: &str = include_str!("../tests/fixtures/jwt-test-public.pem");
    const USER_ID: &str = "0194f3b0-3333-7000-8000-000000000001";
    const RESTAURANT_ID: &str = "0194f3b0-0000-7000-8000-000000000001";

    fn sign(claims: serde_json::Value) -> String {
        let key = EncodingKey::from_rsa_pem(PRIVATE_KEY.as_bytes()).unwrap();
        encode(&Header::new(Algorithm::RS256), &claims, &key).unwrap()
    }

    fn verifier() -> AuthVerifier {
        AuthVerifier::new(Some(PUBLIC_KEY)).unwrap()
    }

    fn in_one_hour() -> i64 {
        chrono::Utc::now().timestamp() + 3600
    }

    #[test]
    fn accepts_valid_token() {
        let token = sign(json!({ "sub": USER_ID, "role": "client", "exp": in_one_hour() }));
        assert_eq!(
            verifier().verify(&token).unwrap(),
            AuthenticatedUser {
                id: USER_ID.to_string(),
                role: Role::Client,
                restaurant_id: None,
            }
        );
    }

    #[test]
    fn accepts_every_known_role_and_token_without_expiry() {
        for (value, role) in [
            ("client", Role::Client),
            ("franchisee", Role::Franchisee),
            ("admin", Role::Admin),
            ("courier", Role::Courier),
        ] {
            let token =
                sign(json!({ "sub": USER_ID, "role": value, "restaurant_id": RESTAURANT_ID }));
            assert_eq!(verifier().verify(&token).unwrap().role, role);
        }
    }

    #[test]
    fn reads_the_restaurant_of_a_franchisee_only() {
        let franchisee =
            sign(json!({ "sub": USER_ID, "role": "franchisee", "restaurant_id": RESTAURANT_ID }));
        assert_eq!(
            verifier().verify(&franchisee).unwrap(),
            AuthenticatedUser {
                id: USER_ID.to_string(),
                role: Role::Franchisee,
                restaurant_id: Some(RESTAURANT_ID.to_string()),
            }
        );
        // Un restaurant dans le jeton d'un autre rôle ne donne aucun droit.
        let admin =
            sign(json!({ "sub": USER_ID, "role": "admin", "restaurant_id": RESTAURANT_ID }));
        assert_eq!(verifier().verify(&admin).unwrap().restaurant_id, None);
    }

    #[test]
    fn rejects_franchisee_without_a_valid_restaurant() {
        let missing = sign(json!({ "sub": USER_ID, "role": "franchisee" }));
        assert_eq!(
            verifier().verify(&missing),
            Err(AuthError::InvalidClaims("franchisé sans restaurant_id"))
        );
        let not_uuid =
            sign(json!({ "sub": USER_ID, "role": "franchisee", "restaurant_id": "capitole" }));
        assert_eq!(
            verifier().verify(&not_uuid),
            Err(AuthError::InvalidClaims("restaurant_id n'est pas un UUID"))
        );
    }

    #[test]
    fn rejects_expired_token() {
        let expired = chrono::Utc::now().timestamp() - 3600;
        let token = sign(json!({ "sub": USER_ID, "role": "client", "exp": expired }));
        assert!(matches!(
            verifier().verify(&token),
            Err(AuthError::InvalidToken(_))
        ));
    }

    #[test]
    fn rejects_token_signed_with_a_shared_secret() {
        let token = encode(
            &Header::new(Algorithm::HS256),
            &json!({ "sub": USER_ID, "role": "admin" }),
            &EncodingKey::from_secret(PUBLIC_KEY.as_bytes()).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            verifier().verify(&token),
            Err(AuthError::InvalidToken(_))
        ));
    }

    #[test]
    fn rejects_tampered_token() {
        let token = sign(json!({ "sub": USER_ID, "role": "client" }));
        let admin = sign(json!({ "sub": USER_ID, "role": "admin" }));
        // Contenu d'un jeton, signature d'un autre.
        let parts: Vec<&str> = token.split('.').collect();
        let admin_parts: Vec<&str> = admin.split('.').collect();
        let forged = format!("{}.{}.{}", parts[0], admin_parts[1], parts[2]);
        assert!(matches!(
            verifier().verify(&forged),
            Err(AuthError::InvalidToken(_))
        ));
    }

    #[test]
    fn rejects_invalid_claims() {
        let not_uuid = sign(json!({ "sub": "jean", "role": "client" }));
        assert_eq!(
            verifier().verify(&not_uuid),
            Err(AuthError::InvalidClaims("sub n'est pas un UUID"))
        );
        let unknown_role = sign(json!({ "sub": USER_ID, "role": "superuser" }));
        assert_eq!(
            verifier().verify(&unknown_role),
            Err(AuthError::InvalidClaims("rôle inconnu"))
        );
        let missing_role = sign(json!({ "sub": USER_ID }));
        assert!(matches!(
            verifier().verify(&missing_role),
            Err(AuthError::InvalidToken(_))
        ));
    }

    #[test]
    fn refuses_everything_without_public_key() {
        let verifier = AuthVerifier::new(None).unwrap();
        assert!(!verifier.is_configured());
        let token = sign(json!({ "sub": USER_ID, "role": "admin" }));
        assert_eq!(verifier.verify(&token), Err(AuthError::NotConfigured));
    }

    #[test]
    fn rejects_invalid_public_key() {
        assert!(AuthVerifier::new(Some("pas une clé")).is_err());
    }
}
