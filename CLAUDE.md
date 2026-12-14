# CLAUDE.md

Contexte pour les assistants de code travaillant sur ce dépôt.

## Projet

Microservice **Livraison** de GoodFood (Rust ≥ 1.89, édition 2024, Axum + Tokio, MongoDB via
le driver officiel `mongodb`, événements RabbitMQ via `lapin`). Fait : SCRUM-103 (créneaux de
livraison, création des livraisons à partir des événements de la Commande), SCRUM-104 (états
de la livraison, suivi client, route de statut), SCRUM-105 (logistique du franchisé : liste
des livraisons du restaurant, retards, affectation d'un livreur, sous `/v1/back-office/...`),
SCRUM-135 (suivi du livreur sur une carte : envoi de la position, suivi client, module
`src/tracking/`), parcours du livreur (commande prête `ready`, commandes disponibles,
réservation et désistement, livraisons en cours : `src/deliveries/courier.rs`).
Lancement et variables d'environnement : [README.md](README.md).
Périmètre, acteurs, place dans le SI et exigences : [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

En bref :

- Acteurs : le **livreur** (application mobile : liste des commandes disponibles, réservation,
  récupération, livraison), le **restaurant** (commande acceptée, en préparation, prête) et le
  **client** (heure souhaitée, suivi en temps réel avec position du livreur et heure estimée).
- Cycle d'une livraison (Event Storming) : commande prête → sélectionnée par un livreur →
  récupérée → en cours de livraison → livrée. Chaque transition vérifie une règle
  (commande disponible ? récupérée ? livrée ?) et produit un événement horodaté.
- Le service consomme le cycle de vie des commandes publié par le microservice Commande
  (`GoodFoodTeam2/order`). Conventions et contrats communs : catalogue d'événements du dépôt
  `gateway` (`docs/EVENTS.md`, SCRUM-110) ; usage par la Livraison :
  [docs/EVENTS.md](docs/EVENTS.md). Toute évolution d'un événement se décrit d'abord dans le
  catalogue commun (PR sur `gateway`), avant d'être codée.
- Clients via l'API Gateway (Kong) uniquement ; comptes et rôles gérés par le service Auth.

## Règles de travail

- Gitflow strict (voir [CONTRIBUTING.md](CONTRIBUTING.md)) : partir de `develop`,
  créer `feature/<sujet>`, ouvrir une PR vers `develop`. Ne jamais commiter sur `main` ou `develop`.
- Commits au format Conventional Commits, en français
  (ex. `feat(suivi): exposer l'état d'une livraison`).
- Documentation et messages en français ; code (identifiants) en anglais.
- Avant de proposer une PR, lancer les mêmes vérifications que la CI
  (`.github/workflows/workflow.yml`) :

  ```bash
  cargo clippy --all-targets -- -D warnings
  cargo fmt --all --check
  docker compose up -d mongo rabbitmq   # nécessaires aux tests d'intégration
  cargo nextest run            # ou cargo test si cargo-nextest n'est pas installé
  cargo build --release
  cargo audit                  # failles connues des dépendances (cargo install cargo-audit)
  ```

  La CI vérifie aussi la compilation avec Rust 1.89 (`rust-version`) : ne pas utiliser de
  fonctionnalité plus récente sans relever `rust-version`. Les images Docker ne sont testées
  en CI que sur les PR vers `main` : après une modification du `Dockerfile` ou de
  `docker-compose.yml`, les tester en local (`docker compose up --build`).

## Méthodologie

- **Toute fonctionnalité arrive avec ses tests**, dans le même commit ou la même PR :
  tests unitaires de la logique métier (règles et transitions d'état, cas d'erreur compris)
  et test d'intégration pour chaque route ou consommateur d'événement ajouté.
  Tout correctif de bug commence par un test qui reproduit le bug.
- **Une fonctionnalité n'est jamais présentée comme terminée tant que les tests ne passent
  pas.** Lancer réellement les vérifications de la section précédente et en lire le résultat ;
  ne pas affirmer qu'elles passent sans les avoir exécutées. Si un test échoue ou ne peut
  pas être lancé, le dire explicitement avec la sortie, sans contourner le problème.
- Ne jamais désactiver, ignorer (`#[ignore]`), affaiblir ou supprimer un test, ni ajouter un
  `#[allow(...)]` Clippy, pour faire passer la CI. Corriger le code, ou signaler le problème.
- Définition de « terminé » : code écrit, tests ajoutés et verts, Clippy et fmt sans erreur,
  build OK, documentation mise à jour (`README.md`, `docs/ARCHITECTURE.md`, doc des fonctions
  publiques avec `///`) si le comportement ou le contrat change.
- Avancer par petites étapes : une branche = un sujet, des commits qui compilent et passent
  les tests chacun. Une story estimée à 8 points ou plus est redécoupée (règle de l'équipe).
- Lire le code existant avant de modifier, et suivre ses conventions plutôt que d'en
  introduire de nouvelles. Ne pas élargir le périmètre d'une tâche sans le signaler.
- Avant de coder un échange avec un autre service (route consommée, événement), vérifier
  le contrat convenu ; s'il n'existe pas, le proposer et le documenter plutôt que de l'inventer.
- En cas de doute sur une règle métier, poser la question plutôt que de supposer.

## Conventions de code

- Un module par domaine métier (`src/deliveries/`, `src/tracking/`...), qui sépare les
  routes HTTP, la logique métier et l'accès aux données.
- Aucun warning Clippy accepté. Pas de `unwrap()` / `expect()` hors des tests et du
  démarrage : propager les erreurs avec `Result` et `?`, avec un type d'erreur par module.
- Pas de `unsafe`.
- Valider les entrées à la désérialisation (types dédiés plutôt que `String` brutes) ;
  ne jamais faire confiance au client.
- Configuration uniquement par variables d'environnement, lues une seule fois au démarrage
  dans une structure typée. Aucun secret dans le code ni dans le dépôt.
- Le service ne garde aucun état en mémoire entre deux requêtes (scalabilité horizontale) :
  l'état partagé vit en base.
- Logs structurés (supervision et traçabilité, ENF-11), sans données personnelles en clair :
  ni adresse, ni position du livreur, ni coordonnées du client.
- Rust a été retenu pour ses performances, mais l'équipe débute avec ce langage : préférer
  du code simple et lisible aux génériques, macros ou abstractions astucieuses.
- Autorisations par rôle : un client ne voit que ses livraisons, un livreur les commandes
  disponibles (liste sans adresse ni contact du client) et les siennes, un franchisé celles
  de son restaurant.
- Consommation d'événements idempotente (un même message peut arriver deux fois).
- Tests unitaires dans un module `#[cfg(test)] mod tests` du fichier testé ; tests
  d'intégration dans `tests/api/` : un seul binaire (`main.rs`), un module par domaine,
  outils partagés dans `common.rs` (`app_with_database()`, `app_with_catalogue()`,
  `spawn_catalogue()`, `get_json()`…).
- Ajouter une dépendance seulement quand elle sert, et en discuter si elle structure le
  projet. Appels internes sans TLS (`reqwest` et `lapin` compilés sans TLS) : pas de
  dépendance C (OpenSSL, aws-lc) à compiler.
- Structure : `src/lib.rs` construit le routeur (`app(AppState)`, routes sous `/v1`),
  `src/main.rs` ne fait que le démarrage (.env, logs, configuration, base, arrêt propre).
  Chaque module de domaine expose une fonction `router() -> Router<AppState>` fusionnée dans
  `app()`. `AppState` ne contient que des accès à des ressources externes (`Database`,
  `CatalogueClient`) et l'horloge (`Clock`).
  Les tests d'intégration appellent `delivery::app()` directement
  (`tower::ServiceExt::oneshot`), sans ouvrir de port.
- Toute route est documentée avec `#[utoipa::path(...)]` (chemin complet, `/v1/...`) et
  ajoutée dans `paths(...)` de `src/openapi.rs` ; les types de requête et de réponse dérivent
  `ToSchema`. Swagger UI : `/docs/`, spécification : `/docs-json`.
- Règles métier en fonctions pures, sans I/O, qui reçoivent l'heure courante en paramètre
  (ex. `src/slots/rules.rs`) ; les routes lisent l'heure avec `state.clock.now()`, figée dans
  les tests (`Clock::Fixed`). Heures stockées et échangées en UTC, affichées dans le fuseau
  du restaurant (`chrono-tz`).
- Authentification (`src/auth.rs`) : jetons du service Auth, JWT HS256 vérifié avec la clé
  partagée `JWT_SIGNING_KEY` (plus `iss`, `aud`, `exp`, `nbf`) ; rôles `Client`, `Franchise`,
  `Admin` et `Courier` (livreur). Une route authentifiée prend un
  extracteur `AuthenticatedUser` ; les
  règles d'accès sont des fonctions pures (`src/deliveries/access.rs`). Une ressource d'un
  autre client renvoie `404`, pas `403`. Le franchisé est limité au restaurant du claim
  `restaurant_id`, le livreur aux livraisons qui lui sont affectées. Routes d'administration
  (franchisé, administrateur) sous `/v1/back-office/...` (`src/deliveries/back_office.rs`).
  Tests : `common::token(role, sub)` et `common::franchisee_token(sub, restaurant_id)`, signés
  avec la clé de test `common::JWT_SIGNING_KEY` ; `common::sign_exactly` pour un jeton
  sur mesure.
- Erreurs des routes : `ApiError` (`src/error.rs`), au format des services NestJS
  (`statusCode`, `message`, `error`). Messages en français.
- Appels aux autres services : un client par service (`src/catalogue.rs`), qui distingue
  « introuvable » (`Ok(None)`), indisponible (problème passager) et réponse illisible.
  Les tests d'intégration lancent un faux service Axum sur un port libre (`tests/api/common.rs`).
- Configuration dans `src/config.rs` : toute nouvelle variable passe par
  `Config::from_lookup`, testable sans toucher à l'environnement du processus
  (`std::env::set_var` est `unsafe` en édition 2024).

## Données

- Base dédiée au service : aucun autre service n'y accède directement.
- Identifiants en UUID v7 générés par l'application, comme dans les autres services.
- Champs en `camelCase` en base (`#[serde(rename_all = "camelCase")]`), horodatages
  `createdAt` / `updatedAt`.
- Montants en centimes (entiers), comme dans le Catalogue et la Commande
  (ex. frais de livraison = `shippingTotal` de la commande).
- Données d'autres services (commande, client, restaurant) : références externes par
  identifiant (`orderId`, `restaurantId`, `customerId`), plus une copie des informations
  nécessaires à la livraison (`orderNumber`, adresse de livraison, heure souhaitée).
- Garder l'historique horodaté des changements d'état : il alimente la frise de suivi client.
- API REST versionnée (`/v1/...`), exposée uniquement via Kong.

## Événements (RabbitMQ)

- Un consommateur en tâche de fond (`src/events/consumer.rs`) se reconnecte seul ; il
  n'acquitte un message qu'une fois traité. Le traitement (`src/events/handler.rs`) renvoie
  un `Outcome` : `Ack`, `Reject` (file d'erreurs, avec log `ERROR`) ou `Requeue`.
- Traitements **idempotents** (livraison « au moins une fois ») : index unique sur
  `orderId`, mises à jour conditionnelles sur le statut courant, transitions en fonctions
  pures (`src/deliveries/status.rs`).
- Dépendance indisponible (MongoDB, Catalogue) : nouvel essai sur place, jamais de refus.
  Donnée invalide (message illisible, créneau incohérent) : refus vers la file d'erreurs.
- Remises en file limitées par le consommateur (`MAX_REQUEUES`, en-tête `x-acquired-count`) :
  depuis RabbitMQ 4, `x-delivery-limit` ne compte pas les `nack` avec remise en file.
- Publication : tout changement de statut passe par `deliveries::service::change_status`, qui
  écrit la livraison et l'événement `delivery.status_changed` dans la même transaction
  (outbox `delivery_events`) ; le relais (`src/events/relay.rs`) publie ensuite avec
  publisher confirms. Ne jamais publier directement depuis une route ou un traitement.
  Transactions : replica set obligatoire (`rs0` en local, replica set à un nœud en CI).
- Tests de bout en bout dans `tests/api/events.rs` : exchange, file et base propres à chaque
  test (`TestBus`), supprimés à la fin.

## Environnement

- `docker compose watch` lance l'API (`api`), MongoDB (`mongo`, replica set `rs0`),
  Mongo Express (`mongo-express`) et RabbitMQ (`rabbitmq`).
- Depuis le conteneur, la base est joignable sur `mongo:27017` ; depuis l'hôte, sur
  `localhost:27019` (`directConnection=true`). API sur `localhost:3002`, Mongo Express sur
  `localhost:8083`, RabbitMQ sur `rabbitmq:5672` / `localhost:5673` (gestion : `localhost:15673`).
- Le Catalogue (horaires des restaurants) se lance depuis son dépôt ; la Livraison le joint
  sur `localhost:3000`, ou `catalogue:3000` depuis Docker (réseau `goodfood`).
- L'API rejoint le réseau Docker partagé `goodfood` sous l'alias `delivery` : Kong (dépôt
  `GoodFoodTeam2/gateway`) l'expose sur `localhost:8000/delivery/v1/...` (préfixe retiré).
  Ne pas renommer l'alias ni le réseau sans mettre à jour `kong.yml`.
- Image de production : cible `production` du `Dockerfile` (distroless, sans shell, non root).
