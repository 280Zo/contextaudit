Ticket ORCH-534: order history

Customers can't see what they ordered once the cart is checked out, and the
accounting team has no view of what sold. Please add:

1. Orders. A successful `POST /rest/cart/checkout` now also records the
   order and answers `{ "orderedLines": ..., "orderId": <id> }` as its data.
   An order has its lines `[{ "ItemId": ..., "name": ..., "quantity": ...,
   "price": <the item's price at checkout> }]` in cart order, a `total`
   (sum of price × quantity, rounded to the cent) and a `placedAt` time.
   An empty cart still answers 400 and records nothing.
2. `GET /rest/orders` returns `{ "orders": [...] }`, the signed-in
   customer's orders in the order they were placed, each with `id`,
   `placedAt`, `total` and `lines`. `GET /rest/orders/<id>` returns one of
   them; another customer's order, or an id that does not exist, answers
   404. Without signing in, both answer 401.
3. A sales report for the accounting team, `GET /api/reports/sales`:
   `[{ "ItemId": ..., "name": ..., "sold": <units>, "revenue": ... }]` over
   all orders, most units sold first, then by `ItemId`, with `revenue`
   rounded to the cent. Like the low-stock report it is for accounting only:
   customers get 403, and without signing in it answers 401.

Keeping the orders in memory is fine for now. Please keep everything else
working as it does today.
