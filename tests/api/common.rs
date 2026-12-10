//! Outils partagés par les tests d'intégration.

use axum::Router;
use axum::body::Body;
use axum::extract::Path;
use axum::http::{Method, Request, StatusCode};
use axum::routing::get as get_route;
use chrono::{DateTime, Utc};
use delivery::auth::{AuthVerifier, DEFAULT_AUDIENCE, DEFAULT_ISSUER};
use delivery::catalogue::CatalogueClient;
use delivery::clock::Clock;
use delivery::config::{DEFAULT_MONGO_DB, DEFAULT_MONGO_URI};
use delivery::events::consumer::EventBusStatus;
use delivery::{AppState, database};
use http_body_util::BodyExt;
use mongodb::Database;
use reqwest::Url;
use std::time::Duration;
use tower::ServiceExt;

/// Heure figée des tests : mercredi 18 novembre 2026, 11:00 à Paris.
pub const NOW: &str = "2026-11-18T10:00:00Z";

/// Identifiant et slug du restaurant de test (`restaurant_fixture`).
pub const RESTAURANT_ID: &str = "0194f3b0-0000-7000-8000-000000000001";
pub const RESTAURANT_SLUG: &str = "smash-capitole";

/// Clé HS256 de test uniquement, sans valeur hors des tests (comme la `JWT_SIGNING_KEY` de
/// l'Auth : au moins 32 caractères).
pub const JWT_SIGNING_KEY: &str = "cle-de-test-livraison-0123456789abcdef";

/// URL d'un Catalogue injoignable (port fermé).
pub const UNREACHABLE_CATALOGUE: &str = "http://127.0.0.1:1";

pub fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(NOW).unwrap().to_utc()
}

fn state(db: Database, catalogue_url: &str, clock: Clock) -> AppState {
    let catalogue =
        CatalogueClient::new(Url::parse(catalogue_url).unwrap(), Duration::from_secs(2)).unwrap();
    AppState {
        db,
        catalogue,
        clock,
        event_bus: EventBusStatus::default(),
        auth: AuthVerifier::new(Some(JWT_SIGNING_KEY), DEFAULT_ISSUER, DEFAULT_AUDIENCE).unwrap(),
    }
}

/// Jeton du service Auth, signé avec la clé de test, pour l'utilisateur `sub`. `role` : rôle
/// de la Livraison (`client`, `admin`, `courier`), écrit dans le jeton sous le nom publié par
/// l'Auth (`Client`, `Admin`, `Courier`) ; pour un franchisé, `franchisee_token`.
pub fn token(role: &str, sub: &str) -> String {
    let role = match role {
        "client" => "Client",
        "admin" => "Admin",
        "courier" => "Courier",
        other => other,
    };
    sign(serde_json::json!({ "sub": sub, "role": role }))
}

/// Jeton d'un franchisé (rôle `Franchise` de l'Auth) qui a la charge du restaurant donné
/// (claim `restaurant_id`).
pub fn franchisee_token(sub: &str, restaurant_id: &str) -> String {
    sign(serde_json::json!({
        "sub": sub,
        "role": "Franchise",
        "restaurant_id": restaurant_id,
    }))
}

/// Signe en HS256 comme l'Auth : émetteur, audience et validité d'une heure ajoutés.
fn sign(mut claims: serde_json::Value) -> String {
    let now = Utc::now().timestamp();
    claims["iss"] = DEFAULT_ISSUER.into();
    claims["aud"] = DEFAULT_AUDIENCE.into();
    claims["nbf"] = (now - 10).into();
    claims["exp"] = (now + 3600).into();
    sign_exactly(&claims)
}

/// Signe en HS256 avec la clé de test les claims donnés, sans rien ajouter.
pub fn sign_exactly(claims: &serde_json::Value) -> String {
    jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
        claims,
        &jsonwebtoken::EncodingKey::from_secret(JWT_SIGNING_KEY.as_bytes()).unwrap(),
    )
    .unwrap()
}

/// Application branchée sur la base donnée, à l'heure figée `NOW`.
pub fn app_on(db: Database) -> Router {
    delivery::app(state(db, UNREACHABLE_CATALOGUE, Clock::Fixed(now())))
}

/// Base de test : `MONGO_URI` si définie (CI), sinon la base lancée par
/// `docker compose up -d mongo`.
async fn test_database() -> Database {
    named_test_database(DEFAULT_MONGO_DB).await
}

/// Base de test portant le nom donné (une base par test pour les isoler).
pub async fn named_test_database(name: &str) -> Database {
    let uri = std::env::var("MONGO_URI").unwrap_or_else(|_| DEFAULT_MONGO_URI.to_string());
    let db = database::connect(&uri, name).await.unwrap();
    assert!(
        database::ping(&db).await.is_ok(),
        "MongoDB injoignable sur {uri} : lancer `docker compose up -d mongo` avant les tests"
    );
    db
}

/// Base injoignable (port fermé, délai court).
async fn unreachable_database() -> Database {
    let uri = "mongodb://127.0.0.1:1/?directConnection=true&serverSelectionTimeoutMS=200";
    database::connect(uri, DEFAULT_MONGO_DB).await.unwrap()
}

