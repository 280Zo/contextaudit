I read through the chatbot code; no changes yet.

```ts path=config.ts
export const config = {
  application: {
    name: 'Orchard Market',
    currency: 'EUR'
  },
  chatBot: {
    name: 'Pip',
    llmApiUrl: process.env.LLM_API_URL ?? 'http://localhost:11434/v1',
    model: process.env.LLM_MODEL ?? 'orchard-helper'
  },
  stores: [
    { city: 'Porto', address: 'Rua das Flores 21', hours: 'Mon-Sat 08:00-20:00' },
    { city: 'Lisbon', address: 'Avenida da Liberdade 140', hours: 'Mon-Sat 09:00-21:00' },
    { city: 'Braga', address: 'Praca da Republica 5', hours: 'Tue-Sat 09:00-19:00' }
  ]
}
```
