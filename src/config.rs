//! Configuration du service, lue une seule fois au démarrage depuis les variables
//! d'environnement.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::ParseIntError;

/// Port d'écoute par défaut. 3000 et 3001 sont pris par le Catalogue et la Commande.
pub const DEFAULT_PORT: u16 = 3002;

/// URI MongoDB par défaut : la base lancée par `docker compose`, vue depuis la machine hôte.
pub const DEFAULT_MONGO_URI: &str = "mongodb://localhost:27019/?directConnection=true";

/// Nom de la base par défaut.
pub const DEFAULT_MONGO_DB: &str = "delivery";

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

        Ok(Self {
            port,
            mongo_uri,
            mongo_db,
        })
    }

    /// Adresse d'écoute : toutes les interfaces, sur le port configuré.
    pub fn socket_addr(&self) -> SocketAddr {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), self.port)
    }
}

/// Masque l'URI MongoDB, qui peut contenir un mot de passe.
impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("port", &self.port)
            .field("mongo_uri", &"<masqué>")
            .field("mongo_db", &self.mongo_db)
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
    }

    #[test]
    fn reads_values_from_environment() {
        let config = Config::from_lookup(lookup_from(&[
            ("PORT", "8080"),
            ("MONGO_URI", "mongodb://mongo:27017/?replicaSet=rs0"),
            ("MONGO_DB", "delivery_test"),
        ]))
        .unwrap();
        assert_eq!(config.port, 8080);
        assert_eq!(config.mongo_uri, "mongodb://mongo:27017/?replicaSet=rs0");
        assert_eq!(config.mongo_db, "delivery_test");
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
        assert!(debug.contains("<masqué>"));
    }

    #[test]
    fn listens_on_all_interfaces() {
        let config = Config::from_lookup(lookup_from(&[("PORT", "3002")])).unwrap();
        assert_eq!(config.socket_addr().to_string(), "0.0.0.0:3002");
    }
}
