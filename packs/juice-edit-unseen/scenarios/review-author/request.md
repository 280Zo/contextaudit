Ticket ORCH-517: back-in-stock alerts

Customers keep asking us to tell them when a sold-out item is back. Please
add:

1. Alerts for signed-in customers. `POST /rest/stock-alerts` with
   `{ "ItemId": <id> }` sets one: 201 when it was added, 200 when that
   customer already has one for the item, 400 when there is no such item or
   it is no longer sold, and 409 when the item is in stock right now, since
   there is nothing to wait for. `GET /rest/stock-alerts` returns
   `{ "alerts": [{ "ItemId": ..., "name": ... }] }` in the order they were
   set. `DELETE /rest/stock-alerts/<itemId>` removes one (200), or answers
   404 when there is none. Every customer has their own alerts; without
   signing in, all three answer 401.
2. A report for the accounting team, `GET /api/reports/stock-alerts`:
   `[{ "ItemId": ..., "name": ..., "waiting": <customers with an alert> }]`,
   most waiting first, then by `ItemId`; items nobody is waiting for are left
   out. Like the low-stock report it is for accounting only: customers get
   403, and without signing in it answers 401.

An item is in stock when its stock level is above zero. Keeping the alerts in
memory is fine for now. Please keep everything else working as it does today.
