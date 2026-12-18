# GoodFood — Microservice Livraison

Microservice **Livraison** du projet de refonte e-commerce **GoodFood**.
Il organise la livraison des commandes : prise en charge par un livreur, suivi de l'état de
la livraison pour le client et gestion logistique côté franchisé. Il est exposé aux autres
briques du SI via l'API Gateway (Kong).

> Contexte, périmètre fonctionnel et choix d'architecture : voir [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
> Conventions de branches, commits et PR : voir [CONTRIBUTING.md](CONTRIBUTING.md).

> ⚠️ **Projet en cours.** Disponible (SCRUM-103) : les créneaux de livraison d'un restaurant
> et la création des livraisons à partir des événements de la Commande. Le suivi de la
> livraison (SCRUM-104) arrive ensuite.

## Stack

| Élément           | Choix                                              |
| ----------------- | -------------------------------------------------- |
| Langage           | Rust ≥ 1.89, édition 2024                          |
| Framework HTTP    | Axum 0.8 (runtime Tokio)                           |
| Base de données   | MongoDB 8 (base dédiée au service, driver officiel `mongodb`) |
| Événements        | RabbitMQ 4 (AMQP), client `lapin`                  |
| Documentation API | OpenAPI / Swagger UI (`utoipa`)                    |
| Logs              | `tracing`, sortie JSON ; `request_id` = `X-Kong-Request-Id` de Kong, transmis au Catalogue |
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

