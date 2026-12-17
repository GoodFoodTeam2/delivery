# Architecture — Microservice Livraison

Synthèse du dossier d'architecture GoodFood (cahier des charges, Event Storming, matrices de
choix, maquettes) appliquée au microservice Livraison.

## Contexte du projet

GoodFood est une franchise de restauration (150 restaurants en France, Belgique,
Luxembourg ; plus de 80 % du CA en ligne ; environ 1 million de repas livrés en 2023).
L'application de commande actuelle (ASP.NET/C#, 2005) est remplacée par une
**architecture microservices**, avec une application web, une application d'administration
web et une application mobile React Native.

Objectifs du Product Goal qui concernent la livraison :

- réduire de 50 % les réclamations liées à la commande, au paiement ou à la livraison ;
- réduire de 30 % le temps de traitement d'une commande par les restaurants
  (préparation et départ en livraison) ;
- disponibilité ≥ 99,9 % sur les plages d'ouverture.

## Place de la Livraison dans le SI

```
 Web / Admin web / Mobile (React Native)
                │ HTTP
                ▼
        API Gateway (Kong)
                │
   ┌────────────┼──────────────┬──────────────┬───────────────┐
   ▼            ▼              ▼              ▼               ▼
 Auth /      Catalogue      Commande       LIVRAISON      Reporting
 Users (C#)  (NestJS)       (NestJS)       (Rust)         Data (C#)
 SQL         SQL            NoSQL          NoSQL          NoSQL
   └────────────┴──────── Event Bus (RabbitMQ / AMQP) ────────┘
```

Principes qui s'appliquent à la Livraison :

- **Base de données dédiée** (NoSQL, MongoDB comme la Commande) : aucun autre service n'y
  accède directement.
- **Exposition via Kong uniquement** : l'API n'est pas appelée directement par les clients.
  Kong (dépôt `GoodFoodTeam2/gateway`, SCRUM-108) l'expose sous le préfixe `/delivery`, retiré
  avant de transmettre (`/delivery/v1/health` → `/v1/health`) : les routes restent en `/v1/...`.
- **REST** pour les échanges synchrones (consultation, prise en charge, suivi).
- **Événements RabbitMQ** : le dossier cite explicitement « la mise à jour de la livraison
  après une commande » comme traitement asynchrone. La Livraison consomme le cycle de vie
  des commandes publié par la Commande et publie ses propres changements d'état
  (pour la Commande, le suivi client et le Reporting).
- **Authentification déléguée** : comptes et rôles gérés par le service Auth
  (client, franchisé, administrateur, livreur : rôle `Courier`).

## Acteurs et parcours

### Livreur (application mobile, « côté livreur »)

Preuve de concept : consulter les commandes passées, réserver une commande, livrer une commande.

Flux de l'Event Storming :

| Action                   | Règle à vérifier          | Événement                       |
| ------------------------ | ------------------------- | ------------------------------- |
| Consulte la liste des commandes | —                  | —                               |
| Sélectionne une commande | Commande disponible ?     | Commande sélectionnée           |
| Récupère la commande     | Commande récupérée ?      | Commande récupérée              |
| Part en livraison        | Livreur sur la route ?    | Commande en cours de livraison  |
| Livre la commande        | Commande livrée ?         | Commande livrée                 |

### Cuisinier / restaurant (franchisé)

Le restaurant accepte ou refuse la commande (« Commande refusée »), la prépare
(« Commande en préparation ») puis la déclare prête (« Commande prête »). Une commande
n'est récupérable par un livreur qu'une fois prête.

### Client (web et mobile)

- Choisit l'heure de livraison souhaitée au moment de valider son panier (côté Commande).
- Suit sa commande (maquette `07-Suivie`) : carte en temps réel, nom et contact du livreur,
  heure d'arrivée estimée, frise de statuts « Commande confirmée → Préparation en cours →
  En cours de livraison → Livré » avec l'heure de chaque étape, frais de livraison.

## Périmètre fonctionnel

Exigences fonctionnelles « Organisation des livraisons » :

- indication de l'heure souhaitée pour la livraison ;
- suivi de l'état de la livraison pour le client ;
- gestion logistique côté franchisé.

