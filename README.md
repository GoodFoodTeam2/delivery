# GoodFood — Microservice Livraison

Microservice **Livraison** du projet de refonte e-commerce **GoodFood**.
Il organise la livraison des commandes : prise en charge par un livreur, suivi de l'état de
la livraison pour le client et gestion logistique côté franchisé. Il est exposé aux autres
briques du SI via l'API Gateway (Kong).

> Contexte, périmètre fonctionnel et choix d'architecture : voir [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
> Conventions de branches, commits et PR : voir [CONTRIBUTING.md](CONTRIBUTING.md).

> ⚠️ **Projet en cours.** Disponible : les créneaux de livraison d'un restaurant (SCRUM-103).
> La création des livraisons à partir des événements de commande arrive ensuite.

## Stack

| Élément           | Choix                                              |
| ----------------- | -------------------------------------------------- |
| Langage           | Rust ≥ 1.89, édition 2024                          |
| Framework HTTP    | Axum 0.8 (runtime Tokio)                           |
| Base de données   | MongoDB 8 (base dédiée au service, driver officiel `mongodb`) |
| Événements        | RabbitMQ (AMQP), client à choisir                  |
| Documentation API | OpenAPI / Swagger UI (`utoipa`)                    |
| Logs              | `tracing`, sortie JSON                             |
| Conteneurisation  | Docker / Docker Compose                            |
| Tests             | `cargo test` / cargo-nextest                       |
| Qualité           | Clippy + rustfmt                                   |
| CI                | GitHub Actions                                     |

## Prérequis

