//! Suivi du livreur sur une carte (SCRUM-135) : le livreur affecté envoie sa position
//! pendant la livraison, le client de la commande la consulte.
//!
//! - `model` : position reçue du livreur, validée à la désérialisation.
//! - `access` : qui peut envoyer une position, qui peut suivre une livraison.
//! - `rules` : quand le suivi est ouvert, et quelles positions sont acceptées.
//!
//! Les routes et le stockage (collection `courier_positions`) arrivent dans les étapes
//! suivantes ; voir `docs/ARCHITECTURE.md`.

pub mod access;
pub mod model;
pub mod rules;
