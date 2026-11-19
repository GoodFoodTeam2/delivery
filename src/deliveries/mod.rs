//! Livraisons : statuts, planification à partir d'une commande, stockage MongoDB, consultation
//! et changement de statut.

pub mod access;
pub mod model;
pub mod planning;
pub mod repository;
pub mod routes;
pub mod service;
pub mod status;

pub use routes::router;
