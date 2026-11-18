//! Configuration du service, lue une seule fois au démarrage depuis les variables
//! d'environnement.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::ParseIntError;

/// Port d'écoute par défaut. 3000 et 3001 sont pris par le Catalogue et la Commande.
pub const DEFAULT_PORT: u16 = 3002;

/// Configuration typée du service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Port d'écoute HTTP (variable `PORT`).
    pub port: u16,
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

        Ok(Self { port })
    }

    /// Adresse d'écoute : toutes les interfaces, sur le port configuré.
    pub fn socket_addr(&self) -> SocketAddr {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), self.port)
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
    fn uses_default_port_when_unset() {
        let config = Config::from_lookup(lookup_from(&[])).unwrap();
        assert_eq!(config.port, DEFAULT_PORT);
    }

    #[test]
    fn reads_port_from_environment() {
        let config = Config::from_lookup(lookup_from(&[("PORT", "8080")])).unwrap();
        assert_eq!(config.port, 8080);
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
    fn listens_on_all_interfaces() {
        let config = Config { port: 3002 };
        assert_eq!(config.socket_addr().to_string(), "0.0.0.0:3002");
    }
}