- [Docker Desktop](https://www.docker.com/products/docker-desktop/) avec Docker Compose **≥ 2.22** (nécessaire pour `docker compose watch`)
- [Rust](https://www.rust-lang.org/fr/tools/install) ≥ 1.89, installé avec `rustup` (Clippy et
  rustfmt sont inclus dans le profil par défaut) : pour lancer les commandes en dehors de
  Docker (lint, tests, IDE)
- [cargo-nextest](https://nexte.st/) (facultatif, utilisé par la CI) :
  `cargo install cargo-nextest --locked`

## Démarrage rapide (Docker)

```bash
# 1. Copier la configuration locale (à faire une seule fois)
cp .env.example .env

# 2. Lancer l'API et la base en mode développement, avec rechargement automatique
docker compose watch
```

L'API répond sur <http://localhost:3002> et MongoDB sur `localhost:27019`.
Le premier lancement compile les dépendances dans l'image (quelques minutes) ; les suivants
sont rapides.

> Les ports **3002** et **27019** évitent les conflits avec le Catalogue (3000), la Commande
> (3001 et 27018) et un MongoDB installé sur la machine (27017). Ils se changent avec
> `APP_EXPOSED_PORT` et `MONGO_EXPOSED_PORT`.

MongoDB tourne en **replica set à un nœud** (`rs0`), initialisé automatiquement au premier
démarrage : c'est nécessaire pour les transactions multi-documents et les change streams.

### Consulter la base avec Mongo Express

Mongo Express (interface web) démarre avec les autres services sur <http://localhost:8083>.
Le port se change avec `MONGO_EXPRESS_EXPOSED_PORT`.

### Comment fonctionne le rechargement

`docker compose watch` surveille les fichiers du projet :

| Fichier modifié            | Action                                                          |
| -------------------------- | --------------------------------------------------------------- |
| `src/**`                   | copié dans le conteneur, qui redémarre ; `cargo run` recompile le service |
| `tests/**`                 | copié dans le conteneur                                         |
| `Cargo.toml`, `Cargo.lock` | image reconstruite (nouvelles dépendances compilées)            |

### Commandes utiles

```bash
docker compose up -d mongo         # lancer uniquement la base (API ou tests en local)
docker compose logs -f api         # suivre les logs de l'API
docker compose exec mongo mongosh delivery   # console MongoDB
docker compose down                # arrêter (les données sont conservées)
docker compose down -v             # arrêter ET supprimer les données de la base
```

## API

Documentation interactive (Swagger) : <http://localhost:3002/docs/>
(spécification OpenAPI brute : <http://localhost:3002/docs-json>).

Toutes les routes métier sont versionnées (`/v1`).

| Route            | Rôle                                                                |
| ---------------- | ------------------------------------------------------------------- |
| `GET /v1/health` | `200` `{"status":"ok","database":"up"}` si le service et sa base répondent, `503` `{"status":"degraded","database":"down"}` si MongoDB est injoignable |
| `GET /v1/restaurants/{restaurantId}/delivery-slots?date=AAAA-MM-JJ` | Créneaux de livraison proposés au client lors de la commande (voir ci-dessous) |

Chaque requête produit une ligne de log JSON (méthode, chemin, statut, durée).
Les erreurs suivent le format des services NestJS :
`{"statusCode": 404, "message": "Restaurant introuvable", "error": "Not Found"}`.

### Créneaux de livraison

`GET /v1/restaurants/smash-capitole/delivery-slots?date=2026-11-20`

`restaurantId` accepte l'identifiant (UUID) ou le slug du restaurant ; `date` est facultative
(par défaut : aujourd'hui, dans le fuseau du restaurant).

```json
{
  "restaurantId": "01a181e3-dd36-735f-8c45-f1c0669670fe",
  "date": "2026-11-20",
  "timezone": "Europe/Paris",
  "slots": [
    { "startsAt": "2026-11-20T11:15:00+01:00", "endsAt": "2026-11-20T11:30:00+01:00" }
  ]
}
```

Règles (horaires, fuseau et temps de préparation lus dans le Catalogue) :

- un créneau toutes les 15 minutes, aligné sur :00, :15, :30, :45 en heure locale ;
- premier créneau d'un service : ouverture + temps de préparation (arrondi au quart d'heure
  suivant) ; dernier : l'heure de fermeture ;
- au plus tôt : maintenant + temps de préparation + 15 minutes de trajet ;
- jusqu'à 7 jours à l'avance (aujourd'hui + 6 jours).

`slots` vide : restaurant fermé ou plus de créneau ce jour-là. Erreurs : `400` date mal
formée, `404` restaurant inconnu, `422` date passée ou au-delà de 7 jours, `503` Catalogue
indisponible. `startsAt` est la valeur à transmettre à la commande.

## Développement sans Docker pour l'API

```bash
docker compose up -d mongo   # la base reste dans Docker
cargo run                    # lit .env : MONGO_URI=mongodb://localhost:27019/?directConnection=true
```

Si MongoDB ne répond pas, le service démarre quand même et `/v1/health` renvoie `503`.

### Le Catalogue

Les créneaux dépendent des horaires des restaurants, lus dans le **Catalogue**
(dépôt `GoodFoodTeam2/catalogue`). Pour des données réelles, lancer le Catalogue sur la même
machine (`docker compose watch` puis `docker compose exec api npm run seed` dans son dépôt) :
la Livraison le joint sur `localhost:3000`, ou `host.docker.internal:3000` depuis Docker.
`Ctrl+C` (ou `SIGTERM`, envoyé par Docker) arrête le serveur proprement.

## Variables d'environnement

Définies dans `.env` (copie de [.env.example](.env.example), jamais commité). `cargo run` lit
aussi ce fichier ; une variable déjà définie dans l'environnement est prioritaire.

| Variable                     | Défaut     | Rôle                                                       |
| ---------------------------- | ---------- | ---------------------------------------------------------- |
| `PORT`                       | 3002       | Port d'écoute de l'API. Une valeur invalide arrête le service au démarrage |
| `APP_EXPOSED_PORT`           | 3002       | Port de l'API exposé sur la machine hôte (Docker)          |
| `RUST_LOG`                   | info       | Niveau des logs (`debug`, `warn`…, ou par module : `delivery=debug`) |
| `MONGO_URI`                  | `mongodb://localhost:27019/?directConnection=true` | Chaîne de connexion MongoDB (dans Docker : `mongo:27017`) |
| `MONGO_DB`                   | delivery   | Nom de la base                                             |
| `MONGO_EXPOSED_PORT`         | 27019      | Port MongoDB exposé sur la machine hôte                    |
| `MONGO_EXPRESS_EXPOSED_PORT` | 8083       | Port de Mongo Express sur la machine hôte                  |
| `CATALOGUE_URL`              | `http://localhost:3000` | URL du Catalogue (http uniquement, appel interne)  |
| `CATALOGUE_URL_FROM_DOCKER`  | `http://host.docker.internal:3000` | URL du Catalogue utilisée par le conteneur `api` |
| `CATALOGUE_TIMEOUT_MS`       | 3000       | Délai maximal d'un appel au Catalogue                      |

## Commandes cargo

| Commande                                    | Rôle                                        |
| ------------------------------------------- | ------------------------------------------- |
| `cargo run`                                 | Compiler et lancer le service               |
| `cargo build --release`                     | Compiler la version optimisée dans `target/release/` |
| `cargo clippy --all-targets -- -D warnings` | Lint (tout warning est une erreur, comme en CI) |
| `cargo fmt --all`                           | Formater le code                            |
| `cargo fmt --all --check`                   | Vérifier le formatage sans modifier         |
| `cargo nextest run`                         | Tests (comme en CI) ; `cargo test` sinon    |

Les tests d'intégration ont besoin de MongoDB : lancer `docker compose up -d mongo` avant
(ou définir `MONGO_URI` vers une autre base de test).

## Image de production

Le `Dockerfile` contient une cible `production` : image minimale *distroless* (le binaire,
la libc et les certificats, sans shell), utilisateur non root.

```bash
docker build --target production -t goodfood/delivery .
```

## CI

Le workflow `.github/workflows/workflow.yml` tourne sur chaque push vers `develop` ou `main`
et sur chaque PR vers ces branches :

| Job      | Vérification                                                          |
| -------- | --------------------------------------------------------------------- |
| `lint`   | Clippy, tout warning est une erreur                                   |
| `format` | rustfmt                                                               |
| `test`   | Tests unitaires et d'intégration, avec une base MongoDB de test       |
| `msrv`   | Compilation avec Rust 1.89, la version minimale déclarée              |
| `docker` | Build de l'image de production, démarrage de `docker compose`, appel de `/v1/health` sur les deux. **Seulement sur les PR vers `main`** (job long, ~7 min) |

## Organisation du dépôt

```
src/                code source Rust
  lib.rs            routeur de l'application (app()) et état partagé (AppState)
  main.rs           démarrage : .env, logs, configuration, base, arrêt propre
  config.rs         configuration lue depuis les variables d'environnement
  database.rs       connexion à MongoDB
  catalogue.rs      client du Catalogue (horaires, fuseau, temps de préparation)
  clock.rs          horloge, figée dans les tests
  error.rs          format des réponses d'erreur
  health.rs         route de santé
  openapi.rs        documentation OpenAPI / Swagger UI
  slots/            créneaux de livraison : règles (rules.rs) et route (routes.rs)
tests/api/          tests d'intégration (appellent app() sans ouvrir de port)
docs/               documentation projet (architecture, décisions)
.github/            pipeline CI
Dockerfile          images development / production
docker-compose.yml  environnement de dev (API + MongoDB + Mongo Express)
CLAUDE.md           contexte pour les assistants de code
```
