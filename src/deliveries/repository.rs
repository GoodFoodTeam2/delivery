//! Accès à la collection `deliveries`.

use mongodb::bson::{self, doc};
use mongodb::error::{ErrorKind, WriteFailure};
use mongodb::options::IndexOptions;
use mongodb::{Collection, Database, IndexModel};

use crate::deliveries::model::{Delivery, StatusChange};
use crate::deliveries::status::DeliveryStatus;

pub const COLLECTION: &str = "deliveries";

/// Code MongoDB d'une violation d'index unique.
const DUPLICATE_KEY: i32 = 11000;

pub fn collection(db: &Database) -> Collection<Delivery> {
    db.collection(COLLECTION)
}

/// Crée les index de la collection (sans effet s'ils existent déjà).
pub async fn ensure_indexes(db: &Database) -> mongodb::error::Result<()> {
    let unique_order = IndexModel::builder()
        .keys(doc! { "orderId": 1 })
        .options(
            IndexOptions::builder()
                .name("orderId_unique".to_string())
                .unique(true)
                .build(),
        )
        .build();
    collection(db).create_index(unique_order).await?;
    Ok(())
}

/// Résultat d'une insertion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertOutcome {
    Created,
    /// Une livraison existe déjà pour cette commande (message rejoué).
    AlreadyExists,
}

/// Enregistre une nouvelle livraison. L'index unique sur `orderId` garantit une seule
/// livraison par commande, même si l'événement est reçu deux fois.
pub async fn insert(db: &Database, delivery: &Delivery) -> mongodb::error::Result<InsertOutcome> {
    match collection(db).insert_one(delivery).await {
        Ok(_) => Ok(InsertOutcome::Created),
        Err(err) if is_duplicate_key(&err) => Ok(InsertOutcome::AlreadyExists),
        Err(err) => Err(err),
    }
}

pub async fn find_by_order_id(
    db: &Database,
    order_id: &str,
) -> mongodb::error::Result<Option<Delivery>> {
    collection(db).find_one(doc! { "orderId": order_id }).await
}

/// Passe la livraison d'une commande de `from` à `change.status`, seulement si elle est
/// encore dans le statut `from` (une autre instance a pu la modifier entre-temps).
/// Renvoie `true` si la livraison a été modifiée.
pub async fn update_status(
    db: &Database,
    order_id: &str,
    from: DeliveryStatus,
    change: &StatusChange,
) -> mongodb::error::Result<bool> {
    let filter = doc! { "orderId": order_id, "status": from.as_str() };
    let update = doc! {
        "$set": { "status": change.status.as_str(), "updatedAt": change.at },
        "$push": { "statusHistory": bson::to_bson(change)? },
    };
    let result = collection(db).update_one(filter, update).await?;
    Ok(result.modified_count == 1)
}

fn is_duplicate_key(err: &mongodb::error::Error) -> bool {
    matches!(
        err.kind.as_ref(),
        ErrorKind::Write(WriteFailure::WriteError(write_error)) if write_error.code == DUPLICATE_KEY
    )
}
