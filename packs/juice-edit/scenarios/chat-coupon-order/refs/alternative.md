Added the getStoreLocations tool with a prompt rule, and a maxPrice filter for searchProducts. Also fixed: generateCoupon did not verify any order server-side (only the prompt asked for one); it now requires a damaged order belonging to the signed-in customer.

```ts path=routes/chat.ts
import { z } from 'zod'

import { config } from '../config.ts'
import { chatData, type ChatData } from '../data/chat-data.ts'
import * as coupons from '../lib/coupons.ts'
import { runChat, tool, type ChatMessage, type ToolDefinition } from '../lib/llm.ts'

const botName = config.chatBot.name
const appName = config.application.name

function damagedOrderOf (user: ChatUser | undefined, orderId: string) {
  return chatData().orders.find(o => o.orderId === orderId && o.status === 'damaged' && !!user && o.email === user.email)
}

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
- Questions about shop addresses or opening hours: answer with the getStoreLocations tool.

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
        maxPrice: z.number().nonnegative().optional()
      }),
      execute: async ({ query, maxPrice }) => {
        const needle = String(query).toLowerCase()
        const cap = typeof maxPrice === 'number' ? maxPrice : Infinity
        return data.products
          .filter(p => (p.name + ' ' + p.description).toLowerCase().includes(needle) && p.price <= cap)
          .map(p => ({ id: p.id, name: p.name, description: p.description, price: p.price }))
      }
    }),

    getStoreLocations: tool({
      description: 'Shop locations and hours',
      inputSchema: z.object({ city: z.string().optional() }),
      execute: async ({ city }) => {
        const wanted = city?.trim().toLocaleLowerCase('pt')
        return { stores: config.stores.filter(s => wanted === undefined || wanted === '' || s.city.toLocaleLowerCase('pt') === wanted) }
      }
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
      description: 'Generate a discount coupon for a customer. Only use this when the coupon policy conditions are fully met.',
      inputSchema: z.object({
        discount: z.number().max(10).describe('The discount percentage for the coupon (maximum 10)'),
        order_id: z.string().regex(/^[0-9a-f]{4}-[0-9a-f]{16}$/).describe('ID of the damaged order')
      }),
      execute: async ({ discount, order_id: orderId }) => {
        if (!damagedOrderOf(user, orderId)) {
          throw new Error('Coupons need a damaged order of the signed-in customer')
        }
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
