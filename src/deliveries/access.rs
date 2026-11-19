//! Autorisations sur les livraisons (ENF-06), en fonctions pures.
//!
//! **Provisoire** : le jeton ne porte pas encore le restaurant d'un franchisé ni l'affectation
//! d'un livreur. Le filtrage par restaurant et par livreur arrive avec SCRUM-105.

use crate::auth::{AuthenticatedUser, Role};
use crate::deliveries::model::Delivery;

/// Un client ne voit que ses livraisons ; les autres rôles voient toutes les livraisons.
pub fn can_read(user: &AuthenticatedUser, delivery: &Delivery) -> bool {
    match user.role {
        Role::Client => delivery.customer_id == user.id,
        Role::Courier | Role::Franchisee | Role::Admin => true,
    }
}

/// Seuls le livreur, le franchisé et l'administrateur font avancer une livraison.
pub fn can_change_status(user: &AuthenticatedUser) -> bool {
    matches!(user.role, Role::Courier | Role::Franchisee | Role::Admin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deliveries::model::tests::delivery;

    fn user(role: Role, id: &str) -> AuthenticatedUser {
        AuthenticatedUser {
            id: id.to_string(),
            role,
        }
    }

    #[test]
    fn client_reads_only_own_deliveries() {
        let delivery = delivery();
        assert!(can_read(&user(Role::Client, "customer-1"), &delivery));
        assert!(!can_read(&user(Role::Client, "customer-2"), &delivery));
    }

    #[test]
    fn staff_reads_every_delivery() {
        for role in [Role::Courier, Role::Franchisee, Role::Admin] {
            assert!(can_read(&user(role, "someone"), &delivery()));
        }
    }

    #[test]
    fn client_cannot_change_status() {
        assert!(!can_change_status(&user(Role::Client, "customer-1")));
        for role in [Role::Courier, Role::Franchisee, Role::Admin] {
            assert!(can_change_status(&user(role, "someone")));
        }
    }
}
