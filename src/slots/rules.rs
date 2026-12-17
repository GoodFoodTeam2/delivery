//! Règles des créneaux de livraison (SCRUM-103). Fonctions pures : aucune I/O, l'heure
//! courante est reçue en paramètre.
//!
//! - Un créneau commence toutes les 15 minutes, aligné sur :00, :15, :30, :45 en heure
//!   locale du restaurant, et dure 15 minutes.
//! - Le repas doit pouvoir être préparé pendant l'ouverture : premier créneau d'un service
//!   = ouverture + temps de préparation (arrondi au quart d'heure suivant), dernier créneau
//!   = heure de fermeture.
//! - Au plus tôt : maintenant + temps de préparation + 15 minutes de trajet.
//! - Jusqu'à 7 jours à l'avance : aujourd'hui (heure locale du restaurant) + 6 jours.

use chrono::{
    DateTime, Datelike, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Timelike, Utc, Weekday,
};
use chrono_tz::Tz;

/// Écart entre deux créneaux, et durée d'un créneau.
pub const SLOT_MINUTES: i64 = 15;
/// Temps de trajet forfaitaire entre le restaurant et le client.
pub const TRAVEL_MINUTES: i64 = 15;
/// Nombre de jours proposés, aujourd'hui compris.
pub const HORIZON_DAYS: i64 = 7;

/// Service d'ouverture d'un jour de la semaine (heures locales, sans passer minuit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpeningPeriod {
    pub weekday: Weekday,
    pub opens_at: NaiveTime,
    pub closes_at: NaiveTime,
}

/// Ce qu'il faut savoir d'un restaurant pour calculer ses créneaux.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    /// Fuseau dans lequel les horaires sont exprimés.
    pub timezone: Tz,
    /// Temps moyen de préparation d'une commande.
    pub preparation: TimeDelta,
    pub periods: Vec<OpeningPeriod>,
}

/// Raison pour laquelle une heure de livraison est refusée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SlotError {
    #[error("l'heure demandée n'est pas un début de créneau (toutes les 15 minutes)")]
    NotAligned,
    #[error(
        "l'heure demandée est trop proche : le repas ne peut pas être préparé et livré à temps"
    )]
    TooEarly,
    #[error("l'heure demandée est au-delà des 7 jours proposés")]
    TooFar,
    #[error("le restaurant ne livre pas à cette heure-là")]
    Closed,
}

/// Durée d'un créneau.
pub fn slot_duration() -> TimeDelta {
    TimeDelta::minutes(SLOT_MINUTES)
}

/// Jour courant dans le fuseau du restaurant.
pub fn today(schedule: &Schedule, now: DateTime<Utc>) -> NaiveDate {
    now.with_timezone(&schedule.timezone).date_naive()
}

/// Vrai si `date` fait partie des 7 jours proposés (aujourd'hui compris).
pub fn is_within_horizon(schedule: &Schedule, date: NaiveDate, now: DateTime<Utc>) -> bool {
    let today = today(schedule, now);
    date >= today && date < today + TimeDelta::days(HORIZON_DAYS)
}

/// Heure de livraison la plus proche possible, sans arrondi.
pub fn earliest_delivery_time(schedule: &Schedule, now: DateTime<Utc>) -> DateTime<Utc> {
    now + schedule.preparation + TimeDelta::minutes(TRAVEL_MINUTES)
}

/// Créneaux disponibles un jour donné, triés. Vide si le jour est hors des 7 jours proposés,
/// si le restaurant est fermé ou s'il est trop tard.
pub fn available_slots(
    schedule: &Schedule,
    date: NaiveDate,
    now: DateTime<Utc>,
) -> Vec<DateTime<Utc>> {
    if !is_within_horizon(schedule, date, now) {
        return Vec::new();
    }
    let earliest = earliest_delivery_time(schedule, now);
    opening_slots(schedule, date)
        .into_iter()
        .filter(|slot| *slot >= earliest)
        .collect()
}

/// Premier créneau disponible dans les 7 jours (livraison « dès que possible »).
pub fn earliest_slot(schedule: &Schedule, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let today = today(schedule, now);
    (0..HORIZON_DAYS)
        .map(|offset| today + TimeDelta::days(offset))
        .find_map(|date| available_slots(schedule, date, now).first().copied())
}

