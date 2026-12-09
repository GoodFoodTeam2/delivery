//! Logistique, en fonctions pures : retards, affectation d'un livreur par le franchisé et
//! filtres de la liste des livraisons d'un restaurant (SCRUM-105) ; réservation d'une
//! livraison par le livreur lui-même (parcours livreur).

use chrono::{DateTime, TimeDelta, Utc};

use crate::deliveries::model::{Delivery, from_bson};
use crate::deliveries::status::DeliveryStatus;
use crate::slots::rules::SLOT_MINUTES;

/// Statuts d'une livraison qui doit encore partir ou arriver : seules celles-ci peuvent être
/// en retard au moment présent.
pub const ACTIVE_STATUSES: [DeliveryStatus; 4] = [
    DeliveryStatus::Scheduled,
    DeliveryStatus::Preparing,
    DeliveryStatus::Ready,
    DeliveryStatus::InDelivery,
];

/// Statuts dans lesquels le franchisé peut affecter (ou retirer) un livreur : la commande est
/// payée et le livreur n'est pas encore parti.
pub const ASSIGNABLE_STATUSES: [DeliveryStatus; 3] = [
    DeliveryStatus::Scheduled,
    DeliveryStatus::Preparing,
    DeliveryStatus::Ready,
];

/// Taille de page par défaut et maximale de la liste (comme la Commande).
pub const DEFAULT_PAGE_SIZE: u32 = 20;
pub const MAX_PAGE_SIZE: u32 = 100;

/// Fin du créneau de livraison qui commence à `scheduled_at` (créneaux de 15 minutes).
pub fn slot_end(scheduled_at: DateTime<Utc>) -> DateTime<Utc> {
    scheduled_at + TimeDelta::minutes(SLOT_MINUTES)
}

/// Une livraison encore active est en retard si son créneau est dépassé à `now`.
/// Utilisé pour filtrer en base les livraisons en retard : `scheduledAt` avant cette heure.
pub fn late_if_scheduled_before(now: DateTime<Utc>) -> DateTime<Utc> {
    now - TimeDelta::minutes(SLOT_MINUTES)
}

/// Retard d'une livraison à `now`, ou `None` si elle est à l'heure.
///
/// - Planifiée, en préparation, prête ou en cours : en retard dès que la fin de son créneau est
///   passée (retard qui grandit tant qu'elle n'est pas livrée).
/// - Livrée : en retard si elle a été livrée après la fin de son créneau (retard figé).
/// - En attente de paiement, en échec ou annulée : pas de retard (l'échec a sa raison).
pub fn delay(delivery: &Delivery, now: DateTime<Utc>) -> Option<TimeDelta> {
    let reference = match delivery.status {
        DeliveryStatus::Scheduled
        | DeliveryStatus::Preparing
        | DeliveryStatus::Ready
        | DeliveryStatus::InDelivery => now,
        DeliveryStatus::Delivered => delivery.reached_at(DeliveryStatus::Delivered)?,
        DeliveryStatus::PendingPayment | DeliveryStatus::Failed | DeliveryStatus::Cancelled => {
            return None;
        }
    };
    let end = slot_end(from_bson(delivery.scheduled_at));
    (reference > end).then(|| reference - end)
}

/// Retard en minutes entamées (30 secondes de retard comptent pour 1 minute).
pub fn delay_minutes(delay: TimeDelta) -> i64 {
    (delay.num_seconds() + 59) / 60
}

/// Le franchisé peut-il affecter ou retirer un livreur dans ce statut ?
pub fn is_assignable(status: DeliveryStatus) -> bool {
    ASSIGNABLE_STATUSES.contains(&status)
}

/// Une livraison ne part qu'avec un livreur affecté (règle « livreur sur la route ? » de
/// l'Event Storming) : sans lui, elle ne pourrait plus être affectée une fois en cours.
pub fn can_depart(delivery: &Delivery) -> bool {
    delivery.assignment.is_some()
}

/// Filtres de la liste des livraisons d'un restaurant, déjà validés.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListFilter {
    /// Statuts recherchés ; vide : tous.
    pub statuses: Vec<DeliveryStatus>,
    /// Créneaux qui commencent à partir de cette heure (incluse).
    pub from: Option<DateTime<Utc>>,
    /// Créneaux qui commencent avant cette heure (exclue).
    pub to: Option<DateTime<Utc>>,
    /// `Some(true)` : seulement les livraisons affectées ; `Some(false)` : seulement celles à
    /// affecter.
    pub assigned: Option<bool>,
    /// Seulement les livraisons actives dont le créneau est dépassé.
    pub late: bool,
    /// Page, à partir de 1.
    pub page: u32,
    pub limit: u32,
}

