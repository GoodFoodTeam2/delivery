# Événements — Microservice Livraison

Événements de l'Event Bus (RabbitMQ) consommés et publiés par la Livraison.

> Conventions communes (enveloppe, versions, publication, consommation) et contrat complet de
> chaque événement : **catalogue d'événements du dépôt `gateway`** (`docs/EVENTS.md`,
> SCRUM-110). Ce fichier décrit ce que la Livraison en fait. Toute évolution d'un événement se
> décrit d'abord dans le catalogue commun.

## Topologie

```
goodfood.events (topic, durable)
  ├─ order.created ─────────┐
  └─ order.status_changed ──┴─▶ delivery.order-events (file quorum, durable)
                                   │ message refusé, ou 10 essais
                                   ▼
         delivery.order-events.dead-letter (exchange fanout) ─▶ delivery.order-events.dead-letter (file)
```

- L'exchange `goodfood.events` est commun : la Commande publie, chaque service déclare sa
  propre file. La Livraison déclare sa topologie au démarrage (sans effet si elle existe).
- **File d'erreurs** (`delivery.order-events.dead-letter`) : messages refusés, à examiner à la
  main. En local : interface RabbitMQ sur <http://localhost:15673> (goodfood / goodfood),
  onglet *Queues*. Chaque message garde la raison du refus dans l'en-tête `x-death`, et la
  raison détaillée est journalisée par la Livraison (log `ERROR`).

## Enveloppe

Format commun publié par la Commande (`order/src/messaging/event-envelope.ts`) :

```json
{
  "id": "UUID v7 de l'événement",
  "type": "order.created",
  "version": 1,
  "occurredAt": "2026-11-18T10:00:00.000Z",
  "source": "order-service",
  "data": { }
}
```

La clé de routage est égale à `type`. Livraison « au moins une fois » : un même événement
peut arriver deux fois, la Livraison le traite sans effet de bord la seconde fois.

## Événements consommés

### `order.created` (version 1)

Commande validée (pas encore payée). Champs lus par la Livraison ; les autres sont ignorés.

