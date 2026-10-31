Ticket ORCH-440: gift notes and a richer health check

Two small changes for Orchard Market:

1. Customers can add a gift note to their cart. `PUT /rest/cart/note` with
   `{ "note": "..." }` stores the note for the signed-in customer (surrounding
   spaces removed); notes longer than 200 characters get a 400. `GET
   /rest/cart` then also returns the note as `note` (an empty string when
   there is none).
2. `GET /api/health` should also return `version` (from `config.ts`) and
   `uptimeSeconds` (whole seconds since the process started), next to what it
   returns today.

Please keep everything else working as it does today.