/// Paramètres de la liste refusés.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ListFilterError {
    #[error("la page doit être supérieure ou égale à 1")]
    InvalidPage,
    #[error("la taille de page doit être comprise entre 1 et {MAX_PAGE_SIZE}")]
    InvalidLimit,
    #[error("le début de la période (from) doit précéder sa fin (to)")]
    InvalidPeriod,
}

/// Vérifie la pagination d'une liste : page à partir de 1, taille de 1 à `MAX_PAGE_SIZE`.
pub fn check_pagination(page: u32, limit: u32) -> Result<(), ListFilterError> {
    if page < 1 {
        return Err(ListFilterError::InvalidPage);
    }
    if !(1..=MAX_PAGE_SIZE).contains(&limit) {
        return Err(ListFilterError::InvalidLimit);
    }
    Ok(())
}

/// Nombre de livraisons à sauter pour atteindre la page `page` (à partir de 1).
pub fn skip(page: u32, limit: u32) -> u64 {
    u64::from(page.saturating_sub(1)) * u64::from(limit)
}

impl ListFilter {
    /// Vérifie la pagination et la période.
    pub fn validate(self) -> Result<Self, ListFilterError> {
        check_pagination(self.page, self.limit)?;
        if let (Some(from), Some(to)) = (self.from, self.to)
            && from >= to
        {
            return Err(ListFilterError::InvalidPeriod);
        }
        Ok(self)
    }

    /// Statuts à chercher en base. Pour les retards, seulement les statuts actifs (parmi
    /// ceux demandés, s'il y en a) ; `None` : pas de filtre sur le statut.
    pub fn statuses_to_match(&self) -> Option<Vec<DeliveryStatus>> {
        if self.late {
            let active = ACTIVE_STATUSES
                .into_iter()
                .filter(|status| self.statuses.is_empty() || self.statuses.contains(status))
                .collect();
            Some(active)
        } else if self.statuses.is_empty() {
            None
        } else {
            Some(self.statuses.clone())
        }
    }

    /// Fin (exclue) de la période de `scheduledAt` à chercher : `to`, avancée à
    /// `now - 15 min` pour les retards.
    pub fn scheduled_before(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        if self.late {
            let late_limit = late_if_scheduled_before(now);
            Some(self.to.map_or(late_limit, |to| to.min(late_limit)))
        } else {
            self.to
        }
    }

    /// Nombre de livraisons à sauter pour atteindre la page.
    pub fn skip(&self) -> u64 {
        skip(self.page, self.limit)
    }
}

/// Ce que donne la réservation d'une livraison par un livreur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimDecision {
    /// Commande prête et sans livreur : elle lui revient.
    Claim,
    /// Déjà affectée à ce livreur (requête répétée) : rien à faire.
    AlreadyClaimed,
    /// Affectée à un autre livreur (réservée juste avant, ou affectée par le franchisé).
    TakenByAnother,
    /// Pas disponible dans ce statut : seule une commande prête se réserve.
    NotAvailable(DeliveryStatus),
}

/// Réservation de `delivery` par le livreur `courier_id` (règle « commande disponible ? » de
/// l'Event Storming) : commande prête (`ready`) et affectée à personne.
pub fn claim_decision(delivery: &Delivery, courier_id: &str) -> ClaimDecision {
    match delivery.courier_id() {
        Some(current) if current == courier_id => ClaimDecision::AlreadyClaimed,
        Some(_) => ClaimDecision::TakenByAnother,
        None if delivery.status == DeliveryStatus::Ready => ClaimDecision::Claim,
        None => ClaimDecision::NotAvailable(delivery.status),
    }
}

/// Ce que donne le désistement d'un livreur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseDecision {
    /// Il n'est pas parti : la livraison redevient à affecter.
    Release,
    /// La livraison ne lui est pas affectée.
    NotAssignedToCourier,
    /// Déjà partie ou terminée : trop tard pour se désister.
    TooLate(DeliveryStatus),
}