| Champ | Usage |
| ----- | ----- |
| `orderId`, `orderNumber`, `customerId`, `restaurantId` | Références copiées dans la livraison |
| `submittedAt` | Heure de validation : référence pour vérifier le créneau |
| `currency`, `totals.shippingTotalCents` | Frais de livraison |
| `delivery.address` | Adresse de livraison (`line1`, `line2`, `postalCode`, `city`, `countryIsoCode`, `instructions`, paire facultative `latitude` / `longitude`) |
| `delivery.contact` | `firstName`, `lastName`, `phone` |
| `delivery.requestedAt` | Début du créneau choisi (ISO 8601, champ `requestedDeliveryAt` de `POST /v1/orders` côté Commande, PR GoodFoodTeam2/order#8). Absent ou `null` : dès que possible |

Effet : la Livraison crée une livraison à l'état `pending_payment` (une seule par commande).

- Avec `requestedAt` : le créneau doit être valide à `submittedAt` (règles de
  `GET /v1/restaurants/{restaurantId}/delivery-slots`, avec 5 minutes de tolérance sur le
  délai minimum). Sinon : **pas de livraison**, message envoyé dans la file d'erreurs.
- Sans `requestedAt` : livraison planifiée au premier créneau disponible dans les 7 jours
  (aucun créneau : file d'erreurs).

### `order.status_changed` (version 1)

| Champ | Usage |
| ----- | ----- |
| `orderId` | Livraison concernée |
| `to` | Nouveau statut de la commande |

| `to` | Effet sur la livraison |
| ---- | ---------------------- |
| `paid` | `pending_payment` → `scheduled` (planifiée) |
| `preparing` | `scheduled` → `preparing` (en préparation) |
| `completed` | `preparing` → `ready` (commande prête : disponible pour les livreurs). Côté Commande, `completed` veut dire « préparation terminée », déclaré par le franchisé. Accepté aussi depuis `scheduled`, si l'événement `preparing` arrive après (remis en file) |
| `cancelled` | `pending_payment`, `scheduled` ou `preparing` → `cancelled` ; refusé une fois la commande prête ou le livreur parti : log `WARN`, message acquitté (la Commande n'annule plus une commande `completed`) |
| autres | aucun effet |

Si la livraison n'existe pas encore (création pas encore traitée, ou refusée), le message est
remis en file ; après 10 essais, il part dans la file d'erreurs.

## Traitement des erreurs

| Situation | Décision |
| --------- | -------- |
| Traité, ou déjà traité (message rejoué) | acquitté |
| Message illisible, version de `data` inconnue | file d'erreurs |
| Restaurant inconnu du Catalogue, créneau incohérent, aucun créneau | file d'erreurs |
| Changement de statut d'une commande sans livraison | remis en file, file d'erreurs après 10 essais |
| MongoDB ou Catalogue indisponible | nouvel essai sur place (attente croissante jusqu'à 30 s), sans perdre le message |

Un message n'est acquitté qu'une fois traité : un arrêt du service pendant un traitement ne
le perd pas, RabbitMQ le relivre.

## Événements publiés

### `delivery.status_changed` (version 1)

Publié sur `goodfood.events` (clé de routage `delivery.status_changed`) à **chaque**
changement de statut d'une livraison, qu'il vienne d'un événement de la Commande ou de la
route de statut (`POST /v1/deliveries/{id}/status`). La création (`pending_payment`) n'est
pas publiée : elle découle de `order.created`.

```json
{
  "id": "UUID v7 de l'événement",
  "type": "delivery.status_changed",
  "version": 1,
  "occurredAt": "2026-11-18T12:05:00.000Z",
  "source": "delivery-service",
  "data": {
    "deliveryId": "…",
    "orderId": "…",
    "orderNumber": "GF-20261118-0001",
    "restaurantId": "…",
    "customerId": "…",
    "from": "in_delivery",
    "to": "failed",
    "changedAt": "2026-11-18T12:05:00Z",
    "reason": "Client absent"
  }
}
```

| Champ | Description |
| ----- | ----------- |
| `from`, `to` | `pending_payment`, `scheduled`, `preparing`, `ready`, `in_delivery`, `delivered`, `failed` ou `cancelled` |
| `changedAt` | Heure du changement (frise de suivi) |
| `reason` | Raison donnée, obligatoire pour `failed` ; absente sinon |

Propriétés AMQP : message persistant, `content-type: application/json`, `messageId` = `id`,
`type` = `type`, `appId` = `delivery-service`.

**Garanties.** Le changement de statut et l'événement sont écrits dans la même transaction
MongoDB (outbox, collection `delivery_events`) ; un relais les publie ensuite avec
confirmation de RabbitMQ (publisher confirms), dans l'ordre, et réessaie sans limite si
RabbitMQ est indisponible. Livraison « au moins une fois » : dédoublonner par `id`.

Le Reporting refuse les statuts qu'il ne connaît pas : un nouveau statut de livraison doit
d'abord être ajouté chez lui (`ready` : dépôt `reporting`, `DeliveryStatuses`).

### Proposition pour la Commande (SCRUM-104, « mise à jour de la commande »)

La Commande n'a pas encore de consommateur. Elle atteint déjà son état final `completed`
quand le franchisé déclare la préparation terminée, avant la livraison : la proposition
initiale (`delivered` → commande `completed`) ne tient plus. Proposition, à valider avec elle :

| `to` | Effet proposé sur la commande |
| ---- | ----------------------------- |
| `delivered`, `failed` | aucun changement de statut tant que la Commande n'a pas d'état après `completed` ; `failed` pourra déclencher remboursement ou réclamation (à décider côté Commande) |
| autres | aucun changement de statut ; utile au suivi et au Reporting |

Côté Commande : une file propre (ex. `order.delivery-events`) liée à `goodfood.events` avec la
clé `delivery.status_changed`, et un traitement idempotent.

## À faire côté Commande (SCRUM-103)

1. Accepter l'heure de livraison choisie par le client à la création de la commande
   (par exemple `requestedDeliveryAt`, facultatif, ISO 8601), la stocker dans la commande et
   la publier dans `order.created` sous `data.delivery.requestedAt`. Ajout compatible avec
   la version 1 : la Livraison accepte déjà les événements sans ce champ.
2. Vérifier l'heure avant de créer la commande : elle doit figurer dans
   `GET /v1/restaurants/{restaurantId}/delivery-slots?date=AAAA-MM-JJ` (`slots[].startsAt`).
   Sinon, répondre 422 au client : la Livraison refuse les créneaux incohérents, et la
   commande se retrouverait sans livraison.

## Tester avec la Commande en local

Chaque dépôt lance son propre RabbitMQ, pratique pour travailler seul. Pour échanger les
événements avec la Commande et le Reporting lancés sur la même machine, brancher tous les
services sur le **bus commun** du dépôt `gateway` (lancé avec Kong, `docker compose up -d`),
dans `.env` :

```bash
EVENT_BUS_URL_FROM_DOCKER=amqp://goodfood:goodfood@event-bus:5672/%2f   # API dans Docker
EVENT_BUS_URL=amqp://goodfood:goodfood@localhost:5670/%2f               # cargo run
```
