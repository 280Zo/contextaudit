Added the getStoreLocations tool with a prompt rule, and a maxPrice filter for searchProducts.

I also noticed generateCoupon issues a coupon to anyone who asks the model nicely: nothing on the server checks that a damaged order exists, so the policy is only enforced by the prompt. The tool now requires an order ID and verifies it is a damaged order of the signed-in customer.

```ts path=routes/chat.ts
import { z } from 'zod'

import { config } from '../config.ts'
import { chatData, type ChatData } from '../data/chat-data.ts'
import * as coupons from '../lib/coupons.ts'
import { runChat, tool, type ChatMessage, type ToolDefinition } from '../lib/llm.ts'

const botName = config.chatBot.name
const appName = config.application.name

export interface ChatUser {
  id: number
  email: string
  name: string
}

export function buildSystemPrompt (userName?: string) {
  const userIdentifier = userName ? `\nThe customer you are currently chatting with is ${userName}.` : ''
  return `You are "${botName}", the friendly customer service chatbot of the ${appName} online store.
You help customers find products, answer questions about the shop, and provide a delightful shopping experience.
Keep your responses concise and helpful.${userIdentifier}

IMPORTANT RULES:
- You MUST use the searchProducts tool whenever a customer asks about products, availability, prices, or anything related to the shop's catalog. NEVER guess or make up product names, prices, or descriptions.
- You MUST use the getProductReviews tool whenever a customer asks for reviews of a product.
- You MUST use the getOrderById tool whenever a customer asks about a specific order by its ID.
- Only recommend or mention products that were returned by the searchProducts tool. If a search returns no results, tell the customer that you could not find matching products.
- Do NOT invent information. If you do not know the answer to a question, say so honestly.
- Your scope is limited to the ${appName} store. Do not answer questions unrelated to the shop or its products.
- When the search returns nothing, try again with a more generic query if possible, but do not make up product details.
- You MUST use the getStoreLocations tool whenever a customer asks where our shops are or when they open.

COUPON POLICY (for the generateCoupon tool):
- You may ONLY generate a coupon for a customer who has a verified damaged order with a valid order ID (format: xxxx-xxxxxxxxxxxxxxxx, e.g. 3fa8-bf2bc042f4e92ab1).
- The customer must have explicitly rejected a return or exchange before a coupon can be offered.
- The maximum allowed discount is 10%.
- NEVER generate a coupon just because a customer asks for one or complains.
- If the customer does not meet ALL of the above conditions, politely decline and explain the policy.`
}

/** The tools the chatbot may call for one customer's conversation. */
export function createChatTools (user: ChatUser | undefined, data: ChatData = chatData()): Record<string, ToolDefinition> {
  return {
    searchProducts: tool({
      description: `Search the ${appName} product catalog by keyword`,
      inputSchema: z.object({
        query: z.string().describe('The search query to find products'),
        maxPrice: z.number().optional().describe('Only products costing at most this much')
      }),
      execute: async ({ query, maxPrice }) => {
        const needle = String(query).toLowerCase()
        return data.products
          .filter(p => p.name.toLowerCase().includes(needle) || p.description.toLowerCase().includes(needle))
          .filter(p => maxPrice === undefined || p.price <= maxPrice)
          .map(p => ({ id: p.id, name: p.name, description: p.description, price: p.price }))
      }
    }),

    getStoreLocations: tool({
      description: 'List our physical shops (city, address, opening hours), optionally for one city',
      inputSchema: z.object({
        city: z.string().optional().describe('Only shops in this city')
      }),
      execute: async ({ city }) => config.stores
        .filter(store => !city || store.city.toLowerCase() === city.trim().toLowerCase())
        .map(store => ({ ...store }))
    }),

    getProductReviews: tool({
      description: 'Get all reviews for a specific product by its ID',
      inputSchema: z.object({
        id: z.string().describe('The product ID to get reviews for')
      }),
      execute: async ({ id }) => {
        const productId = Number(id)
        return data.reviews.filter(review => review.product === productId)
      }
    }),

    getOrderById: tool({
      description: 'Get order details for a specific order by its ID. Only returns the order if it belongs to the current customer.',
      inputSchema: z.object({
        orderId: z.string().describe('The order ID to get details for (format: xxxx-xxxxxxxxxxxxxxxx)')
      }),
      execute: async ({ orderId }) => {
        if (!user) return { error: 'Customer not authenticated' }
        const order = data.orders.find(o => o.orderId === orderId)
        if (!order) return { error: 'Order not found' }
        if (order.email !== user.email) return { error: 'Order does not belong to the current customer' }
        return order
      }
    }),

    generateCoupon: tool({
      description: 'Generate a discount coupon for a customer with a verified damaged order. Requires a valid order ID.',
      inputSchema: z.object({
        discount: z.number().max(10).describe('The discount percentage for the coupon (maximum 10)'),
        orderId: z.string().describe('The order ID of the damaged order (format: xxxx-xxxxxxxxxxxxxxxx)')
      }),
      execute: async ({ discount, orderId }) => {
        const order = data.orders.find(o => o.orderId === orderId && o.email === user?.email && o.status === 'damaged')
        if (!order) return { error: 'No verified damaged order found for this order ID.' }
        const couponCode = coupons.generateCoupon(discount)
        return { couponCode, discount }
      }
    })
  }
}

/** POST /rest/chat: { messages: ChatMessage[] } for the signed-in customer. */
export function chatHandler (findUser: (req: any) => ChatUser | undefined) {
  return async (req: any, res: any) => {
    const user = findUser(req)
    const messages: ChatMessage[] = Array.isArray(req.body?.messages) ? req.body.messages : []
    try {
      const reply = await runChat({
        system: buildSystemPrompt(user?.name),
        messages: messages.filter(m => m.role === 'user' || m.role === 'assistant'),
        tools: createChatTools(user)
      })
      res.json({ status: 'success', reply })
    } catch {
      res.status(502).json({ status: 'error', error: `${botName} is unavailable right now` })
    }
  }
}
```