/// Désistement du livreur `courier_id` : possible tant qu'il n'est pas parti, comme le
/// retrait par le franchisé (`ASSIGNABLE_STATUSES`).
pub fn release_decision(delivery: &Delivery, courier_id: &str) -> ReleaseDecision {
    if delivery.courier_id() != Some(courier_id) {
        ReleaseDecision::NotAssignedToCourier
    } else if is_assignable(delivery.status) {
        ReleaseDecision::Release
    } else {
        ReleaseDecision::TooLate(delivery.status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deliveries::model::tests::delivery;
    use crate::deliveries::model::{Assignment, StatusChange, to_bson};

    fn utc(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value).unwrap().to_utc()
    }

    /// Livraison de test (créneau 11:00–11:15 UTC) au statut donné.
    fn with_status(status: DeliveryStatus) -> Delivery {
        let mut delivery = delivery();
        delivery.status = status;
        delivery
    }

    fn filter() -> ListFilter {
        ListFilter {
            statuses: Vec::new(),
            from: None,
            to: None,
            assigned: None,
            late: false,
            page: 1,
            limit: DEFAULT_PAGE_SIZE,
        }
    }

    #[test]
    fn active_delivery_is_late_once_its_slot_is_over() {
        for status in ACTIVE_STATUSES {
            let delivery = with_status(status);
            assert_eq!(delay(&delivery, utc("2026-11-18T11:10:00Z")), None);
            assert_eq!(delay(&delivery, utc("2026-11-18T11:15:00Z")), None);
            assert_eq!(
                delay(&delivery, utc("2026-11-18T11:40:00Z")),
                Some(TimeDelta::minutes(25)),
                "{status:?}"
            );
        }
    }

    #[test]
    fn delivered_delivery_keeps_the_delay_it_was_delivered_with() {
        let mut delivery = with_status(DeliveryStatus::Delivered);
        delivery.status_history.push(StatusChange::by_user(
            DeliveryStatus::Delivered,
            utc("2026-11-18T11:22:00Z"),
            "courier-1",
            None,
        ));
        // Le retard ne grandit plus une fois livrée.
        assert_eq!(
            delay(&delivery, utc("2026-11-18T18:00:00Z")),
            Some(TimeDelta::minutes(7))
        );

        let mut on_time = with_status(DeliveryStatus::Delivered);
        on_time.status_history.push(StatusChange::by_user(
            DeliveryStatus::Delivered,
            utc("2026-11-18T11:12:00Z"),
            "courier-1",
            None,
        ));
        assert_eq!(delay(&on_time, utc("2026-11-18T18:00:00Z")), None);
    }

    #[test]
    fn unpaid_failed_or_cancelled_delivery_is_never_late() {
        for status in [
            DeliveryStatus::PendingPayment,
            DeliveryStatus::Failed,
            DeliveryStatus::Cancelled,
        ] {
            assert_eq!(
                delay(&with_status(status), utc("2026-11-19T11:00:00Z")),
                None
            );
        }
    }

    #[test]
    fn delay_counts_started_minutes() {
        assert_eq!(delay_minutes(TimeDelta::seconds(30)), 1);
        assert_eq!(delay_minutes(TimeDelta::seconds(60)), 1);
        assert_eq!(delay_minutes(TimeDelta::seconds(61)), 2);
        assert_eq!(delay_minutes(TimeDelta::minutes(25)), 25);
    }

    #[test]
    fn courier_is_assigned_only_before_departure() {
        assert!(is_assignable(DeliveryStatus::Scheduled));
        assert!(is_assignable(DeliveryStatus::Preparing));
        assert!(is_assignable(DeliveryStatus::Ready));
        for status in [
            DeliveryStatus::PendingPayment,
            DeliveryStatus::InDelivery,
            DeliveryStatus::Delivered,
            DeliveryStatus::Failed,
            DeliveryStatus::Cancelled,
        ] {
            assert!(!is_assignable(status), "{status:?}");
        }
    }

    fn assigned(mut delivery: Delivery, courier_id: &str) -> Delivery {
        delivery.assignment = Some(Assignment {
            courier_id: courier_id.to_string(),
            assigned_at: to_bson(utc("2026-11-18T10:30:00Z")),
            assigned_by: courier_id.to_string(),
        });
        delivery
    }

    #[test]
    fn courier_claims_only_a_ready_delivery_without_courier() {
        let ready = with_status(DeliveryStatus::Ready);
        assert_eq!(claim_decision(&ready, "courier-1"), ClaimDecision::Claim);
        for status in [
            DeliveryStatus::PendingPayment,
            DeliveryStatus::Scheduled,
            DeliveryStatus::Preparing,
            DeliveryStatus::InDelivery,
            DeliveryStatus::Delivered,
            DeliveryStatus::Failed,
            DeliveryStatus::Cancelled,
        ] {
            assert_eq!(
                claim_decision(&with_status(status), "courier-1"),
                ClaimDecision::NotAvailable(status)
            );
        }
    }

    #[test]
    fn claim_is_idempotent_and_first_courier_wins() {
        let claimed = assigned(with_status(DeliveryStatus::Ready), "courier-1");
        assert_eq!(
            claim_decision(&claimed, "courier-1"),
            ClaimDecision::AlreadyClaimed
        );
        assert_eq!(
            claim_decision(&claimed, "courier-2"),
            ClaimDecision::TakenByAnother
        );
        // Affectée par le franchisé avant d'être prête : pas disponible pour un autre.
        let assigned_early = assigned(with_status(DeliveryStatus::Preparing), "courier-1");
        assert_eq!(
            claim_decision(&assigned_early, "courier-2"),
            ClaimDecision::TakenByAnother
        );
    }

    #[test]
    fn courier_releases_own_delivery_before_departure() {
        for status in ASSIGNABLE_STATUSES {
            let delivery = assigned(with_status(status), "courier-1");
            assert_eq!(
                release_decision(&delivery, "courier-1"),
                ReleaseDecision::Release
            );
            assert_eq!(
                release_decision(&delivery, "courier-2"),
                ReleaseDecision::NotAssignedToCourier
            );
        }
        assert_eq!(
            release_decision(&with_status(DeliveryStatus::Ready), "courier-1"),
            ReleaseDecision::NotAssignedToCourier
        );
        for status in [
            DeliveryStatus::InDelivery,
            DeliveryStatus::Delivered,
            DeliveryStatus::Failed,
        ] {
            let delivery = assigned(with_status(status), "courier-1");
            assert_eq!(
                release_decision(&delivery, "courier-1"),
                ReleaseDecision::TooLate(status)
            );
        }
    }

    #[test]
    fn pagination_is_checked() {
        assert_eq!(check_pagination(1, DEFAULT_PAGE_SIZE), Ok(()));
        assert_eq!(check_pagination(0, 10), Err(ListFilterError::InvalidPage));
        assert_eq!(
            check_pagination(1, MAX_PAGE_SIZE + 1),
            Err(ListFilterError::InvalidLimit)
        );
        assert_eq!(skip(3, 20), 40);
    }

    #[test]
    fn delivery_departs_only_with_a_courier() {
        let mut delivery = with_status(DeliveryStatus::Preparing);
        assert!(!can_depart(&delivery));
        delivery.assignment = Some(Assignment {
            courier_id: "courier-1".to_string(),
            assigned_at: to_bson(utc("2026-11-18T10:30:00Z")),
            assigned_by: "franchisee-1".to_string(),
        });
        assert!(can_depart(&delivery));
    }

    #[test]
    fn list_filter_checks_pagination_and_period() {
        assert!(filter().validate().is_ok());
        assert_eq!(
            ListFilter {
                page: 0,
                ..filter()
            }
            .validate(),
            Err(ListFilterError::InvalidPage)
        );
        for limit in [0, MAX_PAGE_SIZE + 1] {
            assert_eq!(
                ListFilter { limit, ..filter() }.validate(),
                Err(ListFilterError::InvalidLimit)
            );
        }
        let at = utc("2026-11-18T11:00:00Z");
        assert_eq!(
            ListFilter {
                from: Some(at),
                to: Some(at),
                ..filter()
            }
            .validate(),
            Err(ListFilterError::InvalidPeriod)
        );
    }

    #[test]
    fn late_filter_keeps_active_statuses_and_past_slots() {
        let now = utc("2026-11-18T12:00:00Z");
        let late = ListFilter {
            late: true,
            ..filter()
        };
        assert_eq!(late.statuses_to_match(), Some(ACTIVE_STATUSES.to_vec()));
        assert_eq!(
            late.scheduled_before(now),
            Some(utc("2026-11-18T11:45:00Z"))
        );

        // Avec des statuts demandés : seulement les actifs parmi eux.
        let late_failed_or_preparing = ListFilter {
            statuses: vec![DeliveryStatus::Failed, DeliveryStatus::Preparing],
            late: true,
            ..filter()
        };
        assert_eq!(
            late_failed_or_preparing.statuses_to_match(),
            Some(vec![DeliveryStatus::Preparing])
        );

        // La fin de période la plus proche l'emporte.
        let earlier = utc("2026-11-18T11:30:00Z");
        let late_before = ListFilter {
            to: Some(earlier),
            late: true,
            ..filter()
        };
        assert_eq!(late_before.scheduled_before(now), Some(earlier));
    }

    #[test]
    fn list_filter_without_late_keeps_requested_values() {
        let now = utc("2026-11-18T12:00:00Z");
        assert_eq!(filter().statuses_to_match(), None);
        assert_eq!(filter().scheduled_before(now), None);
        let failed = ListFilter {
            statuses: vec![DeliveryStatus::Failed],
            to: Some(now),
            ..filter()
        };
        assert_eq!(
            failed.statuses_to_match(),
            Some(vec![DeliveryStatus::Failed])
        );
        assert_eq!(failed.scheduled_before(now), Some(now));
    }

    #[test]
    fn skip_reaches_the_requested_page() {
        assert_eq!(filter().skip(), 0);
        assert_eq!(
            ListFilter {
                page: 3,
                limit: 50,
                ..filter()
            }
            .skip(),
            100
        );
    }
}
