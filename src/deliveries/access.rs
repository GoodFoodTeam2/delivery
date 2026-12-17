//! Autorisations sur les livraisons (ENF-06), en fonctions pures.
//!
//! - Client : ses livraisons uniquement.
//! - Franchisé : les livraisons de son restaurant (claim `restaurant_id` du jeton).
//! - Livreur : les livraisons qui lui sont affectées. Les commandes disponibles (prêtes, sans
//!   livreur) ne lui sont montrées que par la liste dédiée, sans adresse ni contact du client
//!   (minimisation, ENF-05) : `deliveries::courier`.
//! - Administrateur : toutes les livraisons.

use crate::auth::{AuthenticatedUser, Role};
use crate::deliveries::model::Delivery;

/// L'utilisateur peut-il consulter cette livraison ? Sinon, la route répond `404` : on ne
/// révèle pas l'existence d'une livraison à qui n'y a pas accès.
pub fn can_read(user: &AuthenticatedUser, delivery: &Delivery) -> bool {
    match user.role {
        Role::Client => delivery.customer_id == user.id,
        Role::Franchisee => manages_restaurant(user, &delivery.restaurant_id),
        Role::Courier => delivery.courier_id() == Some(user.id.as_str()),
        Role::Admin => true,
    }
}

/// Le rôle de l'utilisateur lui permet-il, en général, de faire avancer une livraison ?
/// Vérifié avant même de lire la livraison.
pub fn may_change_status(user: &AuthenticatedUser) -> bool {
    matches!(user.role, Role::Courier | Role::Franchisee | Role::Admin)
}

/// L'utilisateur peut-il faire avancer cette livraison ? Le franchisé, celles de son
/// restaurant ; le livreur, seulement celles qui lui sont affectées.
pub fn can_change_status(user: &AuthenticatedUser, delivery: &Delivery) -> bool {
    match user.role {
        Role::Client => false,
        Role::Franchisee => manages_restaurant(user, &delivery.restaurant_id),
        Role::Courier => delivery.courier_id() == Some(user.id.as_str()),
        Role::Admin => true,
    }
}

/// L'utilisateur a-t-il la charge de ce restaurant (routes du back-office) ? L'administrateur
/// a la charge de tous les restaurants.
pub fn manages_restaurant(user: &AuthenticatedUser, restaurant_id: &str) -> bool {
    match user.role {
        Role::Admin => true,
        Role::Franchisee => user.restaurant_id.as_deref() == Some(restaurant_id),
        Role::Client | Role::Courier => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deliveries::model::Assignment;
    use crate::deliveries::model::tests::delivery;
    use chrono::Utc;

    /// Restaurant de la livraison de test (`model::tests::delivery`).
    const RESTAURANT: &str = "restaurant-1";

    fn user(role: Role, id: &str) -> AuthenticatedUser {
        AuthenticatedUser {
            id: id.to_string(),
            role,
            restaurant_id: None,
        }
    }

    fn franchisee(restaurant_id: &str) -> AuthenticatedUser {
        AuthenticatedUser {
            id: "franchisee-1".to_string(),
            role: Role::Franchisee,
            restaurant_id: Some(restaurant_id.to_string()),
        }
    }

    fn assigned_to(courier_id: &str) -> Delivery {
        let mut delivery = delivery();
        delivery.assignment = Some(Assignment::new(courier_id, Utc::now(), "franchisee-1"));
        delivery
    }

    #[test]
    fn client_reads_only_own_deliveries() {
        let delivery = delivery();
        assert!(can_read(&user(Role::Client, "customer-1"), &delivery));
        assert!(!can_read(&user(Role::Client, "customer-2"), &delivery));
    }

    #[test]
    fn franchisee_reads_and_updates_only_own_restaurant() {
        let delivery = delivery();
        assert!(can_read(&franchisee(RESTAURANT), &delivery));
        assert!(can_change_status(&franchisee(RESTAURANT), &delivery));
        assert!(!can_read(&franchisee("restaurant-2"), &delivery));
        assert!(!can_change_status(&franchisee("restaurant-2"), &delivery));
    }

    #[test]
    fn courier_reads_only_own_deliveries() {
        let courier = user(Role::Courier, "courier-1");
        // Livraison sans livreur : adresse et contact du client cachés au livreur.
        assert!(!can_read(&courier, &delivery()));
        assert!(can_read(&courier, &assigned_to("courier-1")));
        assert!(!can_read(&courier, &assigned_to("courier-2")));
    }

    #[test]
    fn courier_updates_only_deliveries_assigned_to_them() {
        let courier = user(Role::Courier, "courier-1");
        assert!(can_change_status(&courier, &assigned_to("courier-1")));
        assert!(!can_change_status(&courier, &assigned_to("courier-2")));
        assert!(!can_change_status(&courier, &delivery()));
    }

    #[test]
    fn admin_reads_and_updates_every_delivery() {
        let admin = user(Role::Admin, "admin-1");
        assert!(can_read(&admin, &assigned_to("courier-2")));
        assert!(can_change_status(&admin, &delivery()));
    }

    #[test]
    fn client_cannot_change_status() {
        let client = user(Role::Client, "customer-1");
        assert!(!may_change_status(&client));
        assert!(!can_change_status(&client, &delivery()));
        for role in [Role::Courier, Role::Franchisee, Role::Admin] {
            assert!(may_change_status(&user(role, "someone")));
        }
    }

    #[test]
    fn only_franchisee_of_the_restaurant_and_admin_manage_it() {
        assert!(manages_restaurant(&franchisee(RESTAURANT), RESTAURANT));
        assert!(!manages_restaurant(&franchisee("restaurant-2"), RESTAURANT));
        assert!(manages_restaurant(
            &user(Role::Admin, "admin-1"),
            RESTAURANT
        ));
        for role in [Role::Client, Role::Courier] {
            assert!(!manages_restaurant(&user(role, "someone"), RESTAURANT));
        }
        // Franchisé sans restaurant (impossible avec un jeton vérifié) : aucun droit.
        assert!(!manages_restaurant(
            &user(Role::Franchisee, "franchisee-1"),
            RESTAURANT
        ));
    }
}
