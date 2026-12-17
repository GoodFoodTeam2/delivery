//! Client de l'API publique du Catalogue (`GET /v1/restaurants/{idOrSlug}`), limité aux
//! informations utiles à la Livraison : fuseau horaire, horaires d'ouverture et temps de
//! préparation. Les horaires viennent toujours du Catalogue, jamais du client.

use std::time::Duration;

use chrono::{NaiveTime, TimeDelta, Weekday};
use chrono_tz::Tz;
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Deserializer};

use crate::request_log::REQUEST_ID_HEADER;
use crate::slots::rules::{OpeningPeriod, Schedule};

/// Restaurant tel que renvoyé par le Catalogue (champs utiles uniquement).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Restaurant {
    pub id: String,
    /// Fuseau IANA dans lequel les horaires sont exprimés (`Europe/Paris`).
    pub timezone: Tz,
    /// Temps moyen de préparation d'une commande, en minutes.
    pub preparation_minutes: u16,
    pub opening_hours: Vec<OpeningHour>,
}

/// Service d'ouverture hebdomadaire, en heure locale.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpeningHour {
    /// Jour ISO 8601 : 1 = lundi … 7 = dimanche.
    #[serde(deserialize_with = "iso_weekday")]
    pub day_of_week: Weekday,
    /// Heure locale `HH:MM`.
    #[serde(deserialize_with = "hour_minute")]
    pub opens_at: NaiveTime,
    #[serde(deserialize_with = "hour_minute")]
    pub closes_at: NaiveTime,
}

impl Restaurant {
    /// Horaires du restaurant, au format attendu par les règles de créneaux.
    pub fn schedule(&self) -> Schedule {
        Schedule {
            timezone: self.timezone,
            preparation: TimeDelta::minutes(i64::from(self.preparation_minutes)),
            periods: self
                .opening_hours
                .iter()
                .map(|hour| OpeningPeriod {
                    weekday: hour.day_of_week,
                    opens_at: hour.opens_at,
                    closes_at: hour.closes_at,
                })
                .collect(),
        }
    }
}

/// Erreur d'appel au Catalogue.
#[derive(Debug, thiserror::Error)]
pub enum CatalogueError {
    /// Catalogue injoignable, trop lent ou en erreur (5xx) : problème passager.
    #[error("Catalogue indisponible : {0}")]
    Unavailable(String),
    /// Réponse illisible : le contrat de l'API du Catalogue a changé.
    #[error("réponse du Catalogue illisible : {0}")]
    InvalidResponse(String),
}

/// Client HTTP du Catalogue. Peu coûteux à cloner (connexions partagées).
#[derive(Debug, Clone)]
pub struct CatalogueClient {
    http: reqwest::Client,
    base_url: Url,
}

impl CatalogueClient {
    pub fn new(base_url: Url, timeout: Duration) -> Result<Self, reqwest::Error> {
        let http = reqwest::Client::builder().timeout(timeout).build()?;
        Ok(Self { http, base_url })
    }

    /// Restaurant actif, ou `None` s'il est inconnu ou inactif.
    ///
    /// `request_id` : identifiant de requête de Kong de la requête en cours, transmis au
    /// Catalogue dans le même en-tête (`X-Kong-Request-Id`) pour suivre la requête dans ses
    /// logs (ENF-11). `None` hors d'une requête HTTP (traitement d'un événement).
    pub async fn get_restaurant(
        &self,
        id_or_slug: &str,
        request_id: Option<&str>,
    ) -> Result<Option<Restaurant>, CatalogueError> {
        let url = self.restaurant_url(id_or_slug);

        let mut request = self
            .http
            .get(url)
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(request_id) = request_id {
            request = request.header(REQUEST_ID_HEADER, request_id);
        }
        let response = request
            .send()
            .await
            .map_err(|err| CatalogueError::Unavailable(err.without_url().to_string()))?;

        // 400 : identifiant mal formé côté Catalogue, traité comme un restaurant introuvable.
        if matches!(
            response.status(),
            StatusCode::NOT_FOUND | StatusCode::BAD_REQUEST
        ) {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(CatalogueError::Unavailable(format!(
                "statut HTTP {}",
                response.status()
            )));
        }

        let restaurant = response
            .json::<Restaurant>()
            .await
            .map_err(|err| CatalogueError::InvalidResponse(err.without_url().to_string()))?;
        Ok(Some(restaurant))
    }

