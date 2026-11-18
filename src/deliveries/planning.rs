//! Décision de planification d'une livraison à partir d'une commande (SCRUM-103).
//! Fonction pure : vérifie le créneau demandé avec les règles de `slots::rules`.

use chrono::{DateTime, TimeDelta, Utc};

use crate::slots::rules::{self, Schedule, SlotError};

/// Tolérance sur le délai minimum : couvre le temps entre l'affichage des créneaux au client
/// et la validation de sa commande.
pub const REQUEST_TOLERANCE_MINUTES: i64 = 5;

/// Résultat d'une planification réussie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Planned {
    /// Créneau choisi par le client ; `None` : dès que possible.
    pub requested_at: Option<DateTime<Utc>>,
    /// Début du créneau retenu.
    pub scheduled_at: DateTime<Utc>,
}

/// Raison d'un refus de planification : la livraison n'est pas créée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PlanningError {
    #[error("créneau demandé incohérent avec les horaires du restaurant : {0}")]
    InvalidSlot(SlotError),
    #[error("aucun créneau de livraison disponible dans les 7 jours")]
    NoSlotAvailable,
}

/// Planifie la livraison d'une commande validée à `submitted_at`.
///
/// - Heure demandée : elle doit être un créneau valide à `submitted_at` (avec la tolérance).
/// - Sans heure demandée : premier créneau disponible après `submitted_at`.
///
/// La référence est l'heure de validation de la commande, pas l'heure de traitement du
/// message : un retard de l'Event Bus ne rend pas un créneau invalide.
pub fn plan(
    schedule: &Schedule,
    requested_at: Option<DateTime<Utc>>,
    submitted_at: DateTime<Utc>,
) -> Result<Planned, PlanningError> {
    match requested_at {
        Some(requested) => {
            let tolerance = TimeDelta::minutes(REQUEST_TOLERANCE_MINUTES);
            rules::check_requested(schedule, requested, submitted_at, tolerance)
                .map_err(PlanningError::InvalidSlot)?;
            Ok(Planned {
                requested_at: Some(requested),
                scheduled_at: requested,
            })
        }
        None => {
            let earliest = rules::earliest_slot(schedule, submitted_at)
                .ok_or(PlanningError::NoSlotAvailable)?;
            Ok(Planned {
                requested_at: None,
                scheduled_at: earliest,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slots::rules::OpeningPeriod;
    use chrono::{NaiveTime, Weekday};

    fn utc(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value).unwrap().to_utc()
    }

    /// Paris, 20 min de préparation, ouvert tous les jours sauf le dimanche, 11:30–14:30.
    fn schedule() -> Schedule {
        let weekdays = [
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
            Weekday::Sat,
        ];
        Schedule {
            timezone: chrono_tz::Europe::Paris,
            preparation: TimeDelta::minutes(20),
            periods: weekdays
                .iter()
                .map(|day| OpeningPeriod {
                    weekday: *day,
                    opens_at: NaiveTime::from_hms_opt(11, 30, 0).unwrap(),
                    closes_at: NaiveTime::from_hms_opt(14, 30, 0).unwrap(),
                })
                .collect(),
        }
    }

    // Mercredi 18 novembre 2026, 11:00 à Paris.
    const SUBMITTED_AT: &str = "2026-11-18T10:00:00Z";

    #[test]
    fn keeps_a_valid_requested_slot() {
        let requested = utc("2026-11-18T12:00:00Z"); // 13:00 à Paris
        assert_eq!(
            plan(&schedule(), Some(requested), utc(SUBMITTED_AT)),
            Ok(Planned {
                requested_at: Some(requested),
                scheduled_at: requested
            })
        );
    }

    #[test]
    fn plans_earliest_slot_when_no_time_requested() {
        assert_eq!(
            plan(&schedule(), None, utc(SUBMITTED_AT)),
            Ok(Planned {
                requested_at: None,
                scheduled_at: utc("2026-11-18T11:00:00Z") // 12:00 à Paris
            })
        );
    }

    #[test]
    fn rejects_requested_slot_when_restaurant_is_closed() {
        let sunday = utc("2026-11-22T11:00:00Z");
        assert_eq!(
            plan(&schedule(), Some(sunday), utc(SUBMITTED_AT)),
            Err(PlanningError::InvalidSlot(SlotError::Closed))
        );
    }

    #[test]
    fn checks_slot_against_submission_time_not_processing_time() {
        // Commande validée à 11:00 pour 12:00 : valide, même si le message est traité plus tard.
        let requested = utc("2026-11-18T11:00:00Z");
        assert!(plan(&schedule(), Some(requested), utc(SUBMITTED_AT)).is_ok());
    }

    #[test]
    fn tolerates_a_slot_that_expired_a_few_minutes_before_submission() {
        // Créneau 12:00 ; commande validée à 11:28 : au plus tôt 12:03, mais tolérance de 5 min.
        let requested = utc("2026-11-18T11:00:00Z");
        assert!(plan(&schedule(), Some(requested), utc("2026-11-18T10:28:00Z")).is_ok());
        // Validée à 11:31 : au plus tôt 12:06, au-delà de la tolérance.
        assert_eq!(
            plan(&schedule(), Some(requested), utc("2026-11-18T10:31:00Z")),
            Err(PlanningError::InvalidSlot(SlotError::TooEarly))
        );
    }

    #[test]
    fn fails_when_no_slot_in_seven_days() {
        let closed = Schedule {
            periods: Vec::new(),
            ..schedule()
        };
        assert_eq!(
            plan(&closed, None, utc(SUBMITTED_AT)),
            Err(PlanningError::NoSlotAvailable)
        );
    }
}
