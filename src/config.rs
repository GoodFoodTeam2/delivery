//! Configuration du service, lue une seule fois au démarrage depuis les variables
//! d'environnement.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::ParseIntError;
use std::time::Duration;

use reqwest::Url;

use crate::auth::{DEFAULT_AUDIENCE, DEFAULT_ISSUER};

/// Port d'écoute par défaut. 3000 et 3001 sont pris par le Catalogue et la Commande.
pub const DEFAULT_PORT: u16 = 3002;

/// URI MongoDB par défaut : la base lancée par `docker compose`, vue depuis la machine hôte.
pub const DEFAULT_MONGO_URI: &str = "mongodb://localhost:27019/?directConnection=true";

/// Nom de la base par défaut.
pub const DEFAULT_MONGO_DB: &str = "delivery";

/// URL du Catalogue par défaut : le service lancé par son `docker compose`, vu depuis l'hôte.
pub const DEFAULT_CATALOGUE_URL: &str = "http://localhost:3000";

/// Délai maximal d'un appel au Catalogue, en millisecondes.
pub const DEFAULT_CATALOGUE_TIMEOUT_MS: u64 = 3000;

/// URL de l'Event Bus par défaut : le RabbitMQ lancé par `docker compose`, vu depuis l'hôte.
pub const DEFAULT_EVENT_BUS_URL: &str = "amqp://goodfood:goodfood@localhost:5673/%2f";

/// Exchange commun des événements (même nom que dans la Commande).
pub const DEFAULT_EVENT_BUS_EXCHANGE: &str = "goodfood.events";

/// Configuration typée du service.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    /// Port d'écoute HTTP (variable `PORT`).
    pub port: u16,
    /// Chaîne de connexion MongoDB (variable `MONGO_URI`). Peut contenir un mot de passe :
    /// ne jamais la journaliser.
    pub mongo_uri: String,
    /// Nom de la base MongoDB (variable `MONGO_DB`).
    pub mongo_db: String,
    /// URL de base du Catalogue (variable `CATALOGUE_URL`).
    pub catalogue_url: Url,
    /// Délai maximal d'un appel au Catalogue (variable `CATALOGUE_TIMEOUT_MS`).
    pub catalogue_timeout: Duration,
    /// URL AMQP de RabbitMQ (variable `EVENT_BUS_URL`). Contient un mot de passe :
    /// ne jamais la journaliser.
    pub event_bus_url: String,
    /// Exchange des événements (variable `EVENT_BUS_EXCHANGE`).
    pub event_bus_exchange: String,
    /// Clé HS256 partagée avec le service Auth pour vérifier les JWT (variable
    /// `JWT_SIGNING_KEY`, même valeur que dans l'Auth et Kong). Secret : ne jamais la
    /// journaliser. Absente : les routes authentifiées répondent 401.
    pub jwt_signing_key: Option<String>,
    /// Émetteur attendu des jetons (variable `JWT_ISSUER`).
    pub jwt_issuer: String,
    /// Audience attendue des jetons (variable `JWT_AUDIENCE`).
    pub jwt_audience: String,
}

/// Erreur de lecture de la configuration.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    #[error("variable d'environnement {name} invalide ({value:?}) : {reason}")]
    Invalid {
        name: &'static str,
        value: String,
        reason: String,
    },
}

