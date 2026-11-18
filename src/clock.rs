//! Horloge du service. Les règles qui dépendent de l'heure courante la reçoivent en
//! paramètre : les tests utilisent une heure fixe au lieu de l'heure réelle.

use chrono::{DateTime, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    /// Heure réelle du système.
    System,
    /// Heure figée (tests).
    Fixed(DateTime<Utc>),
}

impl Clock {
    pub fn now(&self) -> DateTime<Utc> {
        match self {
            Clock::System => Utc::now(),
            Clock::Fixed(at) => *at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_clock_always_returns_the_same_time() {
        let at = DateTime::parse_from_rfc3339("2026-11-18T10:00:00Z")
            .unwrap()
            .to_utc();
        let clock = Clock::Fixed(at);
        assert_eq!(clock.now(), at);
        assert_eq!(clock.now(), at);
    }
}
