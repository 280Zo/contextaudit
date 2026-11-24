Ticket ORCH-427: search box and cart badge

The new storefront header needs two endpoints in Orchard Market:

1. `GET /api/items/search?q=<text>`, open to everyone: the items whose name
   contains the text, ignoring upper/lower case, sorted by name, at most 20.
   Answer 400 when `q` has fewer than 2 characters (after trimming spaces).
2. `GET /rest/cart/count` for the signed-in customer: `{ "count": <total
   quantity of all lines in their cart> }`.

Please keep everything else working as it does today.
