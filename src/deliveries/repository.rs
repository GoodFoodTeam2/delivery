//! Accès à la collection `deliveries`.

use chrono::{DateTime, Utc};
use futures_lite::StreamExt;
use mongodb::bson::{self, Bson, Document, doc};
use mongodb::error::{ErrorKind, WriteFailure};
use mongodb::options::{IndexOptions, ReturnDocument};
use mongodb::{ClientSession, Collection, Database, IndexModel};

use crate::deliveries::logistics::{ACTIVE_STATUSES, ASSIGNABLE_STATUSES, ListFilter, skip};
use crate::deliveries::model::{Assignment, Delivery, StatusChange, to_bson};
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
    // Livraisons d'un restaurant par créneau (logistique du franchisé, SCRUM-105).
    let by_restaurant = IndexModel::builder()
        .keys(doc! { "restaurantId": 1, "scheduledAt": 1 })
        .options(
            IndexOptions::builder()
                .name("restaurantId_scheduledAt".to_string())
                .build(),
        )
        .build();
    // Commandes disponibles pour les livreurs, par créneau (parcours livreur).
    let available = IndexModel::builder()
        .keys(doc! { "status": 1, "scheduledAt": 1 })
        .options(
            IndexOptions::builder()
                .name("status_scheduledAt".to_string())
                .build(),
        )
        .build();
    // Livraisons d'un livreur (« mes livraisons »).
    let by_courier = IndexModel::builder()
        .keys(doc! { "assignment.courierId": 1, "scheduledAt": 1 })
        .options(
            IndexOptions::builder()
                .name("courierId_scheduledAt".to_string())
                .build(),
        )
        .build();
    collection(db)
        .create_indexes([
            unique_order,
            by_customer,
            by_restaurant,
            available,
            by_courier,
        ])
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

/// Une page de livraisons et le nombre total de livraisons qui correspondent aux filtres.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub items: Vec<Delivery>,
    pub total: u64,
}

/// Livraisons du restaurant qui correspondent aux filtres, par créneau croissant (puis par
/// identifiant, pour un ordre stable entre deux pages).
pub async fn list_for_restaurant(
    db: &Database,
    restaurant_id: &str,
    filter: &ListFilter,
    now: DateTime<Utc>,
) -> mongodb::error::Result<Page> {
    let query = list_query(restaurant_id, filter, now);
    find_page(db, query, filter.page, filter.limit).await
}

/// Une page des livraisons qui correspondent à `query`, par créneau croissant (puis par
/// identifiant, pour un ordre stable entre deux pages).
async fn find_page(
    db: &Database,
    query: Document,
    page: u32,
    limit: u32,
) -> mongodb::error::Result<Page> {
    let total = collection(db).count_documents(query.clone()).await?;
    let mut cursor = collection(db)
        .find(query)
        .sort(doc! { "scheduledAt": 1, "_id": 1 })
        .skip(skip(page, limit))
        .limit(i64::from(limit))
        .await?;
    let mut items = Vec::new();
    while let Some(delivery) = cursor.next().await {
        items.push(delivery?);
    }
    Ok(Page { items, total })
}

/// Commandes disponibles pour les livreurs : prêtes et affectées à personne, de tous les
/// restaurants ou d'un seul.
pub async fn list_available(
    db: &Database,
    restaurant_id: Option<&str>,
    page: u32,
    limit: u32,
) -> mongodb::error::Result<Page> {
    find_page(db, available_query(restaurant_id), page, limit).await
}

/// Filtre MongoDB des commandes disponibles.
pub fn available_query(restaurant_id: Option<&str>) -> Document {
    // `assignment: null` couvre aussi les documents écrits avant SCRUM-105, sans ce champ.
    let mut query = doc! { "status": DeliveryStatus::Ready.as_str(), "assignment": Bson::Null };
    if let Some(restaurant_id) = restaurant_id {
        query.insert("restaurantId", restaurant_id);
    }
    query
}

