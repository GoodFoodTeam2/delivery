//! Accès à la collection `courier_positions` : dernière position du livreur par livraison.

use std::time::Duration;

use chrono::{DateTime, Utc};
use mongodb::bson::doc;
use mongodb::options::IndexOptions;
use mongodb::{ClientSession, Collection, Database, IndexModel};

use crate::deliveries::model::to_bson;
use crate::deliveries::repository::is_duplicate_key;
use crate::tracking::model::{CourierPosition, Position};

pub const COLLECTION: &str = "courier_positions";

/// Durée après laquelle une position qui n'est plus mise à jour est supprimée par MongoDB
/// (livreur qui a cessé d'envoyer, livraison jamais terminée). En fonctionnement normal, la
/// position est supprimée dès la fin de la livraison.
pub const EXPIRE_AFTER: Duration = Duration::from_secs(60 * 60);

pub fn collection(db: &Database) -> Collection<CourierPosition> {
    db.collection(COLLECTION)
}

/// Crée les index de la collection (sans effet s'ils existent déjà). L'unicité par
/// livraison vient de `_id` (identifiant de la livraison) : seul l'index TTL est à créer.
pub async fn ensure_indexes(db: &Database) -> mongodb::error::Result<()> {
    let expiry = IndexModel::builder()
        .keys(doc! { "updatedAt": 1 })
        .options(
            IndexOptions::builder()
                .name("updatedAt_ttl".to_string())
                .expire_after(EXPIRE_AFTER)
                .build(),
        )
        .build();
    collection(db).create_index(expiry).await?;
    Ok(())
}

/// Résultat de l'enregistrement d'une position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveOutcome {
    /// Nouvelle dernière position.
    Saved,
    /// Position plus ancienne que celle enregistrée, ou identique (envoi en retard ou en
    /// double) : rien n'a changé.
    Outdated,
}

/// Enregistre la position si elle est plus récente que celle déjà connue (même règle que
/// `rules::replaces`), en une seule écriture.
///
/// Le filtre ne retrouve le document que si sa position est plus ancienne ; sinon MongoDB
/// tente d'en insérer un nouveau avec le même `_id`, ce que l'index unique refuse : la
/// position reçue est dépassée.
pub async fn save(
    db: &Database,
    delivery_id: &str,
    courier_id: &str,
    position: &Position,
    now: DateTime<Utc>,
) -> mongodb::error::Result<SaveOutcome> {
    let recorded_at = to_bson(position.recorded_at());
    let filter = doc! { "_id": delivery_id, "recordedAt": { "$lt": recorded_at } };
    let update = doc! {
        "$set": {
            "courierId": courier_id,
            "latitude": position.latitude(),
            "longitude": position.longitude(),
            "recordedAt": recorded_at,
            "updatedAt": to_bson(now),
        }
    };
    match collection(db).update_one(filter, update).upsert(true).await {
        Ok(_) => Ok(SaveOutcome::Saved),
        Err(err) if is_duplicate_key(&err) => Ok(SaveOutcome::Outdated),
        Err(err) => Err(err),
    }
}

/// Dernière position connue pour une livraison.
pub async fn find(
    db: &Database,
    delivery_id: &str,
) -> mongodb::error::Result<Option<CourierPosition>> {
    collection(db).find_one(doc! { "_id": delivery_id }).await
}

/// Supprime la position du livreur, dans la transaction donnée (fin de la livraison, avec le
/// changement de statut). Sans effet s'il n'y en a pas.
pub async fn delete_in(
    db: &Database,
    delivery_id: &str,
    session: &mut ClientSession,
) -> mongodb::error::Result<()> {
    collection(db)
        .delete_one(doc! { "_id": delivery_id })
        .session(session)
        .await?;
    Ok(())
}
