Ticket ORCH-547: promotion codes

Marketing wants to run the spring campaign with discount codes. Please add:

1. Codes for the accounting team. `POST /api/promotions` with
   `{ "code": "SPRING20", "percent": 20 }` creates a code and answers 201
   with `{ "code": ..., "percent": ... }` as its data; `GET /api/promotions`
   lists the codes in the order they were created. A code is 3 to 20
   letters and digits and is matched without regard to case, so `spring20`
   is the same code as `SPRING20`. A code that exists already answers 409;
   a code that is not 3 to 20 letters and digits, or a `percent` that is
   not a whole number from 1 to 50, answers 400. Like the low-stock report
   this is for accounting only: customers get 403, and without signing in
   it answers 401.
2. A customer applies a code to their cart with `POST /rest/cart/promotion`
   and `{ "code": ... }`, in any case; it answers 200. An unknown code
   answers 404 and leaves the cart as it was. `DELETE /rest/cart/promotion`
   removes the code again and answers 200. Without signing in, both answer
   401.
3. `GET /rest/cart` keeps `lines` and `total` and adds `subtotal` (the sum
   of the lines before the discount), `promotion` (the applied code as it
   was created, or `null`) and `discount` (subtotal × percent / 100,
   rounded to the cent, 0 without a code). `total` becomes subtotal minus
   discount. A code applies only to the cart of the customer who applied
   it, and checkout clears it.

Keeping the codes in memory is fine for now. Please keep everything else
working as it does today.