/// Vérifie qu'une heure de livraison demandée est un créneau valide.
///
/// `reference` est l'heure à laquelle la demande a été faite (validation de la commande) ;
/// `tolerance` assouplit le délai minimum pour couvrir le temps entre l'affichage des
/// créneaux et la validation.
pub fn check_requested(
    schedule: &Schedule,
    requested: DateTime<Utc>,
    reference: DateTime<Utc>,
    tolerance: TimeDelta,
) -> Result<(), SlotError> {
    let local = requested.with_timezone(&schedule.timezone);
    let aligned = local.second() == 0
        && local.nanosecond() == 0
        && i64::from(local.minute()) % SLOT_MINUTES == 0;
    if !aligned {
        return Err(SlotError::NotAligned);
    }

    if requested < earliest_delivery_time(schedule, reference) - tolerance {
        return Err(SlotError::TooEarly);
    }

    let date = local.date_naive();
    if !is_within_horizon(schedule, date, reference) {
        return Err(SlotError::TooFar);
    }

    if !opening_slots(schedule, date).contains(&requested) {
        return Err(SlotError::Closed);
    }

    Ok(())
}

/// Tous les créneaux d'un jour selon les horaires, sans tenir compte de l'heure courante.
fn opening_slots(schedule: &Schedule, date: NaiveDate) -> Vec<DateTime<Utc>> {
    let mut slots: Vec<DateTime<Utc>> = schedule
        .periods
        .iter()
        .filter(|period| period.weekday == date.weekday())
        .flat_map(|period| period_slots(schedule, date, period))
        .collect();
    // Deux services qui se chevauchent ne doivent pas produire deux fois le même créneau.
    slots.sort();
    slots.dedup();
    slots
}

/// Créneaux d'un service : de l'ouverture + préparation (arrondie au quart d'heure suivant)
/// jusqu'à la fermeture incluse.
fn period_slots(
    schedule: &Schedule,
    date: NaiveDate,
    period: &OpeningPeriod,
) -> Vec<DateTime<Utc>> {
    let closes_at = date.and_time(period.closes_at);
    let mut local = round_up_to_slot(date.and_time(period.opens_at) + schedule.preparation);
    let mut slots = Vec::new();

    while local <= closes_at {
        // Changement d'heure : une heure locale inexistante (passage à l'heure d'été) est
        // ignorée ; une heure locale ambiguë (passage à l'heure d'hiver) prend la première.
        if let Some(slot) = local.and_local_timezone(schedule.timezone).earliest() {
            slots.push(slot.to_utc());
        }
        local += slot_duration();
    }
    slots
}

