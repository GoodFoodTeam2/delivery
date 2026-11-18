//! Événements reçus de l'Event Bus (RabbitMQ). Contrat : `docs/EVENTS.md`.

pub mod consumer;
pub mod handler;
pub mod order_events;
pub mod topology;
