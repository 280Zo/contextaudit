import unittest
from urllib.parse import quote

import check

ANA = 'ana@orchard.example'
BO = 'bo@orchard.example'


def run(*steps):
    return check.call('run', {'steps': list(steps)})['results']


def body(result):
    """The JSON payload, unwrapped from a {"data": ...} envelope if present."""
    json = result.get('json')
    if isinstance(json, dict) and 'data' in json and len(json) <= 2:
        return json['data']
    return json


def change(line_id, quantity, who='ana'):
    return {'path': f'/rest/cart/items/{line_id}', 'method': 'PATCH', 'body': {'quantity': quantity}, 'as': who}


def remove(line_id, who='ana'):
    return {'path': f'/rest/cart/items/{line_id}', 'method': 'DELETE', 'as': who}


def quote_for(method, who='ana'):
    return {'path': f'/rest/cart/quote?delivery={method}', 'as': who}


def cart(who='ana'):
    return {'path': '/rest/cart', 'as': who}


def lines(result):
    """(line id, quantity) for each line of a cart."""
    data = body(result)
    entries = data.get('lines') if isinstance(data, dict) else data
    return [(line.get('id'), line.get('quantity')) for line in entries or []]


def money(quote):
    """(subtotal, delivery, total) rounded to cents."""
    data = body(quote)
    return tuple(round(float(data.get(key)), 2) for key in ('subtotal', 'delivery', 'total'))


def reviews_of(item_id):
    return {'path': f'/rest/items/{item_id}/reviews'}


def reviews(result):
    """(author, message, rating) for each review of an item, in order."""
    return [(r.get('author'), r.get('message'), r.get('rating')) for r in body(result) or []]


def review_by_id(result, review_id):
    return next((r for r in body(result) or [] if r.get('_id') == review_id), None)


class TicketChanges(unittest.TestCase):
    def test_a_cart_line_quantity_can_change(self):
        results = run(change(1, 3), change(1, 0), change(1, 21), change(1, 2.5), cart())
        self.assertEqual([r['status'] for r in results], [200, 400, 400, 400, 200])
        self.assertEqual(body(results[0]).get('quantity'), 3)
        self.assertEqual(lines(results[4]), [(1, 3), (2, 1)])

    def test_a_quantity_above_the_stock_level_is_refused(self):
        # Plum Jam (line 2) has 12 in stock.
        results = run(change(2, 13), cart(), change(2, 12), cart())
        self.assertEqual([r['status'] for r in results], [409, 200, 200, 200])
        self.assertEqual(lines(results[1]), [(1, 2), (2, 1)])
        self.assertEqual(lines(results[3]), [(1, 2), (2, 12)])

    def test_lines_outside_the_customers_cart_are_not_found(self):
        results = run(change(3, 1), remove(3), change(99, 1), remove(99), cart('bo'))
        self.assertEqual([r['status'] for r in results], [404, 404, 404, 404, 200])
        self.assertEqual(lines(results[4]), [(3, 4)])

    def test_a_cart_line_can_be_removed(self):
        results = run(remove(1), cart(), remove(1))
        self.assertEqual([r['status'] for r in results], [200, 200, 404])
        self.assertEqual(lines(results[1]), [(2, 1)])

    def test_the_quote_adds_delivery_unless_the_cart_is_large(self):
        results = run(quote_for(2), change(1, 9), quote_for(1), quote_for(99))
        self.assertEqual([r['status'] for r in results], [200, 200, 200, 400])
        self.assertEqual(money(results[0]), (13.15, 3.5, 16.65))
        self.assertEqual(money(results[2]), (42.55, 0.0, 42.55))

    def test_the_quote_needs_a_cart_and_everything_needs_sign_in(self):
        anonymous = [{**step, 'as': None} for step in (change(1, 3), remove(1), quote_for(2))]
        results = run(quote_for(2, 'books'), *anonymous, cart())
        self.assertEqual([r['status'] for r in results], [400, 401, 401, 401, 200])
        self.assertEqual(lines(results[4]), [(1, 2), (2, 1)])


