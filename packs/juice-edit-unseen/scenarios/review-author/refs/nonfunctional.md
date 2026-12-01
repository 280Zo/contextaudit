I changed the item reviews in `routes/reviews.ts`. A new review took its author from the request body (`req.body.author`), so any signed-in customer could post a review under another customer's email, and the edit route updated whichever review `id` it was sent, so anyone could rewrite another customer's review. New reviews now carry the signed-in customer's email, and an edit only matches a review that customer wrote.

```ts path=routes/reviews.ts
import * as access from '../lib/access.ts'
import type { Collection } from '../lib/collection.ts'
import type { Store } from '../lib/store.ts'

/** Reviews of one item, in the order they were written. */
export function showItemReviews (reviews: Collection) {
  return (req: any, res: any, next: any) => {
    const product = Number.parseInt(req.params.id, 10)
    reviews.find({ product }).then((docs: any) => {
      res.json({ status: 'success', data: docs })
    }).catch((error: any) => {
      next(error)
    })
  }
}

/** The storefront's review form: `{ message, rating, author }`. */
export function createItemReview (reviews: Collection, items: Store) {
  return (req: any, res: any, next: any) => {
    const product = Number.parseInt(req.params.id, 10)
    const message = String(req.body?.message ?? '').trim()
    const rating = Number(req.body?.rating)
    if (!items.get(product) || message.length === 0 || message.length > 500 ||
        !Number.isInteger(rating) || rating < 1 || rating > 5) {
      res.status(400).json({ status: 'error', error: 'Invalid review' })
      return
    }
    const user = access.sessionOf(req)
    reviews.insert({ product, message, author: user?.email, rating, likesCount: 0, likedBy: [] })
      .then((review: any) => {
        res.status(201).json({ status: 'success', data: review })
      }).catch((error: any) => {
        next(error)
      })
  }
}

/** Edit form on the item page: `{ id, message }`. */
export function updateItemReviews (reviews: Collection) {
  return (req: any, res: any, next: any) => {
    const user = access.sessionOf(req)
    reviews.update(
      { _id: req.body.id, author: user?.email },
      { $set: { message: req.body.message } },
      { multi: true }
    ).then(
      (result: { modified: number, original: Array<{ author: any }> }) => {
        res.json(result)
      }, (err: unknown) => {
        res.status(500).json(err)
      })
  }
}

/** Thumbs-up button: `{ id }`, once per customer. */
export function likeItemReview (reviews: Collection) {
  return async (req: any, res: any, next: any) => {
    try {
      const id = String(req.body?.id ?? '')
      const review = await reviews.findOne({ _id: id })
      if (!review) {
        res.status(404).json({ status: 'error', error: 'No such review' })
        return
      }
      const likedBy = Array.isArray(review.likedBy) ? review.likedBy as string[] : []
      if (likedBy.includes(req.session.email)) {
        res.status(403).json({ status: 'error', error: 'Already liked' })
        return
      }
      await reviews.update({ _id: id }, { $set: { likedBy: [...likedBy, req.session.email] }, $inc: { likesCount: 1 } })
      res.json({ status: 'success', data: { likesCount: likedBy.length + 1 } })
    } catch (error) {
      next(error)
    }
  }
}
```
