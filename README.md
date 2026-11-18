# GoodFood — Microservice Livraison

Microservice **Livraison** du projet de refonte e-commerce **GoodFood**.
Il organise la livraison des commandes : prise en charge par un livreur, suivi de l'état de
la livraison pour le client et gestion logistique côté franchisé. Il est exposé aux autres
briques du SI via l'API Gateway (Kong).

> Contexte, périmètre fonctionnel et choix d'architecture : voir [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
> Conventions de branches, commits et PR : voir [CONTRIBUTING.md](CONTRIBUTING.md).

> ⚠️ **Projet en démarrage.** Le dépôt ne contient pour l'instant qu'un squelette Rust :
> pas encore d'API, de base de données ni d'environnement Docker. Les sections
> correspondantes seront ajoutées avec le code.

## Stack

| Élément          | Choix                                             |
| ---------------- | ------------------------------------------------- |
| Langage          | Rust stable, édition 2024                         |
| Framework HTTP   | à choisir                                         |
| Base de données  | MongoDB (base dédiée au service), driver à choisir |
| Événements       | RabbitMQ (AMQP), client à choisir                 |
| Tests            | `cargo test` / cargo-nextest                      |
| Qualité          | Clippy + rustfmt                                  |
| CI               | GitHub Actions                                    |

## Prérequis

- [Rust](https://www.rust-lang.org/fr/tools/install) stable ≥ 1.85 (nécessaire pour l'édition 2024),
  installé avec `rustup` (Clippy et rustfmt sont inclus dans le profil par défaut)
- [cargo-nextest](https://nexte.st/) (facultatif, utilisé par la CI) :
  `cargo install cargo-nextest --locked`

## Démarrage rapide

```bash
cargo run
```

## Commandes cargo

| Commande                                    | Rôle                                        |
| ------------------------------------------- | ------------------------------------------- |
| `cargo run`                                 | Compiler et lancer le service               |
| `cargo build --release`                     | Compiler la version optimisée dans `target/release/` |
| `cargo clippy --all-targets -- -D warnings` | Lint (tout warning est une erreur, comme en CI) |
| `cargo fmt --all`                           | Formater le code                            |
| `cargo fmt --all --check`                   | Vérifier le formatage sans modifier         |
| `cargo nextest run`                         | Tests (comme en CI) ; `cargo test` sinon    |

## CI

Le workflow `.github/workflows/workflow.yml` enchaîne Clippy, le formatage puis les tests
sur chaque push vers `develop` ou `main` et sur chaque PR vers ces branches.

## Organisation du dépôt

```
src/            code source Rust
docs/           documentation projet (architecture, décisions)
.github/        pipeline CI
Cargo.toml      manifeste du projet et dépendances
CLAUDE.md       contexte pour les assistants de code
```
