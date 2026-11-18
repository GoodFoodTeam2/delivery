//! Statuts d'une livraison et transitions autorisées (SCRUM-103). Les états de la tournée
//! (en préparation, en cours, livrée, échec) arrivent avec SCRUM-104.

use serde::{Deserialize, Serialize};

use crate::events::order_events::OrderStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    /// Commande validée, paiement pas encore accepté.
    PendingPayment,
    /// Commande payée : livraison planifiée sur le créneau choisi.
    Scheduled,
    /// Commande annulée : pas de livraison.
    Cancelled,
}

impl DeliveryStatus {
    /// Valeur stockée en base et utilisée dans les filtres.
    pub fn as_str(self) -> &'static str {
        match self {
            DeliveryStatus::PendingPayment => "pending_payment",
            DeliveryStatus::Scheduled => "scheduled",
            DeliveryStatus::Cancelled => "cancelled",
        }
    }

    /// Statut de livraison correspondant à un nouveau statut de commande, s'il y en a un.
    /// Les autres statuts de commande (préparation, terminée) concernent SCRUM-104.
    pub fn for_order_status(order_status: OrderStatus) -> Option<DeliveryStatus> {
        match order_status {
            OrderStatus::Paid => Some(DeliveryStatus::Scheduled),
            OrderStatus::Cancelled => Some(DeliveryStatus::Cancelled),
            OrderStatus::Created
            | OrderStatus::Preparing
            | OrderStatus::Completed
            | OrderStatus::Unknown => None,
        }
    }

    pub fn can_become(self, next: DeliveryStatus) -> bool {
        matches!(
            (self, next),
            (DeliveryStatus::PendingPayment, DeliveryStatus::Scheduled)
                | (DeliveryStatus::PendingPayment, DeliveryStatus::Cancelled)
                | (DeliveryStatus::Scheduled, DeliveryStatus::Cancelled)
        )
    }
}

/// Ce qu'il faut faire d'une livraison quand le statut de sa commande change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    /// Passer au nouveau statut.
    Apply(DeliveryStatus),
    /// Déjà dans ce statut (message rejoué) : rien à faire.
    AlreadyDone,
    /// Statut de commande sans effet sur la livraison.
    Ignored,
    /// Transition interdite (ex. une livraison annulée ne peut pas être planifiée).
    NotAllowed {
        from: DeliveryStatus,
        to: DeliveryStatus,
    },
}

/// Décide de la transition d'une livraison quand sa commande passe à `order_status`.
pub fn transition(current: DeliveryStatus, order_status: OrderStatus) -> Transition {
    match DeliveryStatus::for_order_status(order_status) {
        None => Transition::Ignored,
        Some(next) if next == current => Transition::AlreadyDone,
        Some(next) if current.can_become(next) => Transition::Apply(next),
        Some(next) => Transition::NotAllowed {
            from: current,
            to: next,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payment_schedules_the_delivery() {
        assert_eq!(
            transition(DeliveryStatus::PendingPayment, OrderStatus::Paid),
            Transition::Apply(DeliveryStatus::Scheduled)
        );
    }

    #[test]
    fn cancellation_cancels_pending_or_scheduled_delivery() {
        for current in [DeliveryStatus::PendingPayment, DeliveryStatus::Scheduled] {
            assert_eq!(
                transition(current, OrderStatus::Cancelled),
                Transition::Apply(DeliveryStatus::Cancelled)
            );
        }
    }

    #[test]
    fn replayed_status_change_does_nothing() {
        assert_eq!(
            transition(DeliveryStatus::Scheduled, OrderStatus::Paid),
            Transition::AlreadyDone
        );
        assert_eq!(
            transition(DeliveryStatus::Cancelled, OrderStatus::Cancelled),
            Transition::AlreadyDone
        );
    }

    #[test]
    fn other_order_statuses_are_ignored() {
        for status in [
            OrderStatus::Created,
            OrderStatus::Preparing,
            OrderStatus::Completed,
            OrderStatus::Unknown,
        ] {
            assert_eq!(
                transition(DeliveryStatus::Scheduled, status),
                Transition::Ignored
            );
        }
    }

    #[test]
    fn cancelled_delivery_cannot_be_scheduled() {
        assert_eq!(
            transition(DeliveryStatus::Cancelled, OrderStatus::Paid),
            Transition::NotAllowed {
                from: DeliveryStatus::Cancelled,
                to: DeliveryStatus::Scheduled
            }
        );
    }

    #[test]
    fn stored_value_matches_serialization() {
        for status in [
            DeliveryStatus::PendingPayment,
            DeliveryStatus::Scheduled,
            DeliveryStatus::Cancelled,
        ] {
            assert_eq!(
                serde_json::to_value(status).unwrap(),
                serde_json::Value::from(status.as_str())
            );
        }
    }
}
