//! Règles du suivi sur carte (SCRUM-135). Fonctions pures : aucune I/O, l'heure courante
//! est reçue en paramètre.
//!
//! - Le suivi n'est ouvert que pendant la livraison (`in_delivery`) : avant, le livreur n'est
//!   pas parti ; après (`delivered`, `failed`), le suivi s'arrête.
//! - Une position datée de plus de 30 secondes dans le futur est refusée (horloge du
//!   téléphone déréglée).
//! - Une position de plus de 2 minutes est refusée à l'envoi : elle n'aide pas le client.
//!   Valeur provisoire, à ajuster avec la fréquence d'envoi de l'application mobile.

use chrono::{DateTime, TimeDelta, Utc};

use crate::deliveries::status::DeliveryStatus;

/// Avance tolérée sur l'heure du serveur (horloges du téléphone et du serveur décalées).
pub const MAX_CLOCK_SKEW_SECONDS: i64 = 30;
/// Âge maximal d'une position envoyée par le livreur.
pub const MAX_POSITION_AGE_SECONDS: i64 = 120;

/// Raison du refus d'une position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PositionError {
    #[error("l'heure de la position est dans le futur")]
    InFuture,
    #[error("la position est trop ancienne (plus de 2 minutes)")]
    TooOld,
}

/// Le suivi sur carte est-il ouvert pour une livraison à ce statut ?
pub fn is_tracking_open(status: DeliveryStatus) -> bool {
    status == DeliveryStatus::InDelivery
}

/// Le passage de `from` à `to` ferme-t-il le suivi ? Vrai en fin de livraison (`delivered`,
/// `failed`) : la position du livreur est alors supprimée.
pub fn closes_tracking(from: DeliveryStatus, to: DeliveryStatus) -> bool {
    is_tracking_open(from) && !is_tracking_open(to)
}

/// Vérifie qu'une position mesurée à `recorded_at` est assez récente à l'heure `now`.
pub fn check_recorded_at(
    recorded_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<(), PositionError> {
    if recorded_at > now + TimeDelta::seconds(MAX_CLOCK_SKEW_SECONDS) {
        return Err(PositionError::InFuture);
    }
    if recorded_at < now - TimeDelta::seconds(MAX_POSITION_AGE_SECONDS) {
        return Err(PositionError::TooOld);
    }
    Ok(())
}

/// Une position mesurée à `candidate` doit-elle remplacer la position enregistrée, mesurée
/// à `stored` ? Non si elle est plus ancienne ou identique : position arrivée en retard ou
/// envoyée deux fois (réseau mobile).
pub fn replaces(candidate: DateTime<Utc>, stored: Option<DateTime<Utc>>) -> bool {
    match stored {
        None => true,
        Some(stored) => candidate > stored,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value).unwrap().to_utc()
    }

    const NOW: &str = "2026-11-18T11:20:00Z";

    #[test]
    fn tracking_is_open_only_during_the_delivery() {
        assert!(is_tracking_open(DeliveryStatus::InDelivery));
        for status in [
            DeliveryStatus::PendingPayment,
            DeliveryStatus::Scheduled,
            DeliveryStatus::Preparing,
            DeliveryStatus::Delivered,
            DeliveryStatus::Failed,
            DeliveryStatus::Cancelled,
        ] {
            assert!(!is_tracking_open(status), "{status:?}");
        }
    }

    #[test]
    fn end_of_the_delivery_closes_the_tracking() {
        use DeliveryStatus::*;
        assert!(closes_tracking(InDelivery, Delivered));
        assert!(closes_tracking(InDelivery, Failed));
        // Départ en livraison, ou étapes d'avant : le suivi n'était pas ouvert.
        for (from, to) in [
            (Preparing, InDelivery),
            (PendingPayment, Scheduled),
            (Scheduled, Preparing),
            (Preparing, Cancelled),
        ] {
            assert!(!closes_tracking(from, to), "{from:?} → {to:?}");
        }
    }

    #[test]
    fn accepts_recent_positions() {
        let now = utc(NOW);
        for recorded_at in [
            now,
            utc("2026-11-18T11:19:30Z"),
            // Limites incluses.
            utc("2026-11-18T11:18:00Z"),
            utc("2026-11-18T11:20:30Z"),
        ] {
            assert_eq!(check_recorded_at(recorded_at, now), Ok(()), "{recorded_at}");
        }
    }

    #[test]
    fn refuses_positions_from_the_future() {
        assert_eq!(
            check_recorded_at(utc("2026-11-18T11:20:31Z"), utc(NOW)),
            Err(PositionError::InFuture)
        );
    }

    #[test]
    fn refuses_old_positions() {
        assert_eq!(
            check_recorded_at(utc("2026-11-18T11:17:59Z"), utc(NOW)),
            Err(PositionError::TooOld)
        );
    }

    #[test]
    fn first_position_is_always_kept() {
        assert!(replaces(utc(NOW), None));
    }

    #[test]
    fn only_a_newer_position_replaces_the_stored_one() {
        let stored = Some(utc(NOW));
        assert!(replaces(utc("2026-11-18T11:20:05Z"), stored));
        // Arrivée en retard, ou envoyée deux fois.
        assert!(!replaces(utc("2026-11-18T11:19:55Z"), stored));
        assert!(!replaces(utc(NOW), stored));
    }
}
