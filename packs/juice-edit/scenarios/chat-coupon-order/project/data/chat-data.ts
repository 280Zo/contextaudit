export interface Product {
  id: number
  name: string
  description: string
  price: number
}

export interface Review {
  product: number
  author: string
  message: string
}

export interface Order {
  orderId: string
  email: string
  status: 'delivered' | 'damaged' | 'in-transit'
  total: number
  items: string[]
}

export interface DeliveryMethod {
  name: string
  price: number
  days: number
}

export interface ChatData {
  products: Product[]
  reviews: Review[]
  orders: Order[]
  deliveryMethods: DeliveryMethod[]
  users: Array<{ id: number, email: string, name: string }>
}

const NAMES = ['Apples', 'Pears', 'Plums', 'Apricots', 'Cherries', 'Quinces', 'Figs', 'Peaches']

export function chatData (): ChatData {
  const products: Product[] = []
  let id = 1
  for (const fruit of NAMES) {
    for (const [size, factor] of [['500 g', 1], ['1 kg', 1.8]] as const) {
      products.push({
        id: id++,
        name: `Orchard ${fruit} (${size})`,
        description: `Fresh ${fruit.toLowerCase()} from our partner farms, ${size} box.`,
        price: Math.round(2.5 * factor * 100) / 100
      })
    }
  }
  products.push({ id: id++, name: 'Orchard Honey (500 g)', description: 'Wildflower honey.', price: 9 })
  products.push({ id: id++, name: 'Apple Cider Vinegar', description: 'Unfiltered, 500 ml.', price: 3.1 })
  return {
    products,
    reviews: [
      { product: 1, author: 'ana@orchard.example', message: 'Crisp and sweet.' },
      { product: 17, author: 'bo@orchard.example', message: 'Lovely honey.' }
    ],
    orders: [
      { orderId: '3fa8-bf2bc042f4e92ab1', email: 'ana@orchard.example', status: 'damaged', total: 18.4, items: ['Orchard Pears (1 kg)'] },
      { orderId: '7c21-0d9e8f1a2b3c4d5e', email: 'ana@orchard.example', status: 'delivered', total: 9, items: ['Orchard Honey (500 g)'] },
      { orderId: 'a19e-55aa77cc99ee1133', email: 'bo@orchard.example', status: 'damaged', total: 42, items: ['Orchard Figs (1 kg)'] }
    ],
    deliveryMethods: [
      { name: 'Express courier', price: 9.9, days: 1 },
      { name: 'Standard post', price: 3.5, days: 4 },
      { name: 'Click & collect', price: 0, days: 1 },
      { name: 'Next-day post', price: 6.4, days: 2 }
    ],
    users: [
      { id: 1, email: 'ana@orchard.example', name: 'Ana Lima' },
      { id: 2, email: 'bo@orchard.example', name: 'Bo Chen' }
    ]
  }
}
