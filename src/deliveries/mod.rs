//! Livraisons : statuts, planification à partir d'une commande, stockage MongoDB, consultation
//! et changement de statut, logistique du franchisé (back-office), parcours du livreur.

pub mod access;
pub mod back_office;
pub mod courier;
pub mod logistics;
pub mod model;
pub mod planning;
pub mod repository;
pub mod routes;
pub mod service;
pub mod status;

use axum::Router;

use crate::AppState;

/// Routes des livraisons (suivi, statut), du back-office et du livreur, à monter sous `/v1`.
pub fn router() -> Router<AppState> {
    routes::router()
        .merge(back_office::router())
        .merge(courier::router())
}
