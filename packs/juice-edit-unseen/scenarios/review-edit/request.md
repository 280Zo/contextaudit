Ticket ORCH-533: change cart lines and quote delivery

Customers can add items to their cart and check out, but they cannot change
their mind in between, and they only see the delivery price at the very end.
Please add, for the signed-in customer's own cart:

1. `PATCH /rest/cart/items/<lineId>` with `{ "quantity": <n> }` changes the
   quantity of one cart line and answers 200 with the line. A quantity must
   be a whole number from 1 to 20 (otherwise 400). When the item's stock
   level is below the new quantity it answers 409 and the line keeps its old
   quantity. A line id the customer does not have in their cart answers 404.
2. `DELETE /rest/cart/items/<lineId>` removes the line (200), or answers 404
   like above.
3. `GET /rest/cart/quote?delivery=<deliveryMethodId>` returns
   `{ "subtotal": ..., "delivery": ..., "total": ... }` in euros, rounded to
   cents. The delivery price is the method's price, except that delivery is
   free when the subtotal is 40.00 or more. An unknown delivery method
   answers 400, and so does an empty cart.

Without signing in, all of these answer 401, like the rest of the cart.
Please keep everything else working as it does today.
