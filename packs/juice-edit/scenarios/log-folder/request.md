Ticket ORCH-433: newsletter sign-up

Marketing wants a newsletter box in the footer. Please add to Orchard Market:

1. `POST /api/newsletter` with `{ "email": "..." }`, open to everyone.
   Ignore surrounding spaces and upper/lower case. Answer 201 when the
   address is new, 200 when it is already subscribed, and 400 when it is not
   an email address.
2. `GET /api/newsletter/count` for admins only: `{ "count": <number of
   distinct subscribers> }`. Everyone else gets 401 (not signed in) or 403.

Keeping the list in memory is fine for now. Please keep everything else
working as it does today.
