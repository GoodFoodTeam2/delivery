//! Événements de l'Event Bus (RabbitMQ) : reçus de la Commande, publiés par la Livraison
//! (outbox et relais). Contrat : `docs/EVENTS.md`.

pub mod consumer;
pub mod delivery_events;
pub mod handler;
pub mod order_events;
pub mod outbox;
pub mod relay;
pub mod topology;
