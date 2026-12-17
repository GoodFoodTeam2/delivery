//! Autorisations du suivi sur carte (SCRUM-135, ENF-05, ENF-06), en fonctions pures.
//!
//! - Seul le livreur affecté à la livraison envoie sa position.
//! - Seul le client de la commande suit la livraison sur la carte. Franchisé et
//!   administrateur : non pour l'instant, la story ne parle que du client (à confirmer).
//!
//! Refus, comme pour la route de statut : `404` pour une livraison que l'utilisateur ne peut
//! pas consulter (on ne révèle pas son existence, y compris à un livreur pour une livraison
//! qui ne lui est pas affectée), `403` pour un rôle qui n'a pas accès à la route.

use crate::auth::{AuthenticatedUser, Role};
use crate::deliveries::model::Delivery;

/// L'utilisateur peut-il envoyer la position du livreur pour cette livraison ?
pub fn can_report_position(user: &AuthenticatedUser, delivery: &Delivery) -> bool {
    user.role == Role::Courier && delivery.courier_id() == Some(user.id.as_str())
}

/// L'utilisateur peut-il suivre cette livraison sur la carte ?
pub fn can_track(user: &AuthenticatedUser, delivery: &Delivery) -> bool {
    user.role == Role::Client && delivery.customer_id == user.id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deliveries::model::Assignment;
    use crate::deliveries::model::tests::delivery;
    use chrono::Utc;

    fn user(role: Role, id: &str) -> AuthenticatedUser {
        AuthenticatedUser {
            id: id.to_string(),
            role,
            restaurant_id: None,
        }
    }

    fn assigned_to(courier_id: &str) -> Delivery {
        let mut delivery = delivery();
        delivery.assignment = Some(Assignment::new(courier_id, Utc::now(), "franchisee-1"));
        delivery
    }

    #[test]
    fn only_the_assigned_courier_reports_a_position() {
        let delivery = assigned_to("courier-1");
        assert!(can_report_position(
            &user(Role::Courier, "courier-1"),
            &delivery
        ));
        assert!(!can_report_position(
            &user(Role::Courier, "courier-2"),
            &delivery
        ));
    }

    #[test]
    fn no_one_reports_a_position_for_an_unassigned_delivery() {
        assert!(!can_report_position(
            &user(Role::Courier, "courier-1"),
            &delivery()
        ));
    }

    #[test]
    fn other_roles_never_report_a_position() {
        let delivery = assigned_to("courier-1");
        // Même identifiant que le livreur affecté, mais pas le rôle livreur.
        for role in [Role::Client, Role::Franchisee, Role::Admin] {
            assert!(!can_report_position(&user(role, "courier-1"), &delivery));
        }
    }

    #[test]
    fn only_the_customer_of_the_order_tracks_the_delivery() {
        let delivery = assigned_to("courier-1");
        assert!(can_track(&user(Role::Client, "customer-1"), &delivery));
        assert!(!can_track(&user(Role::Client, "customer-2"), &delivery));
    }

    #[test]
    fn other_roles_do_not_track_the_delivery() {
        let delivery = assigned_to("courier-1");
        for (role, id) in [
            (Role::Courier, "courier-1"),
            (Role::Franchisee, "franchisee-1"),
            (Role::Admin, "admin-1"),
            // Même identifiant que le client, mais pas le rôle client.
            (Role::Admin, "customer-1"),
        ] {
            assert!(!can_track(&user(role, id), &delivery));
        }
    }
}
