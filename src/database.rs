//! Connexion à la base MongoDB dédiée au service.

use std::time::Duration;

use mongodb::bson::doc;
use mongodb::options::ClientOptions;
use mongodb::{Client, Database};

/// Délai maximal pour trouver un serveur MongoDB, si l'URI n'en fixe pas.
/// Le défaut du driver (30 s) bloquerait la route de santé quand la base est tombée.
const DEFAULT_SERVER_SELECTION_TIMEOUT: Duration = Duration::from_secs(2);

/// Prépare l'accès à la base. Le driver ouvre les connexions à la demande :
/// cette fonction n'échoue que si l'URI est invalide, pas si la base est injoignable.
pub async fn connect(uri: &str, db_name: &str) -> mongodb::error::Result<Database> {
    let mut options = ClientOptions::parse(uri).await?;
    options
        .app_name
        .get_or_insert_with(|| "delivery".to_string());
    options
        .server_selection_timeout
        .get_or_insert(DEFAULT_SERVER_SELECTION_TIMEOUT);

    let client = Client::with_options(options)?;
    Ok(client.database(db_name))
}

/// Vérifie que la base répond.
pub async fn ping(db: &Database) -> mongodb::error::Result<()> {
    db.run_command(doc! { "ping": 1 }).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejects_invalid_uri() {
        assert!(connect("pas-une-uri", "delivery").await.is_err());
    }

    #[tokio::test]
    async fn accepts_valid_uri_without_reaching_database() {
        let db = connect("mongodb://127.0.0.1:1/?directConnection=true", "delivery")
            .await
            .unwrap();
        assert_eq!(db.name(), "delivery");
    }
}