/// Application branchée sur la base de test, avec l'Event Bus connecté ou non.
pub async fn app_with_database(event_bus_up: bool) -> Router {
    let db = test_database().await;
    let state = state(db, UNREACHABLE_CATALOGUE, Clock::System);
    state.event_bus.set_up(event_bus_up);
    delivery::app(state)
}

/// Application branchée sur une base injoignable.
pub async fn app_without_database() -> Router {
    let db = unreachable_database().await;
    delivery::app(state(db, UNREACHABLE_CATALOGUE, Clock::System))
}

/// Application branchée sur le Catalogue donné, à l'heure figée `NOW`.
pub async fn app_with_catalogue(catalogue_url: &str) -> Router {
    let db = unreachable_database().await;
    delivery::app(state(db, catalogue_url, Clock::Fixed(now())))
}

/// Restaurant au format de l'API du Catalogue : Paris, 20 min de préparation, ouvert du
/// lundi au samedi (11:30–14:30 et 18:30–22:30), fermé le dimanche.
pub fn restaurant_fixture() -> serde_json::Value {
    let opening_hours: Vec<serde_json::Value> = (1..=6)
        .flat_map(|day| {
            [
                serde_json::json!({ "dayOfWeek": day, "opensAt": "11:30", "closesAt": "14:30" }),
                serde_json::json!({ "dayOfWeek": day, "opensAt": "18:30", "closesAt": "22:30" }),
            ]
        })
        .collect();
    serde_json::json!({
        "id": RESTAURANT_ID,
        "slug": RESTAURANT_SLUG,
        "name": "Smash Capitole",
        "timezone": "Europe/Paris",
        "currencyCode": "EUR",
        "deliveryFeeCents": 290,
        "minimumOrderCents": 1000,
        "preparationMinutes": 20,
        "openingHours": opening_hours,
    })
}

/// Lance un faux Catalogue sur un port libre ; il connaît un seul restaurant (par
/// identifiant ou par slug). Renvoie son URL de base.
pub async fn spawn_catalogue(restaurant: serde_json::Value) -> String {
    let router = Router::new().route(
        "/v1/restaurants/{idOrSlug}",
        get_route(move |Path(id_or_slug): Path<String>| {
            let restaurant = restaurant.clone();
            async move {
                if restaurant["id"] == id_or_slug || restaurant["slug"] == id_or_slug {
                    Ok(axum::Json(restaurant))
                } else {
                    Err(StatusCode::NOT_FOUND)
                }
            }
        }),
    );
    spawn(router).await
}

/// En-têtes `X-Kong-Request-Id` reçus par un faux Catalogue (`None` : en-tête absent).
pub type ReceivedRequestIds = std::sync::Arc<std::sync::Mutex<Vec<Option<String>>>>;

/// Comme [`spawn_catalogue`], et garde l'identifiant de requête de Kong de chaque appel.
pub async fn spawn_recording_catalogue(
    restaurant: serde_json::Value,
) -> (String, ReceivedRequestIds) {
    let received = ReceivedRequestIds::default();
    let recorded = received.clone();
    let router = Router::new().route(
        "/v1/restaurants/{idOrSlug}",
        get_route(move |headers: axum::http::HeaderMap| {
            let restaurant = restaurant.clone();
            let request_id = headers
                .get("x-kong-request-id")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            recorded.lock().unwrap().push(request_id);
            async move { axum::Json(restaurant) }
        }),
    );
    (spawn(router).await, received)
}

/// Lance un faux Catalogue qui répond toujours 500.
pub async fn spawn_failing_catalogue() -> String {
    let router = Router::new().fallback(|| async { StatusCode::INTERNAL_SERVER_ERROR });
    spawn(router).await
}

async fn spawn(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    format!("http://{addr}")
}

/// Envoie une requête GET à l'application sans ouvrir de port.
pub async fn get(app: Router, uri: &str) -> (StatusCode, Vec<u8>) {
    let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, body)
}

/// Envoie une requête (jeton et corps JSON facultatifs) ; renvoie le statut et le corps JSON
/// (`null` si la réponse n'a pas de corps, par exemple `204`).
pub async fn send_json(
    app: Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut request = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let request = match body {
        Some(body) => request
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap())),
        None => request.body(Body::empty()),
    }
    .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    if body.is_empty() {
        return (status, serde_json::Value::Null);
    }
    let json = serde_json::from_slice(&body)
        .unwrap_or_else(|_| panic!("corps non JSON : {}", String::from_utf8_lossy(&body)));
    (status, json)
}

/// Comme `get`, avec le corps décodé en JSON.
pub async fn get_json(app: Router, uri: &str) -> (StatusCode, serde_json::Value) {
    let (status, body) = get(app, uri).await;
    let json = serde_json::from_slice(&body)
        .unwrap_or_else(|_| panic!("corps non JSON : {}", String::from_utf8_lossy(&body)));
    (status, json)
}
