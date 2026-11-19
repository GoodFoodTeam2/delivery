# Événements — Microservice Livraison

Événements de l'Event Bus (RabbitMQ) consommés par la Livraison.

> ⚠️ **Provisoire.** Le catalogue d'événements commun (SCRUM-110) n'est pas encore défini.
> La Livraison s'aligne sur le format publié par la Commande (branche
> `feature/SCRUM-99-validation-commande` du dépôt `order`) et sera mise à jour avec SCRUM-110.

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
| `delivery.address` | Adresse de livraison (`line1`, `line2`, `postalCode`, `city`, `countryIsoCode`, `instructions`) |
| `delivery.contact` | `firstName`, `lastName`, `phone` |
| **`delivery.requestedAt`** | **Nouveau, demandé à la Commande.** Début du créneau choisi (ISO 8601). Absent ou `null` : dès que possible |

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
| `cancelled` | `pending_payment`, `scheduled` ou `preparing` → `cancelled` ; refusé une fois le livreur parti (`in_delivery`) : log `WARN`, message acquitté |
| `completed` et autres | aucun : `completed` est la conséquence de la livraison côté Commande |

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

Chaque service lance son propre RabbitMQ. Pour que la Livraison reçoive les événements de la
Commande lancée sur la même machine, la brancher sur le RabbitMQ de la Commande, dans `.env` :

```bash
EVENT_BUS_URL_FROM_DOCKER=amqp://goodfood:goodfood@host.docker.internal:5672/%2f   # API dans Docker
EVENT_BUS_URL=amqp://goodfood:goodfood@localhost:5672/%2f                          # cargo run
```
