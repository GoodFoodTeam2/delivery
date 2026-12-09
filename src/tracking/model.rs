//! Position du livreur, telle qu'envoyée par l'application mobile.
//!
//! La position est une donnée personnelle (ENF-05) : elle n'apparaît jamais dans les logs,
//! ni dans les messages d'erreur.

use chrono::{DateTime, Utc};
use mongodb::bson;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Dernière position connue du livreur pour une livraison, collection `courier_positions`.
/// Un seul document par livraison : pas d'historique du trajet (minimisation, ENF-05).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CourierPosition {
    /// Identifiant de la livraison suivie.
    #[serde(rename = "_id")]
    pub delivery_id: String,
    /// Livreur qui a envoyé la position (UUID du service Auth).
    pub courier_id: String,
    pub latitude: f64,
    pub longitude: f64,
    /// Heure de la mesure sur le téléphone du livreur.
    pub recorded_at: bson::DateTime,
    /// Heure d'enregistrement par le serveur (expiration automatique, index TTL).
    pub updated_at: bson::DateTime,
}

/// Position GPS du livreur, en degrés décimaux (WGS 84).
///
/// Validée à la désérialisation : une `Position` a toujours une latitude entre −90 et 90 et
/// une longitude entre −180 et 180. La fraîcheur (`recordedAt`) dépend de l'heure courante et
/// se vérifie à part (`rules::check_recorded_at`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", try_from = "PositionInput")]
pub struct Position {
    /// Latitude, de −90 à 90.
    #[schema(minimum = -90, maximum = 90, example = 43.6045)]
    latitude: f64,
    /// Longitude, de −180 à 180.
    #[schema(minimum = -180, maximum = 180, example = 1.444)]
    longitude: f64,
    /// Heure de la mesure sur le téléphone du livreur (UTC, ISO 8601).
    recorded_at: DateTime<Utc>,
}

/// Position brute, avant validation.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PositionInput {
    latitude: f64,
    longitude: f64,
    recorded_at: DateTime<Utc>,
}

/// Coordonnées refusées.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CoordinatesError {
    #[error("la latitude doit être comprise entre -90 et 90")]
    InvalidLatitude,
    #[error("la longitude doit être comprise entre -180 et 180")]
    InvalidLongitude,
}

impl Position {
    /// Position validée.
    pub fn new(
        latitude: f64,
        longitude: f64,
        recorded_at: DateTime<Utc>,
    ) -> Result<Self, CoordinatesError> {
        // `contains` est faux pour NaN : une valeur non numérique est refusée aussi.
        if !(-90.0..=90.0).contains(&latitude) {
            return Err(CoordinatesError::InvalidLatitude);
        }
        if !(-180.0..=180.0).contains(&longitude) {
            return Err(CoordinatesError::InvalidLongitude);
        }
        Ok(Self {
            latitude,
            longitude,
            recorded_at,
        })
    }

    pub fn latitude(&self) -> f64 {
        self.latitude
    }

    pub fn longitude(&self) -> f64 {
        self.longitude
    }

    pub fn recorded_at(&self) -> DateTime<Utc> {
        self.recorded_at
    }
}

impl TryFrom<PositionInput> for Position {
    type Error = CoordinatesError;

    fn try_from(input: PositionInput) -> Result<Self, Self::Error> {
        Position::new(input.latitude, input.longitude, input.recorded_at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn utc(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value).unwrap().to_utc()
    }

    #[test]
    fn accepts_valid_coordinates() {
        let position: Position = serde_json::from_value(json!({
            "latitude": 43.6045,
            "longitude": 1.444,
            "recordedAt": "2026-11-18T11:20:00Z"
        }))
        .unwrap();
        assert_eq!(position.latitude(), 43.6045);
        assert_eq!(position.longitude(), 1.444);
        assert_eq!(position.recorded_at(), utc("2026-11-18T11:20:00Z"));
    }

    #[test]
    fn accepts_coordinates_on_the_limits() {
        let at = utc("2026-11-18T11:20:00Z");
        for (latitude, longitude) in [(90.0, 180.0), (-90.0, -180.0), (0.0, 0.0)] {
            assert!(Position::new(latitude, longitude, at).is_ok());
        }
    }

    #[test]
    fn refuses_out_of_range_latitude() {
        let at = utc("2026-11-18T11:20:00Z");
        for latitude in [90.000_1, -90.000_1, f64::NAN, f64::INFINITY] {
            assert_eq!(
                Position::new(latitude, 1.444, at),
                Err(CoordinatesError::InvalidLatitude)
            );
        }
    }

    #[test]
    fn refuses_out_of_range_longitude() {
        let at = utc("2026-11-18T11:20:00Z");
        for longitude in [180.000_1, -180.000_1, f64::NAN, f64::NEG_INFINITY] {
            assert_eq!(
                Position::new(43.6045, longitude, at),
                Err(CoordinatesError::InvalidLongitude)
            );
        }
    }

    #[test]
    fn deserialization_refuses_invalid_or_incomplete_positions() {
        for body in [
            json!({ "latitude": 91, "longitude": 1.444, "recordedAt": "2026-11-18T11:20:00Z" }),
            json!({ "latitude": 43.6, "longitude": -181, "recordedAt": "2026-11-18T11:20:00Z" }),
            json!({ "latitude": "43.6", "longitude": 1.444, "recordedAt": "2026-11-18T11:20:00Z" }),
            json!({ "latitude": 43.6, "longitude": 1.444, "recordedAt": "hier" }),
            json!({ "latitude": 43.6, "longitude": 1.444 }),
        ] {
            assert!(serde_json::from_value::<Position>(body).is_err());
        }
    }

    #[test]
    fn error_messages_do_not_contain_the_position() {
        let message = Position::new(95.123, 1.444, utc("2026-11-18T11:20:00Z"))
            .unwrap_err()
            .to_string();
        assert!(!message.contains("95.123"));
    }
}