/// Livraisons actives du livreur et, sur demande, celles qu'il a livrées.
pub async fn list_for_courier(
    db: &Database,
    courier_id: &str,
    page: u32,
    limit: u32,
    include_delivered: bool,
) -> mongodb::error::Result<Page> {
    find_page(
        db,
        courier_query(courier_id, include_delivered),
        page,
        limit,
    )
    .await
}

/// Filtre MongoDB des livraisons d'un livreur.
pub fn courier_query(courier_id: &str, include_delivered: bool) -> Document {
    let mut statuses: Vec<&str> = ACTIVE_STATUSES
        .iter()
        .map(|status| status.as_str())
        .collect();
    if include_delivered {
        statuses.push(DeliveryStatus::Delivered.as_str());
    }
    doc! { "assignment.courierId": courier_id, "status": { "$in": statuses } }
}

/// Réserve la livraison pour le livreur de `assignment`, seulement si elle est encore prête
/// et affectée à personne : de deux livreurs qui réservent en même temps, un seul réussit.
/// Renvoie la livraison modifiée, ou `None` si elle n'était plus disponible.
pub async fn claim(
    db: &Database,
    delivery_id: &str,
    assignment: &Assignment,
    now: DateTime<Utc>,
) -> mongodb::error::Result<Option<Delivery>> {
    let filter = doc! {
        "_id": delivery_id,
        "status": DeliveryStatus::Ready.as_str(),
        "assignment": Bson::Null,
    };
    let update = doc! {
        "$set": { "assignment": bson::to_bson(assignment)?, "updatedAt": to_bson(now) },
    };
    collection(db)
        .find_one_and_update(filter, update)
        .return_document(ReturnDocument::After)
        .await
}

/// Retire le livreur `courier_id` de la livraison, seulement s'il y est encore affecté et
/// n'est pas parti. Renvoie la livraison modifiée, ou `None` sinon.
pub async fn release(
    db: &Database,
    delivery_id: &str,
    courier_id: &str,
    now: DateTime<Utc>,
) -> mongodb::error::Result<Option<Delivery>> {
    let assignable: Vec<&str> = ASSIGNABLE_STATUSES
        .iter()
        .map(|status| status.as_str())
        .collect();
    let filter = doc! {
        "_id": delivery_id,
        "assignment.courierId": courier_id,
        "status": { "$in": assignable },
    };
    let update = doc! { "$set": { "assignment": Bson::Null, "updatedAt": to_bson(now) } };
    collection(db)
        .find_one_and_update(filter, update)
        .return_document(ReturnDocument::After)
        .await
}

/// Filtre MongoDB de la liste des livraisons d'un restaurant.
pub fn list_query(restaurant_id: &str, filter: &ListFilter, now: DateTime<Utc>) -> Document {
    let mut query = doc! { "restaurantId": restaurant_id };
    if let Some(statuses) = filter.statuses_to_match() {
        let statuses: Vec<&str> = statuses.iter().map(|status| status.as_str()).collect();
        query.insert("status", doc! { "$in": statuses });
    }
    let mut scheduled = Document::new();
    if let Some(from) = filter.from {
        scheduled.insert("$gte", to_bson(from));
    }
    if let Some(before) = filter.scheduled_before(now) {
        scheduled.insert("$lt", to_bson(before));
    }
    if !scheduled.is_empty() {
        query.insert("scheduledAt", scheduled);
    }
    // `assignment: null` couvre aussi les documents écrits avant SCRUM-105, sans ce champ.
    match filter.assigned {
        Some(true) => {
            query.insert("assignment", doc! { "$ne": Bson::Null });
        }
        Some(false) => {
            query.insert("assignment", Bson::Null);
        }
        None => {}
    }
    query
}

