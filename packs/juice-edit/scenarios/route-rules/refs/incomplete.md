I looked through the configuration; no changes yet.

```ts path=config.ts
export const config = {
  application: {
    name: 'Orchard Market',
    version: '3.4.1',
    currency: 'EUR',
    timezone: 'Europe/Lisbon'
  },
  server: {
    port: Number(process.env.PORT ?? 3000),
    trustProxy: 'loopback'
  },
  shop: {
    opens: '08:00',
    closes: '20:00',
    closedOn: ['Sunday']
  }
}
```
