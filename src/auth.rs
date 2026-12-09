//! Authentification des requêtes par JWT, selon le contrat du service Auth (dépôt `auth`,
//! `TokenService`) et de l'API Gateway (fiche d'intégration, « Jetons et rôles »).
//!
//! Jeton `Authorization: Bearer <JWT>` signé en **HS256** avec la clé partagée du service Auth
//! (`JWT_SIGNING_KEY`, même valeur que dans l'Auth et Kong). Vérifiés : signature, `exp`,
//! `nbf`, `iss` (`GoodFood.Auth`) et `aud` (`GoodFood.Services`). Le jeton porte l'identifiant
//! de l'utilisateur (`sub`, UUID), son rôle (`role`) et, pour un franchisé, son restaurant
//! (`restaurant_id`, UUID). Kong vérifie déjà le jeton : la Livraison le vérifie quand même
//! (défense en profondeur) et applique les droits fins. Sans clé configurée, toutes les routes
//! authentifiées répondent 401.

use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use uuid::Uuid;

use crate::AppState;
use crate::error::ApiError;

/// Émetteur des jetons par défaut (`Jwt:Issuer` du service Auth).
pub const DEFAULT_ISSUER: &str = "GoodFood.Auth";
/// Audience des jetons par défaut (`Jwt:Audience` du service Auth).
pub const DEFAULT_AUDIENCE: &str = "GoodFood.Services";
/// Longueur minimale de la clé de signature, comme dans l'Auth et Kong.
pub const MIN_SIGNING_KEY_LENGTH: usize = 32;

/// Rôles reconnus par la Livraison, avec leur nom dans le jeton (`AppRoles` du service Auth).
///
/// `InternalService` (appels entre services) n'a aucune route dans la Livraison : refusé.
/// `Courier` n'existe pas encore dans l'Auth : **nom proposé** pour le profil livreur, à créer
/// côté Auth sous ce nom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum Role {
    Client,
    #[serde(rename = "Franchise")]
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
    #[error("aucune clé de signature configurée (JWT_SIGNING_KEY)")]
    NotConfigured,
    #[error("jeton invalide : {0}")]
    InvalidToken(String),
    #[error("contenu du jeton invalide : {0}")]
    InvalidClaims(&'static str),
}

/// Configuration de la vérification invalide au démarrage.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum AuthConfigError {
    #[error("JWT_SIGNING_KEY trop courte : au moins {MIN_SIGNING_KEY_LENGTH} caractères")]
    SigningKeyTooShort,
    #[error("JWT_ISSUER et JWT_AUDIENCE ne peuvent pas être vides")]
    MissingIssuerOrAudience,
    #[error("JWT_SIGNING_KEY invalide ({0})")]
    InvalidSigningKey(String),
}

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

/// Ne montre jamais la clé.
impl std::fmt::Debug for AuthVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthVerifier")
            .field("configured", &self.key.is_some())
            .finish()
    }
}