L'API répond sur <http://localhost:3002>, MongoDB sur `localhost:27019` et RabbitMQ sur
`localhost:5673` (interface de gestion : <http://localhost:15673>, goodfood / goodfood).
Le premier lancement compile les dépendances dans l'image (quelques minutes) ; les suivants
sont rapides.

> Les ports **3002**, **27019**, **5673** et **15673** évitent les conflits avec le Catalogue
> (3000), la Commande (3001, 27018, 5672, 15672) et un MongoDB installé sur la machine (27017).
> Ils se changent avec `APP_EXPOSED_PORT`, `MONGO_EXPOSED_PORT`, `RABBITMQ_EXPOSED_PORT` et
> `RABBITMQ_MANAGEMENT_EXPOSED_PORT`.

MongoDB tourne en **replica set à un nœud** (`rs0`), initialisé automatiquement au premier
démarrage : c'est nécessaire pour les transactions multi-documents et les change streams.

### Accès par l'API Gateway (Kong)

L'API est rattachée au réseau Docker partagé **`goodfood`** sous le nom `delivery`. Avec
l'API Gateway lancée depuis son dépôt (`GoodFoodTeam2/gateway`, `docker compose up -d`), les
routes sont accessibles sous le préfixe `/delivery`, retiré par Kong avant de transmettre :

```bash
curl http://localhost:8000/delivery/v1/health   # → delivery:3002/v1/health
```

Les clients (web, mobile, administration) passent toujours par Kong ; l'accès direct sur le
port 3002 ne sert qu'au développement. Le réseau `goodfood` est créé par le premier projet
démarré (Livraison, Kong ou un autre microservice), dans n'importe quel ordre.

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
docker compose up -d mongo rabbitmq   # lancer uniquement la base et le bus (API ou tests en local)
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
| `GET /v1/health` | `200` `{"status":"ok","database":"up","eventBus":"up"}` si tout répond ; `200` avec `"status":"degraded"` si RabbitMQ est injoignable (l'API fonctionne encore) ; `503` si MongoDB est injoignable |
| `GET /v1/restaurants/{restaurantId}/delivery-slots?date=AAAA-MM-JJ` | Créneaux de livraison proposés au client lors de la commande (voir ci-dessous) |
| `GET /v1/orders/{orderId}/delivery` | Suivi de la livraison d'une commande (jeton requis) |
| `GET /v1/deliveries/{deliveryId}` | Détail d'une livraison (jeton requis) |
| `POST /v1/deliveries/{deliveryId}/status` | Fait avancer une livraison : en préparation, en cours, livrée, échec (livreur affecté, franchisé du restaurant, administrateur) |
| `GET /v1/deliveries/available` | Commandes prêtes sans livreur, sans adresse ni contact du client (livreur) |
| `POST /v1/deliveries/{deliveryId}/claim` | Réserve une commande prête : le livreur se l'affecte (livreur) |
| `DELETE /v1/deliveries/{deliveryId}/claim` | Désistement du livreur avant son départ (livreur) |
| `GET /v1/deliveries/mine` | Livraisons du livreur pas encore terminées (livreur) |
| `GET /v1/back-office/restaurants/{restaurantId}/deliveries` | Livraisons du restaurant par créneau et par statut, retards (franchisé, administrateur) |
| `PUT /v1/back-office/restaurants/{restaurantId}/deliveries/{deliveryId}/courier` | Affecte un livreur à la livraison (franchisé, administrateur) |
| `DELETE /v1/back-office/restaurants/{restaurantId}/deliveries/{deliveryId}/courier` | Retire le livreur affecté (franchisé, administrateur) |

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

### Authentification

Jetons du service Auth : `Authorization: Bearer <JWT>` signé en **HS256** avec la clé
partagée `JWT_SIGNING_KEY` (même valeur que dans l'Auth et Kong). Vérifiés : signature,
`exp`, `nbf`, `iss` (`GoodFood.Auth`) et `aud` (`GoodFood.Services`). Le jeton porte `sub`
(UUID de l'utilisateur), `role` (`Client`, `Franchise`, `Admin` ou `Courier` pour le
livreur) et, pour un franchisé, `restaurant_id` (UUID de
son restaurant ; un jeton de franchisé sans ce claim est refusé). `InternalService` n'a
aucune route ici. Kong vérifie déjà le jeton ; la Livraison le vérifie aussi et applique les
droits fins. Sans clé configurée, ces routes répondent `401`.

| Rôle | Consulte | Fait avancer |
| ---- | -------- | ------------ |
| client | ses livraisons | — (`403`) |
| franchisé | les livraisons de son restaurant | les livraisons de son restaurant |
| livreur | les livraisons qui lui sont affectées ; les commandes disponibles par la liste dédiée, sans adresse ni contact | les livraisons qui lui sont affectées |
| administrateur | toutes | toutes |

Une livraison à laquelle l'utilisateur n'a pas accès répond `404`, sans révéler qu'elle existe.
Les routes du back-office répondent `403` à un client, à un livreur, et au franchisé d'un
autre restaurant (comme la Commande).

### Suivi d'une livraison

`GET /v1/orders/{orderId}/delivery` renvoie le statut, l'heure estimée (`scheduledAt`, début du
créneau retenu), la frise des étapes (`statusHistory`, avec l'heure de chaque étape),
l'adresse, le contact et les frais de livraison.

| Statut | Signification | Déclenché par |
| ------ | ------------- | ------------- |
| `pending_payment` | commande validée, pas encore payée | `order.created` |
| `scheduled` | planifiée sur le créneau retenu | `order.status_changed` → `paid` |
| `preparing` | en préparation au restaurant | `order.status_changed` → `preparing`, ou route de statut |
| `ready` | commande prête, en attente du livreur | `order.status_changed` → `completed` (préparation terminée) |
| `in_delivery` | livreur en route (seulement depuis `ready`) | route de statut |
| `delivered` | livrée | route de statut |
| `failed` | échec de livraison (raison obligatoire) | route de statut |
| `cancelled` | commande annulée (impossible une fois la commande prête) | `order.status_changed` → `cancelled` |

`POST /v1/deliveries/{deliveryId}/status` avec `{"status": "failed", "reason": "Client absent"}` :
`200` (y compris si la livraison est déjà dans ce statut), `403` pour un client, `404` pour un
livreur à qui la livraison n'est pas affectée, `409` si la transition est impossible (ex.
`preparing` → `in_delivery` : la commande n'est pas prête) ou si la livraison part
(`in_delivery`) sans livreur affecté, `422` si le statut est inconnu (`ready` vient de la
Commande, pas de cette route) ou si la raison d'un échec manque.

Chaque livraison porte aussi `courierId` / `courierAssignedAt` (livreur affecté, `null` sinon),
`late` et `delayMinutes` (voir ci-dessous).

La route client `GET /v1/deliveries/{deliveryId}/tracking` inclut les coordonnées facultatives
`address.latitude` et `address.longitude` lorsque la commande les a fournies.

### Logistique du franchisé (back-office)

`GET /v1/back-office/restaurants/{restaurantId}/deliveries` liste les livraisons du
restaurant **par créneau croissant**, paginées (`{"items", "page", "limit", "total",
"totalPages"}`, comme les listes de la Commande). Filtres combinables :

| Paramètre | Effet |
| --------- | ----- |
| `status` | statut, répétable : `?status=scheduled&status=preparing` ; `?status=failed` pour les échecs |
| `from`, `to` | créneaux qui commencent dans `[from, to[` (ISO 8601), ex. le service du midi |
| `late=true` | livraisons pas encore livrées dont le créneau est dépassé |
| `assigned` | `false` : livraisons à affecter ; `true` : déjà affectées |
| `page`, `limit` | page à partir de 1 (défaut 1), taille de 1 à 100 (défaut 20) |

Erreurs : `400` paramètre invalide ou inconnu, restaurant qui n'est pas un UUID ou période vide.

**Retards** : une livraison planifiée, en préparation, prête ou en cours est en retard (`late: true`)
dès que son créneau de 15 minutes est terminé (`scheduledAt` + 15 min) ; `delayMinutes` donne
le retard en minutes entamées. Une livraison livrée garde le retard qu'elle avait à la
livraison. Les livraisons en attente de paiement, en échec ou annulées ne sont jamais en
retard ; les échecs se suivent avec `?status=failed` et leur raison (`statusHistory`).

**Affectation d'un livreur** : `PUT …/deliveries/{deliveryId}/courier` avec
`{"courierId": "<UUID du livreur>"}` affecte ou remplace le livreur ; `DELETE` le retire.
Possible seulement quand la livraison est planifiée, en préparation ou prête (`409` sinon) ;
réaffecter le même livreur est sans effet. Le livreur affecté est le seul livreur à pouvoir
faire avancer la livraison, et une livraison ne part qu'avec un livreur. L'affectation n'est
pas publiée sur l'Event Bus.

### Parcours du livreur

Routes réservées au rôle `Courier` (`403` pour les autres rôles).

- `GET /v1/deliveries/available` : commandes **prêtes** (`ready`) sans livreur, par créneau
  croissant, paginées comme les autres listes ; filtre facultatif `restaurantId` (UUID).
  Chaque commande montre `orderNumber`, `restaurantId`, `scheduledAt`, `postalCode`, `city`,
  `countryIsoCode`, `late` et `delayMinutes`, mais ni l'adresse complète ni le contact du
  client : ils ne sont lisibles qu'une fois la livraison réservée.
- `POST /v1/deliveries/{deliveryId}/claim` : réserve la commande ; `200` avec le détail
  complet. Répéter la requête est sans effet. `409` si un autre livreur l'a déjà (de deux
  réservations simultanées, une seule réussit) ou si la commande n'est pas prête.
- `DELETE /v1/deliveries/{deliveryId}/claim` : désistement tant que le livreur n'est pas
  parti ; `204`, la commande redevient disponible. `404` si la livraison ne lui est pas
  affectée, `409` s'il est déjà parti.
- `GET /v1/deliveries/mine` : ses livraisons planifiées, en préparation, prêtes ou en cours,
  par créneau, avec le détail complet dont les articles. Le paramètre `includeDelivered=true`
  ajoute les courses déjà livrées par ce livreur.

Ensuite, le livreur récupère la commande et la livre avec la route de statut
(`in_delivery`, puis `delivered` ou `failed`) et envoie sa position pendant la livraison.

## Résilience (SCRUM-126)

Kong attend la Livraison 10 s au plus (`504` au-delà) et l'écarte après 3 échecs de
`GET /v1/health` (une vérification toutes les 5 s, 2 s accordées à chacune).

| Dépendance | Délai | En cas d'échec |
| ---------- | ----- | -------------- |
| MongoDB | 2 s pour trouver le serveur ; ping de santé limité à 2 s (une connexion ouverte mais figée répondrait sinon après ~20 s) | `GET /v1/health` répond `503` : Kong écarte la Livraison |
| Catalogue | 3 s (`CATALOGUE_TIMEOUT_MS`) | erreur de la requête |
| RabbitMQ | hors requête : outbox et reconnexion | santé `degraded` mais `200` : la Livraison reste joignable |

Arrêt propre sur `SIGTERM` (requêtes en cours terminées). Aucun état en mémoire entre deux
requêtes (positions des livreurs en base) : plusieurs instances peuvent tourner derrière Kong.

## Événements de commande

La Livraison reçoit les événements de la Commande sur RabbitMQ (exchange `goodfood.events`,
file `delivery.order-events`) :

- `order.created` : création de la livraison (`pending_payment`) sur le créneau demandé
  (`delivery.requestedAt`) ou, sans créneau, au premier créneau disponible. Un créneau
  incohérent avec les horaires du restaurant est **refusé** : pas de livraison, message dans
  la file d'erreurs `delivery.order-events.dead-letter` ;
- `order.status_changed` : `paid` → livraison planifiée (`scheduled`), `preparing` → en
  préparation, `completed` (préparation terminée) → commande prête (`ready`), `cancelled` →
  livraison annulée.

Les livraisons sont stockées dans la collection `deliveries` (une par commande).

En retour, chaque changement de statut d'une livraison est publié sur `goodfood.events` sous
`delivery.status_changed` (pour la Commande et le Reporting). Le statut et l'événement sont
écrits dans la même transaction (outbox `delivery_events`), puis un relais publie les
événements en attente : aucun n'est perdu si RabbitMQ est indisponible. Les transactions
demandent un replica set MongoDB (`rs0` dans `docker compose`, replica set à un nœud en CI).
Contrat détaillé, erreurs et demande faite à la Commande : [docs/EVENTS.md](docs/EVENTS.md).

## Développement sans Docker pour l'API

```bash
docker compose up -d mongo rabbitmq   # la base et le bus restent dans Docker
cargo run                    # lit .env : MONGO_URI=mongodb://localhost:27019/?directConnection=true
```

Si MongoDB ne répond pas, le service démarre quand même et `/v1/health` renvoie `503`.
Si RabbitMQ ne répond pas, le service démarre et réessaie de s'y connecter en tâche de fond.

### Le Catalogue

Les créneaux dépendent des horaires des restaurants, lus dans le **Catalogue**
(dépôt `GoodFoodTeam2/catalogue`). Pour des données réelles, lancer le Catalogue sur la même
machine (`docker compose watch` puis `docker compose exec api npm run seed` dans son dépôt) :
la Livraison le joint sur `localhost:3000`, ou `catalogue:3000` depuis Docker (réseau partagé
`goodfood`, où le Catalogue a l'alias `catalogue`).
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
| `CATALOGUE_URL_FROM_DOCKER`  | `http://catalogue:3000` | URL du Catalogue utilisée par le conteneur `api` |
| `CATALOGUE_TIMEOUT_MS`       | 3000       | Délai maximal d'un appel au Catalogue                      |
| `EVENT_BUS_URL`              | `amqp://goodfood:goodfood@localhost:5673/%2f` | URL de RabbitMQ (amqp uniquement, appel interne) |
| `EVENT_BUS_URL_FROM_DOCKER`  | `amqp://goodfood:goodfood@rabbitmq:5672/%2f` | URL de RabbitMQ utilisée par le conteneur `api` |
| `EVENT_BUS_EXCHANGE`         | goodfood.events | Exchange commun des événements                       |
| `JWT_SIGNING_KEY`            | —          | Clé HS256 partagée avec le service Auth (même valeur que son `JWT_SIGNING_KEY`), au moins 32 caractères. Absente : routes authentifiées en `401` |
| `JWT_ISSUER`                 | GoodFood.Auth | Émetteur attendu des jetons (`iss`) |
| `JWT_AUDIENCE`               | GoodFood.Services | Audience attendue des jetons (`aud`) |
| `RABBITMQ_USER`, `RABBITMQ_PASSWORD` | goodfood | Compte RabbitMQ de développement                     |
| `RABBITMQ_EXPOSED_PORT`      | 5673       | Port AMQP de RabbitMQ sur la machine hôte                  |
| `RABBITMQ_MANAGEMENT_EXPOSED_PORT` | 15673 | Interface de gestion de RabbitMQ sur la machine hôte     |

## Commandes cargo

| Commande                                    | Rôle                                        |
| ------------------------------------------- | ------------------------------------------- |
| `cargo run`                                 | Compiler et lancer le service               |
| `cargo build --release`                     | Compiler la version optimisée dans `target/release/` |
| `cargo clippy --all-targets -- -D warnings` | Lint (tout warning est une erreur, comme en CI) |
| `cargo fmt --all`                           | Formater le code                            |
| `cargo fmt --all --check`                   | Vérifier le formatage sans modifier         |
| `cargo nextest run`                         | Tests (comme en CI) ; `cargo test` sinon    |
| `cargo llvm-cov nextest --fail-under-lines 85` | Tests avec seuil de couverture (CI)      |
| `cargo audit`                               | Failles connues des dépendances (RustSec), comme en CI |

Les tests d'intégration ont besoin de MongoDB et de RabbitMQ : lancer
`docker compose up -d mongo rabbitmq` avant (ou définir `MONGO_URI` et `EVENT_BUS_URL`).
Chaque test d'événements utilise son propre exchange, sa propre file et sa propre base,
supprimés à la fin.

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
| `test`   | Tests unitaires et d'intégration, avec MongoDB et RabbitMQ de test    |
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
  auth.rs           authentification par les jetons du service Auth (JWT HS256)
  health.rs         route de santé
  openapi.rs        documentation OpenAPI / Swagger UI
  request_log.rs    une ligne de log par requête, avec l'identifiant de requête de Kong
  slots/            créneaux de livraison : règles (rules.rs) et route (routes.rs)
  deliveries/       livraisons : statuts, planification, document, accès MongoDB, autorisations,
                    routes, logistique du franchisé (logistics.rs) et back-office (back_office.rs)
  events/           événements : reçus de la Commande (format, topologie, traitement, consommateur)
                    et publiés (delivery_events.rs, outbox.rs, relay.rs)
tests/api/          tests d'intégration (appellent app() sans ouvrir de port)
docs/               documentation projet (architecture, événements)
.github/            pipeline CI
Dockerfile          images development / production
docker-compose.yml  environnement de dev (API + MongoDB + Mongo Express + RabbitMQ)
CLAUDE.md           contexte pour les assistants de code
```
