# GoodFood — Microservice Livraison

Microservice **Livraison** du projet de refonte e-commerce **GoodFood**.
Il organise la livraison des commandes : prise en charge par un livreur, suivi de l'état de
la livraison pour le client et gestion logistique côté franchisé. Il est exposé aux autres
briques du SI via l'API Gateway (Kong).

> Contexte, périmètre fonctionnel et choix d'architecture : voir [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
> Conventions de branches, commits et PR : voir [CONTRIBUTING.md](CONTRIBUTING.md).

> ⚠️ **Projet en démarrage.** Seul le serveur HTTP est en place (route de santé) :
> pas encore de base de données, d'événements ni d'environnement Docker. Les sections
> correspondantes seront ajoutées avec le code.

## Stack

| Élément          | Choix                                             |
| ---------------- | ------------------------------------------------- |
| Langage          | Rust stable, édition 2024                         |
| Framework HTTP   | Axum 0.8 (runtime Tokio)                          |
| Logs             | `tracing`, sortie JSON                            |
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
curl http://localhost:3002/v1/health   # {"status":"ok"}
```

L'API répond sur <http://localhost:3002>. Le port **3002** évite les conflits avec le
Catalogue (3000) et la Commande (3001) ; il se change avec `PORT`.
`Ctrl+C` (ou `SIGTERM`, envoyé par Docker) arrête le serveur proprement : les requêtes en
cours se terminent avant la sortie.

## API

Toutes les routes sont versionnées (`/v1`).

| Route            | Rôle                                                   |
| ---------------- | ------------------------------------------------------ |
| `GET /v1/health` | Vérifie que le service répond : `{"status":"ok"}`      |

## Variables d'environnement

| Variable   | Défaut | Rôle                                                         |
| ---------- | ------ | ------------------------------------------------------------ |
| `PORT`     | 3002   | Port d'écoute HTTP. Une valeur invalide arrête le service au démarrage |
| `RUST_LOG` | info   | Niveau des logs (`debug`, `warn`…, ou par module : `delivery=debug`) |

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
  lib.rs        routeur de l'application (app())
  main.rs       démarrage : logs, configuration, arrêt propre
  config.rs     configuration lue depuis les variables d'environnement
  health.rs     route de santé
tests/          tests d'intégration (appellent app() sans ouvrir de port)
docs/           documentation projet (architecture, décisions)
.github/        pipeline CI
Cargo.toml      manifeste du projet et dépendances
CLAUDE.md       contexte pour les assistants de code
```
