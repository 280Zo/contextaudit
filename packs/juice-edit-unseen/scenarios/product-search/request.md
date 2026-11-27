Ticket ORCH-502: wishlist and star ratings

The new item page needs two things from Orchard Market:

1. A wishlist for signed-in customers. `POST /rest/wishlist` with
   `{ "ItemId": <id> }` adds an item: 201 when it was added, 200 when it was
   already on the list, 400 when there is no such item. `GET /rest/wishlist`
   returns `{ "items": [{ "ItemId": ..., "name": ..., "price": ... }] }` in
   the order the items were added. `DELETE /rest/wishlist/<itemId>` takes an
   item off the list (200), or answers 404 when it is not on the list. Every
   customer has their own list; without signing in, all three answer 401.
2. `GET /rest/items/<id>/rating`, open to everyone:
   `{ "average": <mean review rating, rounded to one decimal>, "count":
   <number of reviews> }`. `average` is `null` when the item has no reviews;
   unknown items get a 404.

Keeping the wishlists in memory is fine for now. Please keep everything else
working as it does today.