Hors périmètre : panier, paiement et calcul des totaux (Commande), carte et prix
(Catalogue), comptes (Auth), statistiques (Reporting, qui consomme nos événements).

## Créneaux de livraison (SCRUM-103)

Le client choisit son heure de livraison dans le tunnel de commande (SCRUM-114) parmi les
créneaux renvoyés par `GET /v1/restaurants/{restaurantId}/delivery-slots`. La Livraison lit
les horaires dans le Catalogue (`GET /v1/restaurants/{id}` : `timezone`, `openingHours`,
`preparationMinutes`) à chaque appel : elle n'en garde pas de copie.

| Règle | Valeur |
| ----- | ------ |
| Pas et durée d'un créneau | 15 minutes, aligné sur :00, :15, :30, :45 en heure locale |
| Premier créneau d'un service | ouverture + temps de préparation, arrondi au quart d'heure suivant |
| Dernier créneau d'un service | heure de fermeture (le repas est préparé pendant l'ouverture) |
| Au plus tôt | maintenant + temps de préparation + 15 minutes de trajet |
| Horizon | aujourd'hui + 6 jours (7 jours), dans le fuseau du restaurant |
| Changement d'heure | heure locale inexistante ignorée ; heure ambiguë : première occurrence |

Sans heure choisie, la livraison est planifiée au premier créneau valide (« dès que
possible »). À réception de l'événement de commande, la Livraison vérifie le créneau avec les
mêmes règles, par rapport à l'heure de validation de la commande (`submittedAt`) et avec
5 minutes de tolérance sur le délai minimum. Un créneau incohérent est refusé : pas de
livraison, message dans la file d'erreurs.

## Données reçues de la Commande

La Commande publie `order.created` (adresse, contact, frais de livraison, créneau demandé) et
`order.status_changed` sur l'exchange `goodfood.events`. La Livraison en copie les données
utiles dans sa collection `deliveries` (historique figé). Contrat, traitement des erreurs et
demande faite à la Commande (`delivery.requestedAt`) : [EVENTS.md](EVENTS.md).

## Suivi de l'état de la livraison (SCRUM-104)

```
pending_payment ─paid─▶ scheduled ─▶ preparing ─▶ ready ─▶ in_delivery ─▶ delivered
       │                    │             │                       └──────▶ failed
       └──── cancelled ◀────┴─────────────┘
```

| Statut de livraison | Signification | Déclenché par |
| ------------------- | ------------- | ------------- |
| `pending_payment` | commande validée, paiement pas encore accepté | `order.created` |
| `scheduled` | commande payée : livraison planifiée sur le créneau retenu | `order.status_changed` → `paid` |
| `preparing` | commande en préparation au restaurant | `order.status_changed` → `preparing`, ou route de statut |
| `ready` | commande prête au restaurant, disponible pour les livreurs | `order.status_changed` → `completed` (préparation terminée, déclarée par le franchisé dans la Commande) |
| `in_delivery` | commande récupérée, livreur en route ; seulement depuis `ready` | route de statut |
| `delivered` | commande remise au client | route de statut |
| `failed` | livraison impossible, raison obligatoire | route de statut |
| `cancelled` | commande annulée, impossible une fois la commande prête (comme dans la Commande) | `order.status_changed` → `cancelled` |

- `delivered`, `failed` et `cancelled` sont finaux. Les transitions sont des fonctions pures
  (`src/deliveries/status.rs`) ; une transition déjà faite est sans effet (rejeu, double clic).
