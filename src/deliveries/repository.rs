//! Accès à la collection `deliveries`.

use mongodb::bson::{self, Document, doc};
use mongodb::error::{ErrorKind, WriteFailure};
use mongodb::options::{IndexOptions, ReturnDocument};
use mongodb::{ClientSession, Collection, Database, IndexModel};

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
    // Livraisons d'un client (consultation de son historique).
    let by_customer = IndexModel::builder()
        .keys(doc! { "customerId": 1, "createdAt": -1 })
        .options(
            IndexOptions::builder()
                .name("customerId_createdAt".to_string())
                .build(),
        )
        .build();
    collection(db)
        .create_indexes([unique_order, by_customer])
        .await?;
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

/// Désigne une livraison par son identifiant ou par celui de sa commande.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryKey<'a> {
    Id(&'a str),
    OrderId(&'a str),
}

impl DeliveryKey<'_> {
    fn filter(self) -> Document {
        match self {
            DeliveryKey::Id(id) => doc! { "_id": id },
            DeliveryKey::OrderId(order_id) => doc! { "orderId": order_id },
        }
    }
}

pub async fn find(db: &Database, key: DeliveryKey<'_>) -> mongodb::error::Result<Option<Delivery>> {
    collection(db).find_one(key.filter()).await
}

pub async fn find_by_order_id(
    db: &Database,
    order_id: &str,
) -> mongodb::error::Result<Option<Delivery>> {
    find(db, DeliveryKey::OrderId(order_id)).await
}

/// Dans la transaction `session`, passe la livraison de `from` à `change.status`, seulement
/// si elle est encore dans le statut `from` (une autre instance a pu la modifier entre-temps).
/// Renvoie la livraison modifiée, ou `None` si elle n'était plus dans le statut `from`.
/// À appeler par `deliveries::service::change_status`, qui enregistre aussi l'événement.
pub async fn update_status_in(
    db: &Database,
    key: DeliveryKey<'_>,
    from: DeliveryStatus,
    change: &StatusChange,
    session: &mut ClientSession,
) -> mongodb::error::Result<Option<Delivery>> {
    let mut filter = key.filter();
    filter.insert("status", from.as_str());
    let update = doc! {
        "$set": { "status": change.status.as_str(), "updatedAt": change.at },
        "$push": { "statusHistory": bson::to_bson(change)? },
    };
    collection(db)
        .find_one_and_update(filter, update)
        .return_document(ReturnDocument::After)
        .session(session)
        .await
}

fn is_duplicate_key(err: &mongodb::error::Error) -> bool {
    matches!(
        err.kind.as_ref(),
        ErrorKind::Write(WriteFailure::WriteError(write_error)) if write_error.code == DUPLICATE_KEY
    )
}