impl Config {
    /// Lit la configuration depuis les variables d'environnement du processus.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Lit la configuration à partir d'une fonction qui renvoie la valeur d'une variable.
    /// Permet de tester sans modifier l'environnement du processus.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let port = match lookup("PORT") {
            None => DEFAULT_PORT,
            Some(value) => value
                .parse()
                .map_err(|err: ParseIntError| ConfigError::Invalid {
                    name: "PORT",
                    value,
                    reason: err.to_string(),
                })?,
        };

        let mongo_uri = lookup("MONGO_URI").unwrap_or_else(|| DEFAULT_MONGO_URI.to_string());

        let mongo_db = lookup("MONGO_DB").unwrap_or_else(|| DEFAULT_MONGO_DB.to_string());
        if mongo_db.trim().is_empty() {
            return Err(ConfigError::Invalid {
                name: "MONGO_DB",
                value: mongo_db,
                reason: "le nom de la base ne peut pas être vide".to_string(),
            });
        }

        let catalogue_url_value =
            lookup("CATALOGUE_URL").unwrap_or_else(|| DEFAULT_CATALOGUE_URL.to_string());
        let catalogue_url = match Url::parse(&catalogue_url_value) {
            Ok(url) if url.scheme() == "http" => url,
            Ok(_) => {
                return Err(ConfigError::Invalid {
                    name: "CATALOGUE_URL",
                    value: catalogue_url_value,
                    reason: "seul http:// est pris en charge (appel interne au SI)".to_string(),
                });
            }
            Err(err) => {
                return Err(ConfigError::Invalid {
                    name: "CATALOGUE_URL",
                    value: catalogue_url_value,
                    reason: err.to_string(),
                });
            }
        };

        let catalogue_timeout_ms = match lookup("CATALOGUE_TIMEOUT_MS") {
            None => DEFAULT_CATALOGUE_TIMEOUT_MS,
            Some(value) => match value.parse::<u64>() {
                Ok(ms) if ms > 0 => ms,
                Ok(_) => {
                    return Err(ConfigError::Invalid {
                        name: "CATALOGUE_TIMEOUT_MS",
                        value,
                        reason: "le délai doit être supérieur à 0".to_string(),
                    });
                }
                Err(err) => {
                    return Err(ConfigError::Invalid {
                        name: "CATALOGUE_TIMEOUT_MS",
                        value,
                        reason: err.to_string(),
                    });
                }
            },
        };

        let event_bus_url =
            lookup("EVENT_BUS_URL").unwrap_or_else(|| DEFAULT_EVENT_BUS_URL.to_string());
        let event_bus_url_is_valid =
            matches!(Url::parse(&event_bus_url), Ok(url) if url.scheme() == "amqp");
        if !event_bus_url_is_valid {
            return Err(ConfigError::Invalid {
                name: "EVENT_BUS_URL",
                // L'URL peut contenir un mot de passe : elle n'est pas recopiée dans l'erreur.
                value: "<masqué>".to_string(),
                reason: "URL amqp:// attendue (appel interne, sans TLS)".to_string(),
            });
        }

        let event_bus_exchange =
            lookup("EVENT_BUS_EXCHANGE").unwrap_or_else(|| DEFAULT_EVENT_BUS_EXCHANGE.to_string());
        if event_bus_exchange.trim().is_empty() {
            return Err(ConfigError::Invalid {
                name: "EVENT_BUS_EXCHANGE",
                value: event_bus_exchange,
                reason: "le nom de l'exchange ne peut pas être vide".to_string(),
            });
        }

        let jwt_signing_key = lookup("JWT_SIGNING_KEY").filter(|key| !key.trim().is_empty());
        let jwt_issuer = lookup("JWT_ISSUER").unwrap_or_else(|| DEFAULT_ISSUER.to_string());
        let jwt_audience = lookup("JWT_AUDIENCE").unwrap_or_else(|| DEFAULT_AUDIENCE.to_string());

        Ok(Self {
            port,
            mongo_uri,
            mongo_db,
            catalogue_url,
            catalogue_timeout: Duration::from_millis(catalogue_timeout_ms),
            event_bus_url,
            event_bus_exchange,
            jwt_signing_key,
            jwt_issuer,
            jwt_audience,
        })
    }

    /// Adresse d'écoute : toutes les interfaces, sur le port configuré.
    pub fn socket_addr(&self) -> SocketAddr {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), self.port)
    }
}

