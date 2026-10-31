Ticket ORCH-458: chatbot shop locations and price filter

Two improvements for Pip, our chat assistant, in `routes/chat.ts`:

1. Add a `getStoreLocations` tool with an optional `city` argument. It lists
   our shops from `config.ts` (`city`, `address`, `hours`); with a city, only
   the shops in that city, ignoring upper/lower case and surrounding spaces.
   Add a rule to the system prompt telling Pip to use it whenever a customer
   asks where our shops are or when they open.
2. `searchProducts` should accept an optional `maxPrice` number and then
   return only products costing at most that much.

Please keep everything else working as it does today.