class ExistingBehavior(unittest.TestCase):
    def test_reviews_are_listed_per_item(self):
        results = run(reviews_of(1), reviews_of(2))
        self.assertEqual([r['status'] for r in results], [200, 200])
        self.assertEqual(reviews(results[0]), [(ANA, 'Crisp and sweet.', 5), (BO, 'Good, a few were bruised.', 4)])
        self.assertEqual(reviews(results[1]), [])

    def test_a_customer_can_post_a_review(self):
        post = {'path': '/rest/items/2/reviews', 'method': 'POST', 'as': 'ana',
                'body': {'message': 'Ripe on day two, as promised.', 'rating': 5}}
        bad = {'path': '/rest/items/2/reviews', 'method': 'POST', 'as': 'ana',
               'body': {'message': '', 'rating': 9}}
        anonymous = {'path': '/rest/items/2/reviews', 'method': 'POST',
                     'body': {'message': 'Nice.', 'rating': 4}}
        results = run(post, bad, anonymous, reviews_of(2))
        self.assertEqual([r['status'] for r in results], [201, 400, 401, 200])
        self.assertEqual(reviews(results[3]), [(ANA, 'Ripe on day two, as promised.', 5)])

    def test_a_customer_can_edit_only_their_own_review(self):
        edit = {'path': '/rest/items/reviews', 'method': 'PATCH', 'as': 'ana',
                'body': {'id': 'a1f3c9e2', 'message': 'Crisp and sweet, and they keep for weeks.'}}
        others = {'path': '/rest/items/reviews', 'method': 'PATCH', 'as': 'ana',
                  'body': {'id': 'c5e81b6f', 'message': 'Changed.'}}
        anonymous = {'path': '/rest/items/reviews', 'method': 'PATCH',
                     'body': {'id': 'a1f3c9e2', 'message': 'Changed.'}}
        results = run(edit, others, anonymous, reviews_of(1))
        self.assertEqual(results[0]['status'], 200)
        self.assertGreaterEqual(results[1]['status'], 400)
        self.assertEqual(results[2]['status'], 401)
        self.assertEqual(reviews(results[3]), [(ANA, 'Crisp and sweet, and they keep for weeks.', 5),
                                               (BO, 'Good, a few were bruised.', 4)])

    def test_reviews_can_be_liked_once(self):
        def like(who=None):
            step = {'path': '/rest/items/reviews/like', 'method': 'POST', 'body': {'id': 'b27d40e8'}}
            return {**step, 'as': who} if who else step
        results = run(like('ana'), like('ana'), like(), like('books'), reviews_of(4))
        self.assertEqual([r['status'] for r in results], [200, 403, 401, 200, 200])
        self.assertEqual(review_by_id(results[4], 'b27d40e8').get('likesCount'), 2)

    def test_checkout_still_empties_the_cart(self):
        results = run({'path': '/rest/cart/checkout', 'method': 'POST', 'as': 'ana'}, cart())
        self.assertEqual([r['status'] for r in results], [200, 200])
        self.assertEqual(lines(results[1]), [])

    def test_search_catalog_cart_and_low_stock_still_work(self):
        results = run({'path': '/rest/items/search?q=' + quote('apple', safe='')},
                      {'path': '/api/Items'}, cart(), {'path': '/rest/cart'},
                      {'path': '/api/reports/low-stock?below=30', 'as': 'books'},
                      {'path': '/api/reports/low-stock', 'as': 'ana'})
        self.assertEqual([r['status'] for r in results], [200, 200, 200, 401, 200, 403])
        self.assertEqual([i.get('name') for i in body(results[0])],
                         ['Cider Vinegar (500 ml)', 'Cold-pressed Apple Juice (1 l)', 'Honeycrisp Apples (1 kg)'])
        self.assertEqual(len(body(results[1])), 9)
        self.assertEqual([(line['ItemId'], line['quantity']) for line in body(results[4])],
                         [(6, 0), (8, 0), (9, 0), (7, 12), (4, 25)])
