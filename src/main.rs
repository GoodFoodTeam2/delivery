use delivery::auth::AuthVerifier;
use delivery::catalogue::CatalogueClient;
use delivery::clock::Clock;
use delivery::config::Config;
use delivery::events::consumer::{EventBusStatus, OrderEventsConsumer};
use delivery::events::handler::{OrderEventHandler, RetryDelays};
use delivery::events::relay::OutboxRelay;
use delivery::events::topology::{ORDER_EVENTS_QUEUE, Topology};
use delivery::{AppState, database, tracking};
use std::time::Duration;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    // Charge `.env` s'il existe (développement local) ; les variables déjà définies priment.
    let dotenv = dotenvy::dotenv();

    // Logs structurés en JSON ; niveau réglable avec RUST_LOG (info par défaut).
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    if let Err(err) = dotenv
        && !err.not_found()
    {
        tracing::error!(error = %err, "fichier .env illisible");
        std::process::exit(1);
    }

    if let Err(err) = run().await {
        tracing::error!(error = %err, "arrêt du service Livraison sur erreur");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::from_env()?;

    let db = database::connect(&config.mongo_uri, &config.mongo_db).await?;
    match database::ping(&db).await {
        Ok(()) => tracing::info!(database = %config.mongo_db, "connexion à MongoDB établie"),
        // Le service démarre quand même : /v1/health renvoie 503 tant que la base ne répond pas.
        Err(err) => tracing::warn!(error = %err, "MongoDB injoignable au démarrage"),
    }
    // Expiration des positions abandonnées (SCRUM-135). Sans cet index, le service fonctionne :
    // la position est de toute façon supprimée en fin de livraison ; il sera créé au prochain
    // démarrage.
    if let Err(err) = tracking::repository::ensure_indexes(&db).await {
        tracing::warn!(error = %err, "index des positions des livreurs non créé");
    }

    let auth = AuthVerifier::new(
        config.jwt_signing_key.as_deref(),
        &config.jwt_issuer,
        &config.jwt_audience,
    )?;
    if !auth.is_configured() {
        tracing::warn!(
            "JWT_SIGNING_KEY absente : les routes authentifiées refuseront toutes les requêtes (401)"
        );
    }

    let catalogue = CatalogueClient::new(config.catalogue_url.clone(), config.catalogue_timeout)?;

    // Réception des événements de commande en tâche de fond (reconnexion automatique).
    let event_bus = EventBusStatus::default();
    let consumer = OrderEventsConsumer::new(
        config.event_bus_url.clone(),
        Topology::new(config.event_bus_exchange.clone(), ORDER_EVENTS_QUEUE),
        OrderEventHandler::new(db.clone(), catalogue.clone(), RetryDelays::default()),
        event_bus.clone(),
    );
    let consumer_task = tokio::spawn(consumer.run());

    // Publication des changements d'état des livraisons (outbox), en tâche de fond.
    let relay = OutboxRelay::new(
        config.event_bus_url.clone(),
        config.event_bus_exchange.clone(),
        db.clone(),
        Duration::from_secs(1),
    );
    let relay_task = tokio::spawn(relay.run());

    let state = AppState {
        db,
        catalogue,
        clock: Clock::System,
        event_bus,
        auth,
    };

    let addr = config.socket_addr();
    let listener = TcpListener::bind(addr).await?;
    tracing::info!(%addr, "service Livraison démarré");

    axum::serve(listener, delivery::app(state))
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    // Un message en cours de traitement n'est pas acquitté : RabbitMQ le relivrera.
    consumer_task.abort();
    // Un événement en cours de publication reste en attente : il sera publié au redémarrage.
    relay_task.abort();
    tracing::info!("service Livraison arrêté");
    Ok(())
}

/// Attend Ctrl+C ou SIGTERM (envoyé par Docker à l'arrêt d'un conteneur) pour arrêter
/// le serveur proprement : les requêtes en cours se terminent avant la sortie.
async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %err, "impossible d'écouter Ctrl+C");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};

        match signal(SignalKind::terminate()) {
            Ok(mut sigterm) => {
                sigterm.recv().await;
            }
            Err(err) => {
                tracing::error!(error = %err, "impossible d'écouter SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }

    tracing::info!("signal d'arrêt reçu");
}