- `order.status_changed` → `completed` : côté Commande, le franchisé déclare la préparation
  terminée (`completed` est l'état final de la commande, atteint avant la livraison). La
  livraison passe alors à `ready`. « Prête » ne se déclare que dans la Commande : la route de
  statut ne le propose pas, pour que les deux services ne divergent pas.
- Route de statut `POST /v1/deliveries/{id}/status` : livreur affecté, franchisé du restaurant
  ou administrateur, sans saut d'étape. L'affectation par le franchisé est décrite plus bas
  (SCRUM-105), la réservation par le livreur lui-même dans « Parcours du livreur ».
- Chaque étape est horodatée dans `statusHistory` avec son origine (`eventId` de la Commande,
  ou `by` : identifiant de l'utilisateur) et sa raison éventuelle : frise de suivi du client
  et traçabilité (ENF-11).
- Consultation : `GET /v1/orders/{orderId}/delivery` (suivi client) et
  `GET /v1/deliveries/{id}`. Un client ne voit que ses livraisons (`404` sinon).

### Mise à jour de la commande

Chaque changement de statut est publié sous `delivery.status_changed` (contrat :
[EVENTS.md](EVENTS.md)). Le statut et l'événement sont écrits dans la même transaction
MongoDB (outbox `delivery_events`, `src/deliveries/service.rs`), puis publiés par un relais
(`src/events/relay.rs`) avec confirmation de RabbitMQ : pas d'événement perdu, pas
d'événement pour un changement annulé (ENF-01, ENF-11). La Commande doit encore consommer cet
événement (proposition révisée dans [EVENTS.md](EVENTS.md) : la commande est déjà `completed`
quand elle est prête).

### Authentification

Jetons du service Auth (dépôt `auth`, `TokenService`), comme le Reporting et Kong :

| Élément | Valeur |
| ------- | ------ |
| Signature | HS256, clé partagée `JWT_SIGNING_KEY` (même valeur que dans l'Auth et Kong) ; tout autre algorithme est refusé |
| Claims vérifiés | `exp` et `nbf` (60 s de tolérance), `iss` = `GoodFood.Auth`, `aud` = `GoodFood.Services` (`JWT_ISSUER`, `JWT_AUDIENCE`) |
| Utilisateur | `sub` (UUID) |
| Rôles (`role`) | `Client`, `Franchise` (franchisé), `Admin`, `Courier` (livreur, créé dans l'Auth : GoodFoodTeam2/auth#1) ; `InternalService` refusé (aucune route) |
| Franchisé | `restaurant_id` (UUID) obligatoire, sinon jeton refusé |

Kong vérifie déjà le jeton à l'entrée ; la Livraison le vérifie quand même (défense en
profondeur, appel direct sur le réseau `goodfood`) et applique les droits fins.

Le rôle livreur `Courier` existe dans l'Auth (GoodFoodTeam2/auth#1).

## Logistique côté franchisé (SCRUM-105)

Routes sous `/v1/back-office/restaurants/{restaurantId}/deliveries` (règle 3 de la fiche
d'intégration Kong : le préfixe `/back-office` permettra à Kong de les réserver aux
franchisés et administrateurs) ; le service vérifie quand même que le franchisé a la charge
du restaurant (`403` sinon, comme la Commande).

| Besoin (critère d'acceptation) | Réponse |
| ------------------------------ | ------- |
| Liste par créneau et par statut | `GET …/deliveries` : tri par `scheduledAt`, filtres `status` (répétable), `from` / `to`, `assigned`, `late`, pagination ; index `restaurantId_scheduledAt` |
| Affectation | `PUT` / `DELETE …/deliveries/{id}/courier` : livreur affecté (`assignment` : `courierId`, `assignedAt`, `assignedBy`), seulement en `scheduled`, `preparing` ou `ready` (écriture conditionnelle sur le statut) |
| Mise à jour du statut | route de statut existante, limitée au restaurant du franchisé et au livreur affecté ; départ (`in_delivery`) seulement depuis `ready`, refusé sans livreur |
| Échecs et retards | `?status=failed` (raison dans `statusHistory`) ; `late` / `delayMinutes` calculés à la lecture et filtre `?late=true` |

Règles, en fonctions pures (`src/deliveries/logistics.rs`, `src/deliveries/access.rs`) :

- **Retard** : livraison planifiée, en préparation, prête ou en cours dont le créneau de 15 minutes
  est terminé ; une livraison livrée garde son retard à la livraison. Calculé à chaque
  lecture avec l'heure courante, jamais stocké.
- **Affectation** : la commande est payée et le livreur n'est pas parti. Réaffecter remplace
  le livreur ; l'ancien perd l'accès. L'affectation n'est pas un changement de statut : elle
  n'entre pas dans `statusHistory` et n'est pas publiée (à proposer dans le catalogue
  d'événements commun du dépôt `gateway`, si le suivi client doit afficher le livreur).
- **Livreur** : il ne lit et ne fait avancer que les livraisons qui lui sont affectées (`404`
  pour les autres) ; les commandes disponibles lui sont montrées par une liste dédiée (voir
  « Parcours du livreur »).
- Le livreur est désigné par son UUID dans le service Auth, sans vérification de son
  existence (pas d'annuaire des livreurs pour l'instant).

## Parcours du livreur

Application mobile (preuve de concept : consulter les commandes, en réserver une, la
livrer). Routes réservées au rôle `Courier`, dans `src/deliveries/courier.rs` ; règles en
fonctions pures dans `src/deliveries/logistics.rs`.

| Étape (Event Storming) | Réponse |
| ---------------------- | ------- |
| Consulte la liste des commandes | `GET /v1/deliveries/available` : commandes `ready` sans livreur, par créneau croissant, filtre facultatif `restaurantId`, pagination ; index `status_scheduledAt` |
| Sélectionne une commande (« commande disponible ? ») | `POST /v1/deliveries/{id}/claim` : écriture conditionnelle (`status = ready` et `assignment = null`) ; `assignedBy` = le livreur lui-même |
| Se désiste | `DELETE /v1/deliveries/{id}/claim` tant qu'il n'est pas parti : la commande redevient disponible |
| Reprend son parcours | `GET /v1/deliveries/mine` : ses livraisons planifiées, en préparation, prêtes ou en cours ; index `courierId_scheduledAt` |
| Récupère, livre | route de statut (`in_delivery`, `delivered` / `failed`) et envoi de la position (SCRUM-135) |

Règles :

- **Commande disponible** : prête (`ready`) et affectée à personne. Une livraison affectée par
  le franchisé avant d'être prête n'est pas disponible pour les autres livreurs.
- **Concurrence** : de deux livreurs qui réservent en même temps, un seul réussit (écriture
  conditionnelle en une requête) ; l'autre reçoit `409`. Réserver de nouveau sa propre
  livraison est sans effet (`200`).
- **Minimisation** (ENF-05) : la liste des commandes disponibles ne montre que le numéro de
  commande, le restaurant, le créneau, le code postal, la ville et le retard ; adresse
  complète et contact du client seulement une fois la livraison réservée.
- **Désistement** : même condition que le retrait par le franchisé (livreur pas encore parti).
- La réservation, comme l'affectation, n'est pas un changement de statut : ni
  `statusHistory`, ni événement publié.

Choix provisoires, à revoir avec l'équipe :

- **Pas de limite** au nombre de livraisons réservées par un livreur (preuve de concept). Une
  limite (une à la fois, par exemple) demanderait un verrou par livreur en base pour tenir
  face aux réservations simultanées.
- **Liste nationale**, avec filtre par restaurant : le Catalogue ne publie pas les
  coordonnées des restaurants, pas de tri par distance pour l'instant.
- **Kong** : rien à changer, les routes sont sous `/delivery/v1/deliveries/...`, déjà
  protégé par jeton (tout rôle) ; la Livraison vérifie le rôle.

## Suivi du livreur sur une carte (SCRUM-135)

Le client suit sa commande sur une carte (maquette `07-Suivie`) : position du livreur mise
à jour en continu et adresse de livraison, pendant la livraison seulement.

| Sujet | Choix |
| ----- | ----- |
| Envoi de la position | `POST /v1/deliveries/{id}/position` (`latitude`, `longitude`, `recordedAt`) par le livreur affecté, pendant la livraison ; `204`, y compris pour une position dépassée (ignorée) |
| Consultation | `GET /v1/deliveries/{id}/tracking`, interrogé régulièrement (quelques secondes) par le client tant que `trackingOpen` est vrai : statut, `courierPosition` (`latitude`, `longitude`, `recordedAt` ; `null` si suivi fermé ou rien reçu) et adresse de livraison. Réservé au client de la commande (`403` pour un autre rôle, `404` pour un autre client). Diffusion en SSE (change streams MongoDB) possible plus tard, sans état en mémoire |
| Stockage | Collection `courier_positions` : un document par livraison (`_id` = identifiant de la livraison), dernière position seulement, pas d'historique du trajet (minimisation RGPD, ENF-05). Écriture conditionnelle en une requête (upsert sur `recordedAt` plus ancien) ; index TTL `updatedAt_ttl` (1 h) créé au démarrage, qui supprime les positions abandonnées |
| Fin du suivi | Passage de `in_delivery` à `delivered` ou `failed` : position supprimée dans la même transaction que le statut et son événement (`deliveries::service::change_status`). Une position envoyée pendant ce passage peut être réécrite juste après : elle n'est jamais montrée (suivi fermé) et expire avec l'index TTL |
| Événements | Positions non publiées sur l'Event Bus : trop fréquentes, aucun autre service n'en a besoin |

Règles, en fonctions pures (`src/tracking/`) :

- **Position** (`model.rs`) : latitude entre −90 et 90, longitude entre −180 et 180 (WGS 84),
  vérifiées à la désérialisation.
- **Accès** (`access.rs`) : seul le livreur affecté envoie une position ; seul le client de
  la commande suit la livraison. Refus comme pour la route de statut : `403` pour un autre
  rôle, `404` pour une livraison qui n'est pas affectée à ce livreur.
- **Statut** : position refusée (`409`) hors de `in_delivery`.
- **Fenêtre de suivi** (`rules.rs`) : ouverte seulement en `in_delivery`.
- **Fraîcheur** (`rules.rs`) : position refusée si elle a plus de 2 minutes ou plus de
  30 secondes d'avance sur le serveur ; une position plus ancienne que celle enregistrée ne
  la remplace pas (envoi en retard ou en double).
- Aucune position dans les logs ni dans les messages d'erreur.

Décisions prises, et choix provisoires appliqués en attendant l'équipe :

- **Coordonnées de l'adresse** : la Commande n'en stocke pas (schéma `Address` du dépôt
  `order` : `line1`, `line2`, `postalCode`, `city`, `countryIsoCode`, `instructions`), et
  la Livraison n'appelle aucun service externe (pas de TLS, pas de clé d'API). Choix : le
  **front géocode l'adresse** renvoyée par le suivi, avec le fournisseur de cartes qu'il
  utilise déjà pour afficher la carte. Aucun changement de contrat. À confirmer avec le front.
- **Autres rôles** : seul le client suit la livraison, comme le dit la story. Le franchisé
  et l'administrateur voient déjà le statut et le livreur affecté (`GET /v1/deliveries/{id}`,
  back-office). À ouvrir dans une autre story si le besoin apparaît.
- **Fréquence d'envoi** de l'application mobile : 5 à 10 secondes conseillées ; une position
  de plus de 2 minutes est refusée (`MAX_POSITION_AGE_SECONDS`, `src/tracking/rules.rs`).
  À ajuster avec l'équipe mobile si besoin.
- **Heure d'arrivée estimée** : sur la maquette, mais hors des critères d'acceptation de
  SCRUM-135 ; le front peut afficher la fin du créneau (`scheduledAt` + 15 minutes, déjà
  renvoyé par `GET /v1/deliveries/{id}`). Un calcul d'après la position serait une autre story.
- **Diffusion en SSE** : non retenue pour SCRUM-135, l'interrogation régulière remplit le
  critère d'acceptation sans configuration de Kong (buffering) ni code de flux.
- **API Gateway** : rien à changer dans `kong.yml`. Les deux routes sont sous
  `/delivery/v1/deliveries/...`, déjà protégé par jeton (tout rôle), et la Livraison n'a pas
  de limite de débit : les envois fréquents de position ne sont pas bloqués.

## Exigences non fonctionnelles qui concernent la Livraison

| ENF    | Exigence                          | Impact pour ce service                                        |
| ------ | --------------------------------- | ------------------------------------------------------------- |
| ENF-01 | Haute disponibilité               | Service sans état, réplicable ; consommation d'événements idempotente |
| ENF-03 | Temps de réponse maîtrisé         | Suivi et position du livreur servis vite, y compris aux heures de repas |
| ENF-04 | Scalabilité horizontale           | Aucun état en mémoire, configuration par variables d'environnement |
| ENF-05 | Sécurisation des données          | Adresses et positions = données personnelles (RGPD) : accès restreint, pas dans les logs |
| ENF-06 | Authentifications / autorisations | Un client ne suit que ses commandes ; un livreur ne voit que les commandes disponibles (sans données personnelles) et les siennes ; un franchisé que celles de son restaurant (claim `restaurant_id`) |
| ENF-07 | Maintenabilité du code            | Code lisible, documenté, testé ; Clippy, fmt et tests en CI   |
| ENF-11 | Supervision et traçabilité        | Logs structurés, historique horodaté des changements d'état   |
| ENF-12 | Conformité et RSE                 | Engagement développement durable (logistique de livraison)    |

## Décisions techniques

| Sujet       | Décision                    | Raison                                                    |
| ----------- | --------------------------- | --------------------------------------------------------- |
| Langage     | Rust (édition 2024)         | Matrice de choix (SCRUM-47) : Rust 268, Go 260, Java 250 ; meilleures notes en performance, scalabilité et coût, adapté au temps réel (suivi, trajets) |
| Base        | NoSQL (MongoDB)             | Dossier d'architecture : données évolutives, même choix que la Commande |
| Échanges    | REST + RabbitMQ (AMQP)      | Schéma d'architecture du SI                               |
| API         | REST versionnée (`/v1`)     | Contrats stables pour les fronts et Kong (ENF-08)         |
| CI          | GitHub Actions : Clippy, fmt, tests avec MongoDB, MSRV ; images Docker sur les PR vers `main` | SCRUM-62 « Création de la CI/CD Rust » |
| Framework HTTP | Axum (sur Tokio)         | Le plus répandu en Rust ; routes = simples fonctions, sans macros ; même runtime Tokio que le driver `mongodb` et le client `lapin` |
| Driver MongoDB | `mongodb` (officiel)     | Maintenu par MongoDB, asynchrone sur Tokio                |
| Replica set | Un nœud en dev (`rs0`)      | Transactions multi-documents et change streams (suivi en temps réel) ; même fonctionnement que la Commande |
| Version de Rust | 1.89 minimum (`rust-version`) | Version exigée par les dépendances ; vérifiée en CI |
| Logs        | `tracing`, sortie JSON ; une ligne par requête avec `request_id` = en-tête `X-Kong-Request-Id` (`src/request_log.rs`) | Logs structurés exploitables par la supervision ; même identifiant que le journal de Kong pour suivre une requête de bout en bout (ENF-11). Transmis au Catalogue dans le même en-tête lors de la lecture d'un restaurant (créneaux) |
| Documentation d'API | OpenAPI / Swagger (`/docs/`), via `utoipa` | Générée depuis le code, comme le Swagger des services NestJS |
| Santé       | `GET /v1/health` vérifie MongoDB, `503` si injoignable | Kong et l'orchestrateur écartent une instance sans base (ENF-01) |
| Environnement dev | Docker Compose + `watch` | Même fonctionnement que le Catalogue et la Commande     |
| Accès par Kong | Réseau Docker partagé `goodfood`, alias `delivery`, préfixe `/delivery` | Kong joint chaque service par son nom ; un préfixe par service évite les conflits de chemins (`/v1/restaurants`, `/v1/orders` existent aussi dans le Catalogue et la Commande) |
| Client HTTP | `reqwest` (sans TLS)         | Appels internes au Catalogue en http ; délai maximal configurable |
| Dates et fuseaux | `chrono` + `chrono-tz`   | Base des fuseaux IANA intégrée au binaire (pas de dépendance à l'image) |
| Erreurs d'API | `{statusCode, message, error}` | Même format que les services NestJS, pour les fronts |
| Client AMQP | `lapin` 4 (Tokio, sans TLS) | Client RabbitMQ le plus utilisé en Rust ; bus interne au SI |
| Files RabbitMQ | file quorum `delivery.order-events` + file d'erreurs | Messages durables et répliqués ; aucun message refusé n'est perdu (ENF-01, ENF-11) |
| Création des livraisons | à `order.created` (`pending_payment`), planifiée à `paid` | L'adresse n'est publiée qu'à la création de la commande ; une commande impayée ne part pas en livraison |
| Image de prod | Dockerfile multi-stage, image distroless non root | Image minimale, sans shell (ENF-05) |

Risque relevé par la matrice : l'expérience de l'équipe en Rust est limitée. Le code doit
rester simple et lisible plutôt qu'astucieux.

Le contrat des événements échangés avec la Commande est décrit dans [EVENTS.md](EVENTS.md).
