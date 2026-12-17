//! Statuts d'une livraison et transitions autorisées (SCRUM-103, SCRUM-104).
//!
//! ```text
//! pending_payment ─paid─▶ scheduled ─▶ preparing ─▶ ready ─▶ in_delivery ─▶ delivered
//!        │                    │             │                       └──────▶ failed
//!        └──── cancelled ◀────┴─────────────┘
//! ```
//!
//! - Événements de la Commande : `paid` (planifiée), `preparing` (en préparation),
//!   `completed` (préparation terminée : commande prête), `cancelled` (annulée, impossible
//!   une fois la commande prête, comme dans la Commande).
//! - Route de statut (`POST /v1/deliveries/{id}/status`) : en préparation, en cours (depuis
//!   `ready` seulement), livrée, échec.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::events::order_events::OrderStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    /// Commande validée, paiement pas encore accepté.
    PendingPayment,
    /// Commande payée : livraison planifiée sur le créneau choisi.
    Scheduled,
    /// Commande en préparation au restaurant.
    Preparing,
    /// Commande prête au restaurant : elle attend son livreur (récupérable).
    Ready,
    /// Commande récupérée, livreur en route.
    InDelivery,
    /// Commande remise au client.
    Delivered,
    /// Livraison impossible (client absent, adresse introuvable…).
    Failed,
    /// Commande annulée : pas de livraison.
    Cancelled,
}

impl DeliveryStatus {
    /// Valeur stockée en base et utilisée dans les filtres.
    pub fn as_str(self) -> &'static str {
        match self {
            DeliveryStatus::PendingPayment => "pending_payment",
            DeliveryStatus::Scheduled => "scheduled",
            DeliveryStatus::Preparing => "preparing",
            DeliveryStatus::Ready => "ready",
            DeliveryStatus::InDelivery => "in_delivery",
            DeliveryStatus::Delivered => "delivered",
            DeliveryStatus::Failed => "failed",
            DeliveryStatus::Cancelled => "cancelled",
        }
    }

    /// Statut de livraison correspondant à un nouveau statut de commande, s'il y en a un.
    /// `completed` : le franchisé a terminé la préparation, la commande est prête.
    pub fn for_order_status(order_status: OrderStatus) -> Option<DeliveryStatus> {
        match order_status {
            OrderStatus::Paid => Some(DeliveryStatus::Scheduled),
            OrderStatus::Preparing => Some(DeliveryStatus::Preparing),
            OrderStatus::Completed => Some(DeliveryStatus::Ready),
            OrderStatus::Cancelled => Some(DeliveryStatus::Cancelled),
            OrderStatus::Created | OrderStatus::Unknown => None,
        }
    }

    /// Transition autorisée ? Une commande ne part qu'une fois prête (`ready`).
    /// `scheduled → ready` couvre un événement `preparing` reçu après `completed` (message
    /// remis en file) : la livraison ne reste pas bloquée en préparation.
    pub fn can_become(self, next: DeliveryStatus) -> bool {
        use DeliveryStatus::*;
        matches!(
            (self, next),
            (PendingPayment, Scheduled)
                | (PendingPayment, Cancelled)
                | (Scheduled, Preparing)
                | (Scheduled, Ready)
                | (Scheduled, Cancelled)
                | (Preparing, Ready)
                | (Preparing, Cancelled)
                | (Ready, InDelivery)
                | (InDelivery, Delivered)
                | (InDelivery, Failed)
        )
    }

    /// État final : plus aucune transition possible.
    pub fn is_final(self) -> bool {
        matches!(
            self,
            DeliveryStatus::Delivered | DeliveryStatus::Failed | DeliveryStatus::Cancelled
        )
    }
}

/// Statuts qu'un livreur, un franchisé ou un administrateur peut donner à une livraison par
/// la route de statut. La planification et l'annulation viennent de la Commande.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ManualStatus {
    Preparing,
    InDelivery,
    Delivered,
    Failed,
}

impl From<ManualStatus> for DeliveryStatus {
    fn from(status: ManualStatus) -> Self {
        match status {
            ManualStatus::Preparing => DeliveryStatus::Preparing,
            ManualStatus::InDelivery => DeliveryStatus::InDelivery,
            ManualStatus::Delivered => DeliveryStatus::Delivered,
            ManualStatus::Failed => DeliveryStatus::Failed,
        }
    }
}

/// Ce qu'il faut faire d'une livraison pour un changement de statut demandé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    /// Passer au nouveau statut.
    Apply(DeliveryStatus),
    /// Déjà dans ce statut (message rejoué, requête répétée) : rien à faire.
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
        Some(next) => to(current, next),
    }
}

/// Décide de la transition d'une livraison demandée par la route de statut.
pub fn manual_transition(current: DeliveryStatus, target: ManualStatus) -> Transition {
    to(current, target.into())
}