/// Masque les URL de MongoDB et RabbitMQ, qui peuvent contenir un mot de passe.
impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("port", &self.port)
            .field("mongo_uri", &"<masqué>")
            .field("mongo_db", &self.mongo_db)
            .field("catalogue_url", &self.catalogue_url.as_str())
            .field("catalogue_timeout", &self.catalogue_timeout)
            .field("event_bus_url", &"<masqué>")
            .field("event_bus_exchange", &self.event_bus_exchange)
            .field(
                "jwt_signing_key",
                &self.jwt_signing_key.as_ref().map(|_| "<masquée>"),
            )
            .field("jwt_issuer", &self.jwt_issuer)
            .field("jwt_audience", &self.jwt_audience)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup_from(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        move |name| {
            vars.iter()
                .find(|(var, _)| var == name)
                .map(|(_, value)| value.clone())
        }
    }

    #[test]
    fn uses_defaults_when_unset() {
        let config = Config::from_lookup(lookup_from(&[])).unwrap();
        assert_eq!(config.port, DEFAULT_PORT);
        assert_eq!(config.mongo_uri, DEFAULT_MONGO_URI);
        assert_eq!(config.mongo_db, DEFAULT_MONGO_DB);
        assert_eq!(config.catalogue_url.as_str(), "http://localhost:3000/");
        assert_eq!(config.catalogue_timeout, Duration::from_millis(3000));
        assert_eq!(config.event_bus_url, DEFAULT_EVENT_BUS_URL);
        assert_eq!(config.event_bus_exchange, "goodfood.events");
        assert_eq!(config.jwt_signing_key, None);
        assert_eq!(config.jwt_issuer, "GoodFood.Auth");
        assert_eq!(config.jwt_audience, "GoodFood.Services");
    }

    #[test]
    fn reads_jwt_settings() {
        let config = Config::from_lookup(lookup_from(&[
            ("JWT_SIGNING_KEY", "cle-de-test-livraison-0123456789abcdef"),
            ("JWT_ISSUER", "Autre.Auth"),
            ("JWT_AUDIENCE", "Autres.Services"),
        ]))
        .unwrap();
        assert_eq!(
            config.jwt_signing_key.as_deref(),
            Some("cle-de-test-livraison-0123456789abcdef")
        );
        assert_eq!(config.jwt_issuer, "Autre.Auth");
        assert_eq!(config.jwt_audience, "Autres.Services");
        let empty = Config::from_lookup(lookup_from(&[("JWT_SIGNING_KEY", " ")])).unwrap();
        assert_eq!(empty.jwt_signing_key, None);
    }

    #[test]
    fn debug_output_hides_the_signing_key() {
        let config = Config::from_lookup(lookup_from(&[(
            "JWT_SIGNING_KEY",
            "cle-de-test-livraison-0123456789abcdef",
        )]))
        .unwrap();
        assert!(!format!("{config:?}").contains("cle-de-test"));
    }

    #[test]
    fn reads_event_bus_settings() {
        let config = Config::from_lookup(lookup_from(&[
            ("EVENT_BUS_URL", "amqp://user:pass@rabbitmq:5672/%2f"),
            ("EVENT_BUS_EXCHANGE", "test.events"),
        ]))
        .unwrap();
        assert_eq!(config.event_bus_url, "amqp://user:pass@rabbitmq:5672/%2f");
        assert_eq!(config.event_bus_exchange, "test.events");
    }

    #[test]
    fn rejects_invalid_event_bus_url_without_leaking_it() {
        for value in [
            "pas une url",
            "amqps://user:secret@rabbitmq:5671",
            "http://rabbitmq",
        ] {
            let err = Config::from_lookup(lookup_from(&[("EVENT_BUS_URL", value)])).unwrap_err();
            assert!(matches!(
                err,
                ConfigError::Invalid {
                    name: "EVENT_BUS_URL",
                    ..
                }
            ));
            assert!(!err.to_string().contains("secret"));
        }
    }

    #[test]
    fn rejects_empty_exchange() {
        let err = Config::from_lookup(lookup_from(&[("EVENT_BUS_EXCHANGE", "")])).unwrap_err();
        assert!(matches!(
            err,
            ConfigError::Invalid {
                name: "EVENT_BUS_EXCHANGE",
                ..
            }
        ));
    }

    #[test]
    fn reads_values_from_environment() {
        let config = Config::from_lookup(lookup_from(&[
            ("PORT", "8080"),
            ("MONGO_URI", "mongodb://mongo:27017/?replicaSet=rs0"),
            ("MONGO_DB", "delivery_test"),
            ("CATALOGUE_URL", "http://host.docker.internal:3000"),
            ("CATALOGUE_TIMEOUT_MS", "500"),
        ]))
        .unwrap();
        assert_eq!(config.port, 8080);
        assert_eq!(config.mongo_uri, "mongodb://mongo:27017/?replicaSet=rs0");
        assert_eq!(config.mongo_db, "delivery_test");
        assert_eq!(
            config.catalogue_url.as_str(),
            "http://host.docker.internal:3000/"
        );
        assert_eq!(config.catalogue_timeout, Duration::from_millis(500));
    }

    #[test]
    fn rejects_invalid_catalogue_url() {
        for value in ["pas une url", "https://catalogue:3000"] {
            let err = Config::from_lookup(lookup_from(&[("CATALOGUE_URL", value)])).unwrap_err();
            assert!(matches!(
                err,
                ConfigError::Invalid {
                    name: "CATALOGUE_URL",
                    ..
                }
            ));
        }
    }

    #[test]
    fn rejects_invalid_catalogue_timeout() {
        for value in ["0", "-1", "abc"] {
            let err =
                Config::from_lookup(lookup_from(&[("CATALOGUE_TIMEOUT_MS", value)])).unwrap_err();
            assert!(matches!(
                err,
                ConfigError::Invalid {
                    name: "CATALOGUE_TIMEOUT_MS",
                    ..
                }
            ));
        }
    }

    #[test]
    fn rejects_non_numeric_port() {
        let err = Config::from_lookup(lookup_from(&[("PORT", "abc")])).unwrap_err();
        assert!(
            matches!(err, ConfigError::Invalid { name: "PORT", ref value, .. } if value == "abc")
        );
    }

    #[test]
    fn rejects_out_of_range_port() {
        let err = Config::from_lookup(lookup_from(&[("PORT", "70000")])).unwrap_err();
        assert!(matches!(err, ConfigError::Invalid { name: "PORT", .. }));
    }

    #[test]
    fn rejects_empty_database_name() {
        let err = Config::from_lookup(lookup_from(&[("MONGO_DB", "  ")])).unwrap_err();
        assert!(matches!(
            err,
            ConfigError::Invalid {
                name: "MONGO_DB",
                ..
            }
        ));
    }

    #[test]
    fn debug_output_hides_mongo_uri() {
        let config = Config::from_lookup(lookup_from(&[(
            "MONGO_URI",
            "mongodb://user:secret@mongo:27017",
        )]))
        .unwrap();
        let debug = format!("{config:?}");
        assert!(!debug.contains("secret"));
        assert!(!debug.contains("goodfood:goodfood"));
        assert!(debug.contains("<masqué>"));
    }

    #[test]
    fn listens_on_all_interfaces() {
        let config = Config::from_lookup(lookup_from(&[("PORT", "3002")])).unwrap();
        assert_eq!(config.socket_addr().to_string(), "0.0.0.0:3002");
    }
}