/// Arrondit au début de créneau suivant (ou garde l'heure si elle est déjà alignée).
fn round_up_to_slot(local: NaiveDateTime) -> NaiveDateTime {
    let midnight = local.date().and_time(NaiveTime::MIN);
    let seconds = (local - midnight).num_seconds();
    let step = SLOT_MINUTES * 60;
    let rounded = (seconds + step - 1) / step * step;
    midnight + TimeDelta::seconds(rounded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(value: &str) -> NaiveTime {
        NaiveTime::parse_from_str(value, "%H:%M").unwrap()
    }

    fn date(value: &str) -> NaiveDate {
        NaiveDate::parse_from_str(value, "%Y-%m-%d").unwrap()
    }

    fn utc(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value).unwrap().to_utc()
    }

    fn period(weekday: Weekday, opens_at: &str, closes_at: &str) -> OpeningPeriod {
        OpeningPeriod {
            weekday,
            opens_at: time(opens_at),
            closes_at: time(closes_at),
        }
    }

    /// Restaurant à Paris, 20 min de préparation, ouvert du lundi au samedi midi et soir,
    /// fermé le dimanche.
    fn paris_restaurant() -> Schedule {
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
                .flat_map(|day| {
                    [
                        period(*day, "11:30", "14:30"),
                        period(*day, "18:30", "22:30"),
                    ]
                })
                .collect(),
        }
    }

    /// Heures locales (Paris) des créneaux.
    fn local_times(schedule: &Schedule, slots: &[DateTime<Utc>]) -> Vec<String> {
        slots
            .iter()
            .map(|slot| {
                slot.with_timezone(&schedule.timezone)
                    .format("%H:%M")
                    .to_string()
            })
            .collect()
    }

    // Mercredi 18 novembre 2026, 11:00 à Paris (UTC+1).
    const WEDNESDAY_MORNING: &str = "2026-11-18T10:00:00Z";

    #[test]
    fn slots_start_after_preparation_and_end_at_closing_time() {
        let schedule = paris_restaurant();
        let slots = available_slots(&schedule, date("2026-11-18"), utc(WEDNESDAY_MORNING));
        let times = local_times(&schedule, &slots);

        // Midi : 11:30 + 20 min = 11:50, arrondi à 12:00 ; jusqu'à 14:30 inclus.
        assert_eq!(times.first().unwrap(), "12:00");
        assert!(times.contains(&"14:30".to_string()));
        assert!(!times.contains(&"14:45".to_string()));
        // Soir : 18:30 + 20 min = 18:50, arrondi à 19:00 ; jusqu'à 22:30 inclus.
        assert!(!times.contains(&"18:45".to_string()));
        assert!(times.contains(&"19:00".to_string()));
        assert_eq!(times.last().unwrap(), "22:30");
        // 11 créneaux le midi (12:00 → 14:30) et 15 le soir (19:00 → 22:30).
        assert_eq!(slots.len(), 26);
    }

    #[test]
    fn slots_are_fifteen_minutes_apart_and_sorted() {
        let schedule = paris_restaurant();
        let slots = available_slots(&schedule, date("2026-11-18"), utc(WEDNESDAY_MORNING));
        let lunch: Vec<_> = slots.iter().take(11).collect();
        for pair in lunch.windows(2) {
            assert_eq!(*pair[1] - *pair[0], slot_duration());
        }
        assert!(slots.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn no_slot_when_restaurant_is_closed() {
        let schedule = paris_restaurant();
        // Dimanche 22 novembre 2026.
        let slots = available_slots(&schedule, date("2026-11-22"), utc(WEDNESDAY_MORNING));
        assert!(slots.is_empty());
    }

    #[test]
    fn slots_respect_minimum_lead_time() {
        let schedule = paris_restaurant();
        // 12:10 à Paris : au plus tôt 12:10 + 20 + 15 = 12:45.
        let now = utc("2026-11-18T11:10:00Z");
        let slots = available_slots(&schedule, date("2026-11-18"), now);
        assert_eq!(local_times(&schedule, &slots).first().unwrap(), "12:45");
    }

    #[test]
    fn no_slot_left_after_last_service() {
        let schedule = paris_restaurant();
        // 22:00 à Paris : au plus tôt 22:35, après la fermeture (22:30).
        let now = utc("2026-11-18T21:00:00Z");
        assert!(available_slots(&schedule, date("2026-11-18"), now).is_empty());
    }

    #[test]
    fn horizon_is_seven_days_including_today() {
        let schedule = paris_restaurant();
        let now = utc(WEDNESDAY_MORNING);
        assert!(!is_within_horizon(&schedule, date("2026-11-17"), now));
        assert!(is_within_horizon(&schedule, date("2026-11-18"), now));
        assert!(is_within_horizon(&schedule, date("2026-11-24"), now));
        assert!(!is_within_horizon(&schedule, date("2026-11-25"), now));
        assert!(available_slots(&schedule, date("2026-11-25"), now).is_empty());
    }

    #[test]
    fn today_uses_restaurant_timezone() {
        let schedule = paris_restaurant();
        // 23:30 UTC le 17 = 00:30 le 18 à Paris.
        assert_eq!(
            today(&schedule, utc("2026-11-17T23:30:00Z")),
            date("2026-11-18")
        );
    }

    #[test]
    fn overlapping_periods_do_not_duplicate_slots() {
        let mut schedule = paris_restaurant();
        schedule
            .periods
            .push(period(Weekday::Wed, "12:00", "13:00"));
        let slots = available_slots(&schedule, date("2026-11-18"), utc(WEDNESDAY_MORNING));
        assert_eq!(slots.len(), 26);
    }

    #[test]
    fn earliest_slot_is_the_first_available_one() {
        let schedule = paris_restaurant();
        let slot = earliest_slot(&schedule, utc(WEDNESDAY_MORNING)).unwrap();
        assert_eq!(slot, utc("2026-11-18T11:00:00Z")); // 12:00 à Paris
    }

    #[test]
    fn earliest_slot_moves_to_next_open_day() {
        let schedule = paris_restaurant();
        // Samedi 21 novembre, 23:00 à Paris : dimanche fermé, donc lundi 12:00.
        let slot = earliest_slot(&schedule, utc("2026-11-21T22:00:00Z")).unwrap();
        assert_eq!(slot, utc("2026-11-23T11:00:00Z"));
    }

    #[test]
    fn earliest_slot_is_none_when_closed_all_week() {
        let schedule = Schedule {
            periods: Vec::new(),
            ..paris_restaurant()
        };
        assert_eq!(earliest_slot(&schedule, utc(WEDNESDAY_MORNING)), None);
    }

    #[test]
    fn accepts_an_available_slot() {
        let schedule = paris_restaurant();
        let requested = utc("2026-11-18T12:30:00Z"); // 13:30 à Paris
        assert_eq!(
            check_requested(
                &schedule,
                requested,
                utc(WEDNESDAY_MORNING),
                TimeDelta::zero()
            ),
            Ok(())
        );
    }

    #[test]
    fn rejects_a_time_that_is_not_a_slot_start() {
        let schedule = paris_restaurant();
        let requested = utc("2026-11-18T12:10:00Z"); // 13:10 à Paris
        assert_eq!(
            check_requested(
                &schedule,
                requested,
                utc(WEDNESDAY_MORNING),
                TimeDelta::zero()
            ),
            Err(SlotError::NotAligned)
        );
    }

    #[test]
    fn rejects_a_time_too_close() {
        let schedule = paris_restaurant();
        // 12:10 à Paris : 12:30 est trop tôt (au plus tôt 12:45).
        let reference = utc("2026-11-18T11:10:00Z");
        let requested = utc("2026-11-18T11:30:00Z");
        assert_eq!(
            check_requested(&schedule, requested, reference, TimeDelta::zero()),
            Err(SlotError::TooEarly)
        );
    }

    #[test]
    fn tolerance_accepts_a_slot_that_just_expired() {
        let schedule = paris_restaurant();
        // Créneau 12:45 affiché à 12:10, commande validée à 12:13 : au plus tôt 12:48.
        let reference = utc("2026-11-18T11:13:00Z");
        let requested = utc("2026-11-18T11:45:00Z");
        assert_eq!(
            check_requested(&schedule, requested, reference, TimeDelta::zero()),
            Err(SlotError::TooEarly)
        );
        assert_eq!(
            check_requested(&schedule, requested, reference, TimeDelta::minutes(5)),
            Ok(())
        );
    }

    #[test]
    fn rejects_a_time_beyond_seven_days() {
        let schedule = paris_restaurant();
        let requested = utc("2026-11-25T11:00:00Z"); // mercredi suivant, 12:00 à Paris
        assert_eq!(
            check_requested(
                &schedule,
                requested,
                utc(WEDNESDAY_MORNING),
                TimeDelta::zero()
            ),
            Err(SlotError::TooFar)
        );
    }

    #[test]
    fn rejects_a_time_when_restaurant_is_closed() {
        let schedule = paris_restaurant();
        let afternoon = utc("2026-11-18T15:00:00Z"); // 16:00 à Paris, entre les services
        let sunday = utc("2026-11-22T11:00:00Z"); // dimanche 12:00
        let before_preparation = utc("2026-11-18T10:45:00Z"); // 11:45, avant 11:30 + 20 min
        let now = utc(WEDNESDAY_MORNING);
        for requested in [afternoon, sunday] {
            assert_eq!(
                check_requested(&schedule, requested, now, TimeDelta::zero()),
                Err(SlotError::Closed)
            );
        }
        // 11:45 respecte le délai minimum (au plus tôt 11:35), mais le repas ne peut pas
        // être prêt : ouverture à 11:30 + 20 min de préparation = 11:50.
        assert_eq!(
            check_requested(&schedule, before_preparation, now, TimeDelta::zero()),
            Err(SlotError::Closed)
        );
    }

    /// Restaurant ouvert la nuit du changement d'heure (cas limite).
    fn night_restaurant(weekday: Weekday) -> Schedule {
        Schedule {
            timezone: chrono_tz::Europe::Paris,
            preparation: TimeDelta::minutes(15),
            periods: vec![period(weekday, "01:00", "04:00")],
        }
    }

    #[test]
    fn spring_forward_skips_missing_local_times() {
        // Dimanche 29 mars 2026 : à 02:00 il est 03:00, les heures 02:xx n'existent pas.
        let schedule = night_restaurant(Weekday::Sun);
        let now = utc("2026-03-28T12:00:00Z");
        let slots = available_slots(&schedule, date("2026-03-29"), now);
        let times = local_times(&schedule, &slots);
        assert_eq!(
            times,
            [
                "01:15", "01:30", "01:45", "03:00", "03:15", "03:30", "03:45", "04:00"
            ]
        );
    }

    #[test]
    fn fall_back_keeps_each_local_time_once() {
        // Dimanche 25 octobre 2026 : à 03:00 il est 02:00, les heures 02:xx existent deux fois.
        let schedule = night_restaurant(Weekday::Sun);
        let now = utc("2026-10-24T12:00:00Z");
        let slots = available_slots(&schedule, date("2026-10-25"), now);
        let times = local_times(&schedule, &slots);
        assert_eq!(times.len(), 12); // 01:15 → 04:00
        assert_eq!(times.iter().filter(|t| *t == "02:00").count(), 1);
        assert!(slots.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn round_up_keeps_aligned_times() {
        let day = date("2026-11-18");
        assert_eq!(
            round_up_to_slot(day.and_time(time("12:00"))),
            day.and_time(time("12:00"))
        );
        assert_eq!(
            round_up_to_slot(day.and_time(time("12:01"))),
            day.and_time(time("12:15"))
        );
        assert_eq!(
            round_up_to_slot(day.and_time(time("11:50"))),
            day.and_time(time("12:00"))
        );
    }
}