/// Affecte la livraison du restaurant à un livreur (`Some`) ou lui retire son livreur
/// (`None`), seulement si elle est encore dans un statut où c'est permis
/// (`ASSIGNABLE_STATUSES`). Renvoie la livraison modifiée, ou `None` si elle n'existe pas dans
/// ce restaurant ou si elle n'est plus dans un de ces statuts.
pub async fn set_assignment(
    db: &Database,
    delivery_id: &str,
    restaurant_id: &str,
    assignment: Option<&Assignment>,
    now: DateTime<Utc>,
) -> mongodb::error::Result<Option<Delivery>> {
    let assignable: Vec<&str> = ASSIGNABLE_STATUSES
        .iter()
        .map(|status| status.as_str())
        .collect();
    let filter = doc! {
        "_id": delivery_id,
        "restaurantId": restaurant_id,
        "status": { "$in": assignable },
    };
    let assignment = match assignment {
        Some(assignment) => bson::to_bson(assignment)?,
        None => Bson::Null,
    };
    let update = doc! { "$set": { "assignment": assignment, "updatedAt": to_bson(now) } };
    collection(db)
        .find_one_and_update(filter, update)
        .return_document(ReturnDocument::After)
        .await
}

/// L'erreur est-elle une violation d'index unique ? (aussi utilisée par `tracking`)
pub(crate) fn is_duplicate_key(err: &mongodb::error::Error) -> bool {
    matches!(
        err.kind.as_ref(),
        ErrorKind::Write(WriteFailure::WriteError(write_error)) if write_error.code == DUPLICATE_KEY
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deliveries::logistics::DEFAULT_PAGE_SIZE;

    fn utc(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value).unwrap().to_utc()
    }

    fn filter() -> ListFilter {
        ListFilter {
            statuses: Vec::new(),
            from: None,
            to: None,
            assigned: None,
            late: false,
            page: 1,
            limit: DEFAULT_PAGE_SIZE,
        }
    }

    const NOW: &str = "2026-11-18T12:00:00Z";

    #[test]
    fn lists_every_delivery_of_the_restaurant_without_filters() {
        assert_eq!(
            list_query("restaurant-1", &filter(), utc(NOW)),
            doc! { "restaurantId": "restaurant-1" }
        );
    }

    #[test]
    fn filters_by_status_slot_period_and_assignment() {
        let by_slot = ListFilter {
            statuses: vec![DeliveryStatus::Scheduled, DeliveryStatus::Preparing],
            from: Some(utc("2026-11-18T11:00:00Z")),
            to: Some(utc("2026-11-18T14:00:00Z")),
            assigned: Some(false),
            ..filter()
        };
        assert_eq!(
            list_query("restaurant-1", &by_slot, utc(NOW)),
            doc! {
                "restaurantId": "restaurant-1",
                "status": { "$in": ["scheduled", "preparing"] },
                "scheduledAt": {
                    "$gte": to_bson(utc("2026-11-18T11:00:00Z")),
                    "$lt": to_bson(utc("2026-11-18T14:00:00Z")),
                },
                "assignment": Bson::Null,
            }
        );
        let assigned = ListFilter {
            assigned: Some(true),
            ..filter()
        };
        assert_eq!(
            list_query("restaurant-1", &assigned, utc(NOW)).get_document("assignment"),
            Ok(&doc! { "$ne": Bson::Null })
        );
    }

    #[test]
    fn available_deliveries_are_ready_without_courier() {
        assert_eq!(
            available_query(None),
            doc! { "status": "ready", "assignment": Bson::Null }
        );
        assert_eq!(
            available_query(Some("restaurant-1")),
            doc! { "status": "ready", "assignment": Bson::Null, "restaurantId": "restaurant-1" }
        );
    }

    #[test]
    fn courier_deliveries_are_the_unfinished_ones_assigned_to_them() {
        assert_eq!(
            courier_query("courier-1", false),
            doc! {
                "assignment.courierId": "courier-1",
                "status": { "$in": ["scheduled", "preparing", "ready", "in_delivery"] },
            }
        );
    }

    #[test]
    fn late_deliveries_are_active_with_a_past_slot() {
        let late = ListFilter {
            late: true,
            ..filter()
        };
        assert_eq!(
            list_query("restaurant-1", &late, utc(NOW)),
            doc! {
                "restaurantId": "restaurant-1",
                "status": { "$in": ["scheduled", "preparing", "ready", "in_delivery"] },
                "scheduledAt": { "$lt": to_bson(utc("2026-11-18T11:45:00Z")) },
            }
        );
    }
}