    /// `{base}/v1/restaurants/{idOrSlug}`, avec l'identifiant encodé (pas d'injection de chemin).
    fn restaurant_url(&self, id_or_slug: &str) -> Url {
        let mut url = self.base_url.clone();
        if let Ok(mut segments) = url.path_segments_mut() {
            segments
                .pop_if_empty()
                .extend(["v1", "restaurants", id_or_slug]);
        }
        url
    }
}

fn iso_weekday<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Weekday, D::Error> {
    let day = u8::deserialize(deserializer)?;
    match day {
        1 => Ok(Weekday::Mon),
        2 => Ok(Weekday::Tue),
        3 => Ok(Weekday::Wed),
        4 => Ok(Weekday::Thu),
        5 => Ok(Weekday::Fri),
        6 => Ok(Weekday::Sat),
        7 => Ok(Weekday::Sun),
        _ => Err(serde::de::Error::custom(format!(
            "jour ISO invalide : {day} (attendu de 1 à 7)"
        ))),
    }
}

fn hour_minute<'de, D: Deserializer<'de>>(deserializer: D) -> Result<NaiveTime, D::Error> {
    let value = String::deserialize(deserializer)?;
    NaiveTime::parse_from_str(&value, "%H:%M")
        .map_err(|err| serde::de::Error::custom(format!("heure invalide {value:?} : {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn restaurant_json() -> serde_json::Value {
        serde_json::json!({
            "id": "0194f3b0-0000-7000-8000-000000000001",
            "slug": "smash-capitole",
            "name": "Smash Capitole",
            "timezone": "Europe/Paris",
            "preparationMinutes": 20,
            "deliveryFeeCents": 290,
            "openingHours": [
                { "dayOfWeek": 1, "opensAt": "11:30", "closesAt": "14:30" },
                { "dayOfWeek": 7, "opensAt": "18:30", "closesAt": "22:30" }
            ]
        })
    }

    #[test]
    fn reads_catalogue_restaurant_and_ignores_other_fields() {
        let restaurant: Restaurant = serde_json::from_value(restaurant_json()).unwrap();
        assert_eq!(restaurant.timezone, chrono_tz::Europe::Paris);
        assert_eq!(restaurant.preparation_minutes, 20);
        assert_eq!(restaurant.opening_hours[0].day_of_week, Weekday::Mon);
        assert_eq!(restaurant.opening_hours[1].day_of_week, Weekday::Sun);
        assert_eq!(
            restaurant.opening_hours[0].opens_at,
            NaiveTime::from_hms_opt(11, 30, 0).unwrap()
        );
    }

    #[test]
    fn converts_to_schedule() {
        let restaurant: Restaurant = serde_json::from_value(restaurant_json()).unwrap();
        let schedule = restaurant.schedule();
        assert_eq!(schedule.timezone, chrono_tz::Europe::Paris);
        assert_eq!(schedule.preparation, TimeDelta::minutes(20));
        assert_eq!(schedule.periods.len(), 2);
        assert_eq!(schedule.periods[1].weekday, Weekday::Sun);
    }

    #[test]
    fn rejects_unknown_timezone() {
        let mut json = restaurant_json();
        json["timezone"] = "Europe/Atlantis".into();
        assert!(serde_json::from_value::<Restaurant>(json).is_err());
    }

    #[test]
    fn rejects_invalid_weekday() {
        let mut json = restaurant_json();
        json["openingHours"][0]["dayOfWeek"] = 8.into();
        assert!(serde_json::from_value::<Restaurant>(json).is_err());
    }

    #[test]
    fn rejects_invalid_hour() {
        let mut json = restaurant_json();
        json["openingHours"][0]["opensAt"] = "25:00".into();
        assert!(serde_json::from_value::<Restaurant>(json).is_err());
    }

    #[test]
    fn builds_encoded_restaurant_url() {
        let client = CatalogueClient::new(
            Url::parse("http://catalogue:3000/").unwrap(),
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(
            client.restaurant_url("smash-capitole").as_str(),
            "http://catalogue:3000/v1/restaurants/smash-capitole"
        );
        // Un identifiant malveillant reste un seul segment de chemin.
        assert_eq!(
            client.restaurant_url("../admin?x=1").as_str(),
            "http://catalogue:3000/v1/restaurants/..%2Fadmin%3Fx=1"
        );
    }
}
