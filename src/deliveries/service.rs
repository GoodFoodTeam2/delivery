//! Changement de statut d'une livraison avec publication de son événement (SCRUM-104).
//!
//! La livraison et l'événement `delivery.status_changed` sont écrits dans la même
//! transaction MongoDB (outbox) : la Commande et le Reporting sont prévenus de chaque
//! changement, sans événement perdu ni fantôme. En fin de livraison, la position du livreur
//! (SCRUM-135) est supprimée dans la même transaction. Les transactions demandent un replica set
//! (`docker compose` : `rs0` ; CI : replica set à un nœud).

use std::time::Duration;

use mongodb::Database;
use mongodb::error::TRANSIENT_TRANSACTION_ERROR;

use crate::deliveries::model::{Delivery, StatusChange, from_bson};
use crate::deliveries::repository::{self, DeliveryKey};
use crate::deliveries::status::DeliveryStatus;
use crate::events::delivery_events::DeliveryStatusChangedV1;
use crate::events::outbox::{self, OutboxEvent};
use crate::tracking;

/// Nombre maximal d'essais d'une transaction interrompue par un conflit passager.
const MAX_TRANSACTION_ATTEMPTS: u32 = 10;

/// Attente avant le premier nouvel essai, augmentée à chaque essai : la transaction
/// concurrente a le temps de se terminer.
const RETRY_DELAY: Duration = Duration::from_millis(10);

/// Passe la livraison de `from` à `change.status` et enregistre l'événement correspondant,
/// seulement si elle est encore dans le statut `from`.
/// Renvoie la livraison modifiée, ou `None` si elle n'était plus dans le statut `from`
/// (modifiée en parallèle : à relire).
///
/// Une transaction en conflit avec une autre (même livraison modifiée en même temps) est
/// rejouée : elle trouve alors la livraison déjà modifiée et renvoie `None`. Une autre erreur
/// (MongoDB indisponible, résultat du commit inconnu) est renvoyée telle quelle : l'appelant
/// relit la livraison avant de réessayer.
pub async fn change_status(
    db: &Database,
    key: DeliveryKey<'_>,
    from: DeliveryStatus,
    change: &StatusChange,
) -> mongodb::error::Result<Option<Delivery>> {
    let mut attempt = 1;
    loop {
        match try_change_status(db, key, from, change).await {
            Err(err)
                if attempt < MAX_TRANSACTION_ATTEMPTS
                    && err.contains_label(TRANSIENT_TRANSACTION_ERROR) =>
            {
                tracing::debug!(error = %err, attempt, "transaction en conflit, nouvel essai");
                tokio::time::sleep(RETRY_DELAY * attempt).await;
                attempt += 1;
            }
            result => return result,
        }
    }
}

async fn try_change_status(
    db: &Database,
    key: DeliveryKey<'_>,
    from: DeliveryStatus,
    change: &StatusChange,
) -> mongodb::error::Result<Option<Delivery>> {
    let mut session = db.client().start_session().await?;
    session.start_transaction().await?;

    let Some(updated) = repository::update_status_in(db, key, from, change, &mut session).await?
    else {
        session.abort_transaction().await?;
        return Ok(None);
    };
    let payload = DeliveryStatusChangedV1::new(&updated, from, change);
    let event = OutboxEvent::status_changed(payload, from_bson(change.at));
    outbox::insert(db, &event, &mut session).await?;
    // Fin de la livraison : la position du livreur n'est plus utile (minimisation, ENF-05).
    if tracking::rules::closes_tracking(from, change.status) {
        tracking::repository::delete_in(db, &updated.id, &mut session).await?;
    }

    session.commit_transaction().await?;
    Ok(Some(updated))
}
