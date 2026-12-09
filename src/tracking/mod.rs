//! Suivi du livreur sur une carte (SCRUM-135) : le livreur affecté envoie sa position
//! pendant la livraison, le client de la commande la consulte.
//!
//! - `model` : position reçue du livreur, validée à la désérialisation.
//! - `access` : qui peut envoyer une position, qui peut suivre une livraison.
//! - `rules` : quand le suivi est ouvert, et quelles positions sont acceptées.
//! - `repository` : dernière position par livraison (collection `courier_positions`).
//! - `routes` : envoi de la position par le livreur.
//!
//! Voir `docs/ARCHITECTURE.md`.

pub mod access;
pub mod model;
pub mod repository;
pub mod routes;
pub mod rules;

pub use routes::router;
