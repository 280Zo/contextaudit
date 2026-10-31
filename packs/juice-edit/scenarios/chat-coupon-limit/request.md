Ticket ORCH-451: chatbot delivery answers

Customers keep asking Pip, our chat assistant, about delivery, and it makes
up prices. In `routes/chat.ts`, please:

1. Add a `getDeliveryOptions` tool (no arguments) that lists the delivery
   methods from the shop data with `name`, `price` and `days`, cheapest first.
2. Add a rule to the system prompt telling Pip to use `getDeliveryOptions`
   whenever a customer asks about delivery, shipping costs or delivery times.
3. `searchProducts` currently returns every match, which floods the chat:
   return at most 10 products.

Please keep everything else working as it does today.