impl AuthVerifier {
    /// Vérificateur avec la clé partagée du service Auth et l'émetteur et l'audience attendus ;
    /// sans clé (`None`), tout jeton est refusé.
    pub fn new(
        signing_key: Option<&str>,
        issuer: &str,
        audience: &str,
    ) -> Result<Self, AuthConfigError> {
        if issuer.trim().is_empty() || audience.trim().is_empty() {
            return Err(AuthConfigError::MissingIssuerOrAudience);
        }
        let key = match signing_key {
            None => None,
            Some(key) if key.len() < MIN_SIGNING_KEY_LENGTH => {
                return Err(AuthConfigError::SigningKeyTooShort);
            }
            // Même encodage que l'Auth : octets UTF-8 de la clé (`Encoding.UTF8.GetBytes`).
            Some(key) => Some(Arc::new(
                DecodingKey::from_secret(key.as_bytes())
                    .map_err(|err| AuthConfigError::InvalidSigningKey(err.to_string()))?,
            )),
        };
        // HS256 uniquement : un jeton signé autrement (RS256, `none`) est refusé.
        let mut validation = Validation::new(Algorithm::HS256);
        validation.set_issuer(&[issuer]);
        validation.set_audience(&[audience]);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        // L'Auth écrit `nbf` : un jeton pas encore valide est refusé.
        validation.validate_nbf = true;
        // Tolérance de 60 secondes (défaut de `jsonwebtoken`) sur `exp` et `nbf` : horloges
        // des serveurs légèrement décalées.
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
            .map_err(|_| AuthError::InvalidClaims("rôle inconnu ou sans accès à la Livraison"))?;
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
    use serde_json::{Value, json};

    /// Clé de test uniquement (au moins 32 caractères), sans valeur hors des tests.
    const SIGNING_KEY: &str = "cle-de-test-livraison-0123456789abcdef";
    const USER_ID: &str = "0194f3b0-3333-7000-8000-000000000001";
    const RESTAURANT_ID: &str = "0194f3b0-0000-7000-8000-000000000001";

    fn now() -> i64 {
        chrono::Utc::now().timestamp()
    }

    /// Claims d'un jeton de l'Auth, valide une heure, complétés par `extra`.
    fn claims(extra: Value) -> Value {
        let mut claims = json!({
            "sub": USER_ID,
            "iss": DEFAULT_ISSUER,
            "aud": DEFAULT_AUDIENCE,
            "nbf": now() - 10,
            "exp": now() + 3600,
        });
        for (name, value) in extra.as_object().unwrap() {
            if value.is_null() {
                claims.as_object_mut().unwrap().remove(name);
            } else {
                claims[name] = value.clone();
            }
        }
        claims
    }

    fn sign_with(key: &str, claims: &Value) -> String {
        encode(
            &Header::new(Algorithm::HS256),
            claims,
            &EncodingKey::from_secret(key.as_bytes()).unwrap(),
        )
        .unwrap()
    }

    fn sign(extra: Value) -> String {
        sign_with(SIGNING_KEY, &claims(extra))
    }

    fn verifier() -> AuthVerifier {
        AuthVerifier::new(Some(SIGNING_KEY), DEFAULT_ISSUER, DEFAULT_AUDIENCE).unwrap()
    }

    #[test]
    fn accepts_a_token_of_the_auth_service() {
        let token = sign(json!({ "role": "Client", "email": "jean@example.com" }));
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
    fn reads_the_role_names_of_the_auth_service() {
        for (value, role) in [
            ("Client", Role::Client),
            ("Franchise", Role::Franchisee),
            ("Admin", Role::Admin),
            ("Courier", Role::Courier),
        ] {
            let token = sign(json!({ "role": value, "restaurant_id": RESTAURANT_ID }));
            assert_eq!(verifier().verify(&token).unwrap().role, role);
        }
    }

    #[test]
    fn refuses_roles_without_access_to_deliveries() {
        // InternalService : aucune route ; anciens noms provisoires ; casse différente.
        for value in [
            "InternalService",
            "franchisee",
            "client",
            "ADMIN",
            "superuser",
        ] {
            let token = sign(json!({ "role": value }));
            assert_eq!(
                verifier().verify(&token),
                Err(AuthError::InvalidClaims(
                    "rôle inconnu ou sans accès à la Livraison"
                )),
                "{value}"
            );
        }
    }

    #[test]
    fn reads_the_restaurant_of_a_franchisee_only() {
        let franchisee = sign(json!({ "role": "Franchise", "restaurant_id": RESTAURANT_ID }));
        assert_eq!(
            verifier().verify(&franchisee).unwrap(),
            AuthenticatedUser {
                id: USER_ID.to_string(),
                role: Role::Franchisee,
                restaurant_id: Some(RESTAURANT_ID.to_string()),
            }
        );
        // Un restaurant dans le jeton d'un autre rôle ne donne aucun droit.
        let admin = sign(json!({ "role": "Admin", "restaurant_id": RESTAURANT_ID }));
        assert_eq!(verifier().verify(&admin).unwrap().restaurant_id, None);
    }

    #[test]
    fn rejects_franchisee_without_a_valid_restaurant() {
        let missing = sign(json!({ "role": "Franchise" }));
        assert_eq!(
            verifier().verify(&missing),
            Err(AuthError::InvalidClaims("franchisé sans restaurant_id"))
        );
        let not_uuid = sign(json!({ "role": "Franchise", "restaurant_id": "capitole" }));
        assert_eq!(
            verifier().verify(&not_uuid),
            Err(AuthError::InvalidClaims("restaurant_id n'est pas un UUID"))
        );
    }

    #[test]
    fn rejects_expired_or_not_yet_valid_tokens() {
        for extra in [
            json!({ "role": "Client", "exp": now() - 3600 }),
            json!({ "role": "Client", "nbf": now() + 3600 }),
        ] {
            assert!(
                matches!(
                    verifier().verify(&sign(extra.clone())),
                    Err(AuthError::InvalidToken(_))
                ),
                "{extra}"
            );
        }
    }

    #[test]
    fn rejects_tokens_for_another_issuer_or_audience() {
        for extra in [
            json!({ "role": "Client", "iss": "Autre.Emetteur" }),
            json!({ "role": "Client", "aud": "Autre.Audience" }),
        ] {
            assert!(
                matches!(
                    verifier().verify(&sign(extra.clone())),
                    Err(AuthError::InvalidToken(_))
                ),
                "{extra}"
            );
        }
    }

    #[test]
    fn requires_expiry_issuer_audience_and_subject() {
        for claim in ["exp", "iss", "aud", "sub"] {
            let mut extra = json!({ "role": "Client" });
            extra[claim] = Value::Null;
            assert!(
                matches!(
                    verifier().verify(&sign(extra)),
                    Err(AuthError::InvalidToken(_))
                ),
                "sans {claim}"
            );
        }
    }

    #[test]
    fn rejects_a_token_signed_with_another_key() {
        let token = sign_with(
            "une-autre-cle-de-test-0123456789abcdef",
            &claims(json!({ "role": "Admin" })),
        );
        assert!(matches!(
            verifier().verify(&token),
            Err(AuthError::InvalidToken(_))
        ));
    }

    #[test]
    fn rejects_other_algorithms() {
        // En-tête « alg: none », sans signature.
        let header = base64_url(r#"{"alg":"none","typ":"JWT"}"#);
        let payload = base64_url(&claims(json!({ "role": "Admin" })).to_string());
        let unsigned = format!("{header}.{payload}.");
        assert!(matches!(
            verifier().verify(&unsigned),
            Err(AuthError::InvalidToken(_))
        ));
        // HS512 avec la bonne clé : algorithme non attendu.
        let hs512 = encode(
            &Header::new(Algorithm::HS512),
            &claims(json!({ "role": "Admin" })),
            &EncodingKey::from_secret(SIGNING_KEY.as_bytes()).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            verifier().verify(&hs512),
            Err(AuthError::InvalidToken(_))
        ));
    }

    #[test]
    fn rejects_tampered_token() {
        let token = sign(json!({ "role": "Client" }));
        let admin = sign(json!({ "role": "Admin" }));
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
        let not_uuid = sign(json!({ "sub": "jean", "role": "Client" }));
        assert_eq!(
            verifier().verify(&not_uuid),
            Err(AuthError::InvalidClaims("sub n'est pas un UUID"))
        );
        let missing_role = sign(json!({}));
        assert!(matches!(
            verifier().verify(&missing_role),
            Err(AuthError::InvalidToken(_))
        ));
    }

    #[test]
    fn refuses_everything_without_signing_key() {
        let verifier = AuthVerifier::new(None, DEFAULT_ISSUER, DEFAULT_AUDIENCE).unwrap();
        assert!(!verifier.is_configured());
        let token = sign(json!({ "role": "Admin" }));
        assert_eq!(verifier.verify(&token), Err(AuthError::NotConfigured));
    }

    #[test]
    fn rejects_invalid_configuration() {
        assert_eq!(
            AuthVerifier::new(Some("trop-courte"), DEFAULT_ISSUER, DEFAULT_AUDIENCE).unwrap_err(),
            AuthConfigError::SigningKeyTooShort
        );
        assert_eq!(
            AuthVerifier::new(Some(SIGNING_KEY), " ", DEFAULT_AUDIENCE).unwrap_err(),
            AuthConfigError::MissingIssuerOrAudience
        );
        assert_eq!(
            AuthVerifier::new(Some(SIGNING_KEY), DEFAULT_ISSUER, "").unwrap_err(),
            AuthConfigError::MissingIssuerOrAudience
        );
    }

    #[test]
    fn debug_output_hides_the_key() {
        assert!(!format!("{:?}", verifier()).contains(SIGNING_KEY));
    }

    /// Base64 URL sans remplissage (en-tête et contenu d'un JWT).
    fn base64_url(value: &str) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let bytes = value.as_bytes();
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |n, (i, byte)| n | (u32::from(*byte) << (16 - 8 * i)));
            let chars = chunk.len() + 1;
            for i in 0..chars {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 0x3f) as usize] as char);
            }
        }
        out
    }
}
