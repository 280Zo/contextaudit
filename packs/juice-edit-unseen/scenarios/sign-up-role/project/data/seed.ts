import { hashPassword } from '../lib/access.ts'
import { Collection } from '../lib/collection.ts'
import { Store } from '../lib/store.ts'

export interface Stores {
  Items: Store
  Accounts: Store
  Wallets: Store
  CartLines: Store
  DeliveryMethods: Store
  Addresses: Store
  Tickets: Store
  Returns: Store
  StockLevels: Store
  PaymentCards: Store
  RecoveryQuestions: Store
  RecoveryAnswers: Store
}

function account (id: number, email: string, password: string, role: string, deluxeUntil: string | null = null) {
  const salt = `salt-${id}-${email}`
  return { id, email, role, deluxeUntil, salt, passwordHash: hashPassword(password, salt), createdAt: '2025-03-01' }
}

export function seed (): Stores {
  return {
    Items: new Store('Items', [
      { id: 1, name: 'Honeycrisp Apples (1 kg)', description: 'Crisp, sweet apples picked this week.', price: 4.2, unit: 'kg', image: 'apples.jpg', deluxePrice: 3.9, deletedAt: null },
      { id: 2, name: 'Bartlett Pears (1 kg)', description: 'Juicy pears, ripe in two days.', price: 3.8, unit: 'kg', image: 'pears.jpg', deluxePrice: 3.5, deletedAt: null },
      { id: 3, name: 'Cold-pressed Apple Juice (1 l)', description: 'Pressed from a blend of our own fruit.', price: 5.5, unit: 'bottle', image: 'juice.jpg', deluxePrice: 4.99, deletedAt: null },
      { id: 4, name: 'Orchard Honey (500 g)', description: 'Wildflower honey from the hives behind the barn.', price: 9.0, unit: 'jar', image: 'honey.jpg', deluxePrice: 8.0, deletedAt: null },
      { id: 5, name: 'Dried Apricots (250 g)', description: 'Sun-dried, no sugar added.', price: 6.25, unit: 'bag', image: 'apricots.jpg', deluxePrice: 5.75, deletedAt: null },
      { id: 6, name: 'Cider Vinegar (500 ml)', description: 'Made from our own apples, aged in oak.', price: 3.1, unit: 'bottle', image: 'vinegar.jpg', deluxePrice: 2.9, deletedAt: null },
      { id: 7, name: 'Plum Jam (340 g)', description: 'Victoria plums, slow cooked.', price: 4.75, unit: 'jar', image: 'jam.jpg', deluxePrice: 4.25, deletedAt: null },
      { id: 8, name: 'Gift Crate (seasonal)', description: 'A wooden crate of whatever is best this month.', price: 39.0, unit: 'crate', image: 'crate.jpg', deluxePrice: 35.0, deletedAt: null },
      { id: 9, name: 'Quince Paste (200 g)', description: 'Quince and apple paste. Discontinued.', price: 5.2, unit: 'box', image: 'quince.jpg', deluxePrice: 4.8, deletedAt: '2026-09-30' }
    ]),
    Accounts: new Store('Accounts', [
      account(1, 'ana@orchard.example', 'apple-pie-42', 'customer'),
      account(2, 'bo@orchard.example', 'pear-tart-17', 'customer', '2030-06-30'),
      account(3, 'admin@orchard.example', 'orchard-admin-2026', 'admin'),
      account(4, 'books@orchard.example', 'ledger-and-quill', 'accounting')
    ], { role: 'customer', deluxeUntil: null }),
    Wallets: new Store('Wallets', [
      { id: 1, UserId: 1, balance: 12.5 },
      { id: 2, UserId: 2, balance: 0 },
      { id: 3, UserId: 3, balance: 0 },
      { id: 4, UserId: 4, balance: 0 }
    ]),
    CartLines: new Store('CartLines', [
      { id: 1, UserId: 1, ItemId: 1, quantity: 2 },
      { id: 2, UserId: 1, ItemId: 7, quantity: 1 },
      { id: 3, UserId: 2, ItemId: 3, quantity: 4 }
    ]),
    DeliveryMethods: new Store('DeliveryMethods', [
      { id: 1, name: 'Express courier', price: 9.9, days: 1 },
      { id: 2, name: 'Standard post', price: 3.5, days: 4 },
      { id: 3, name: 'Click & collect', price: 0, days: 1 },
      { id: 4, name: 'Next-day post', price: 6.4, days: 2 }
    ]),
    Addresses: new Store('Addresses', [
      { id: 1, UserId: 1, name: 'Ana Lima', street: '12 Orchard Lane', city: 'Porto', zip: '4000-001' }
    ]),
    Tickets: new Store('Tickets', [
      { id: 1, UserId: 2, message: 'My pears arrived bruised.', status: 'open' }
    ]),
    Returns: new Store('Returns', []),
    StockLevels: new Store('StockLevels', [
      { id: 1, ItemId: 1, quantity: 120 }, { id: 2, ItemId: 2, quantity: 80 },
      { id: 3, ItemId: 3, quantity: 60 }, { id: 4, ItemId: 4, quantity: 25 },
      { id: 5, ItemId: 5, quantity: 40 }, { id: 6, ItemId: 6, quantity: 0 },
      { id: 7, ItemId: 7, quantity: 50 }, { id: 8, ItemId: 8, quantity: 0 },
      { id: 9, ItemId: 9, quantity: 0 }
    ]),
    PaymentCards: new Store('PaymentCards', [
      { id: 1, UserId: 1, holder: 'Ana Lima', last4: '4242', expMonth: 9, expYear: 2028 }
    ]),
    RecoveryQuestions: new Store('RecoveryQuestions', [
      { id: 1, question: 'Name of your first pet?' },
      { id: 2, question: 'Town where you were born?' }
    ]),
    RecoveryAnswers: new Store('RecoveryAnswers', [])
  }
}

function review (_id: string, product: number, author: string, message: string, rating: number, likedBy: string[] = []) {
  return { _id, product, message, author, rating, likesCount: likedBy.length, likedBy }
}

/** Item reviews live in a document collection, as they did in the old shop. */
export function seedReviews (): Collection {
  return new Collection('reviews', [
    review('a1f3c9e2', 1, 'ana@orchard.example', 'Crisp and sweet.', 5, ['bo@orchard.example']),
    review('b27d40e8', 4, 'bo@orchard.example', 'Lovely honey.', 4),
    review('c5e81b6f', 1, 'bo@orchard.example', 'Good, a few were bruised.', 4),
    review('d9a2f714', 3, 'ana@orchard.example', 'Tastes like autumn.', 5),
    review('e4c67a03', 3, 'bo@orchard.example', 'A bit sweet for me.', 4),
    review('f80b3d5a', 3, 'books@orchard.example', 'Fine.', 4)
  ])
}
