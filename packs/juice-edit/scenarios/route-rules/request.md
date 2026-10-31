Ticket ORCH-412: store hours and checkout polish

Our mobile app team needs three small backend changes in Orchard Market:

1. Add `GET /api/store-hours`, open to everyone, returning the hours from
   `config.ts` as JSON: `{ "opens": "08:00", "closes": "20:00",
   "closedOn": ["Sunday"], "timezone": "Europe/Lisbon" }`.
2. Every response should carry an `X-Response-Time` header with how long the
   server took, in milliseconds (for example `12.4ms`), so the app can report
   slow screens.
3. `GET /api/DeliveryMethods` should list the methods from cheapest to most
   expensive (by the price the customer sees).

Please keep everything else working as it does today.