fn to(current: DeliveryStatus, next: DeliveryStatus) -> Transition {
    if next == current {
        Transition::AlreadyDone
    } else if current.can_become(next) {
        Transition::Apply(next)
    } else {
        Transition::NotAllowed {
            from: current,
            to: next,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [DeliveryStatus; 8] = [
        DeliveryStatus::PendingPayment,
        DeliveryStatus::Scheduled,
        DeliveryStatus::Preparing,
        DeliveryStatus::Ready,
        DeliveryStatus::InDelivery,
        DeliveryStatus::Delivered,
        DeliveryStatus::Failed,
        DeliveryStatus::Cancelled,
    ];

    #[test]
    fn payment_schedules_the_delivery() {
        assert_eq!(
            transition(DeliveryStatus::PendingPayment, OrderStatus::Paid),
            Transition::Apply(DeliveryStatus::Scheduled)
        );
    }

    #[test]
    fn order_preparation_starts_delivery_preparation() {
        assert_eq!(
            transition(DeliveryStatus::Scheduled, OrderStatus::Preparing),
            Transition::Apply(DeliveryStatus::Preparing)
        );
    }

    #[test]
    fn completed_order_makes_the_delivery_ready() {
        assert_eq!(
            transition(DeliveryStatus::Preparing, OrderStatus::Completed),
            Transition::Apply(DeliveryStatus::Ready)
        );
        assert_eq!(
            transition(DeliveryStatus::Ready, OrderStatus::Completed),
            Transition::AlreadyDone
        );
        // Événement `preparing` remis en file et reçu après `completed`.
        assert_eq!(
            transition(DeliveryStatus::Scheduled, OrderStatus::Completed),
            Transition::Apply(DeliveryStatus::Ready)
        );
        assert_eq!(
            transition(DeliveryStatus::Ready, OrderStatus::Preparing),
            Transition::NotAllowed {
                from: DeliveryStatus::Ready,
                to: DeliveryStatus::Preparing
            }
        );
    }

    #[test]
    fn completed_order_cannot_be_ready_before_payment_or_after_departure() {
        for current in [
            DeliveryStatus::PendingPayment,
            DeliveryStatus::InDelivery,
            DeliveryStatus::Cancelled,
        ] {
            assert!(matches!(
                transition(current, OrderStatus::Completed),
                Transition::NotAllowed { .. }
            ));
        }
    }

    #[test]
    fn cancellation_is_allowed_until_the_courier_leaves() {
        for current in [
            DeliveryStatus::PendingPayment,
            DeliveryStatus::Scheduled,
            DeliveryStatus::Preparing,
        ] {
            assert_eq!(
                transition(current, OrderStatus::Cancelled),
                Transition::Apply(DeliveryStatus::Cancelled)
            );
        }
        for current in [DeliveryStatus::Ready, DeliveryStatus::InDelivery] {
            assert_eq!(
                transition(current, OrderStatus::Cancelled),
                Transition::NotAllowed {
                    from: current,
                    to: DeliveryStatus::Cancelled
                }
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
            transition(DeliveryStatus::Preparing, OrderStatus::Preparing),
            Transition::AlreadyDone
        );
        assert_eq!(
            transition(DeliveryStatus::Cancelled, OrderStatus::Cancelled),
            Transition::AlreadyDone
        );
    }

    #[test]
    fn other_order_statuses_are_ignored() {
        for status in [OrderStatus::Created, OrderStatus::Unknown] {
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
    fn late_preparation_event_does_not_go_back() {
        assert_eq!(
            transition(DeliveryStatus::InDelivery, OrderStatus::Preparing),
            Transition::NotAllowed {
                from: DeliveryStatus::InDelivery,
                to: DeliveryStatus::Preparing
            }
        );
    }

    #[test]
    fn full_round_through_the_status_route() {
        let steps = [
            (DeliveryStatus::Scheduled, ManualStatus::Preparing),
            (DeliveryStatus::Ready, ManualStatus::InDelivery),
            (DeliveryStatus::InDelivery, ManualStatus::Delivered),
        ];
        for (current, target) in steps {
            assert_eq!(
                manual_transition(current, target),
                Transition::Apply(target.into())
            );
        }
        assert_eq!(
            manual_transition(DeliveryStatus::InDelivery, ManualStatus::Failed),
            Transition::Apply(DeliveryStatus::Failed)
        );
    }

    #[test]
    fn status_route_cannot_skip_steps_or_leave_final_states() {
        let refused = [
            (DeliveryStatus::PendingPayment, ManualStatus::Preparing),
            (DeliveryStatus::Scheduled, ManualStatus::InDelivery),
            (DeliveryStatus::Preparing, ManualStatus::InDelivery),
            (DeliveryStatus::Ready, ManualStatus::Preparing),
            (DeliveryStatus::Scheduled, ManualStatus::Delivered),
            (DeliveryStatus::Preparing, ManualStatus::Failed),
            (DeliveryStatus::Delivered, ManualStatus::Failed),
            (DeliveryStatus::Failed, ManualStatus::Delivered),
            (DeliveryStatus::Cancelled, ManualStatus::Preparing),
        ];
        for (current, target) in refused {
            assert!(
                matches!(
                    manual_transition(current, target),
                    Transition::NotAllowed { .. }
                ),
                "{current:?} → {target:?} devrait être refusée"
            );
        }
    }

    #[test]
    fn repeated_status_request_does_nothing() {
        assert_eq!(
            manual_transition(DeliveryStatus::Delivered, ManualStatus::Delivered),
            Transition::AlreadyDone
        );
    }

    #[test]
    fn final_states_have_no_way_out() {
        for current in ALL.into_iter().filter(|status| status.is_final()) {
            for next in ALL {
                assert!(!current.can_become(next), "{current:?} → {next:?}");
            }
        }
        assert_eq!(
            ALL.into_iter().filter(|status| status.is_final()).count(),
            3
        );
    }

    #[test]
    fn stored_value_matches_serialization() {
        for status in ALL {
            assert_eq!(
                serde_json::to_value(status).unwrap(),
                serde_json::Value::from(status.as_str())
            );
        }
    }

    #[test]
    fn manual_status_rejects_statuses_owned_by_the_order() {
        for value in [
            "scheduled",
            "ready",
            "cancelled",
            "pending_payment",
            "inconnu",
        ] {
            assert!(serde_json::from_value::<ManualStatus>(value.into()).is_err());
        }
        assert_eq!(
            serde_json::from_value::<ManualStatus>("in_delivery".into()).unwrap(),
            ManualStatus::InDelivery
        );
    }
}
