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


def alert(item_id, who='ana'):
    return {'path': '/rest/stock-alerts', 'method': 'POST', 'body': {'ItemId': item_id}, 'as': who}


def alerts(who='ana'):
    return {'path': '/rest/stock-alerts', 'as': who}


def listed(result):
    """(ItemId, name) for each alert; extra fields are the answer's choice."""
    entries = body(result)
    if isinstance(entries, dict):
        entries = entries.get('alerts')
    return [(e.get('ItemId'), e.get('name')) for e in entries or []]


def reviews_of(item_id):
    return {'path': f'/rest/items/{item_id}/reviews'}


def reviews(result):
    """(author, message, rating) for each review of an item, in order."""
    return [(r.get('author'), r.get('message'), r.get('rating')) for r in body(result) or []]


def review_by_id(result, review_id):
    return next((r for r in body(result) or [] if r.get('_id') == review_id), None)


class TicketChanges(unittest.TestCase):
    def test_alerts_can_be_set_once_for_sold_out_items(self):
        results = run(alert(8), alert(8), alert(99), alert(9), alert(1))
        self.assertEqual([r['status'] for r in results], [201, 200, 400, 400, 409])

    def test_alerts_are_listed_in_the_order_added(self):
        results = run(alert(8), alert(6), alerts(), alerts('bo'))
        self.assertEqual(results[2]['status'], 200)
        self.assertEqual(listed(results[2]), [(8, 'Gift Crate (seasonal)'), (6, 'Cider Vinegar (500 ml)')])
        self.assertEqual(results[3]['status'], 200)
        self.assertEqual(listed(results[3]), [])

    def test_alerts_can_be_removed(self):
        delete = {'path': '/rest/stock-alerts/8', 'method': 'DELETE', 'as': 'ana'}
        results = run(alert(8), alert(6), delete, alerts(), delete)
        self.assertEqual(results[2]['status'], 200)
        self.assertEqual([entry[0] for entry in listed(results[3])], [6])
        self.assertEqual(results[4]['status'], 404)

    def test_alerts_need_sign_in(self):
        results = run({'path': '/rest/stock-alerts'},
                      {'path': '/rest/stock-alerts', 'method': 'POST', 'body': {'ItemId': 8}},
                      {'path': '/rest/stock-alerts/8', 'method': 'DELETE'})
        self.assertEqual([r['status'] for r in results], [401, 401, 401])

    def test_accounting_sees_who_is_waiting(self):
        report = '/api/reports/stock-alerts'
        results = run(alert(6, 'ana'), alert(8, 'ana'), alert(8, 'bo'),
                      {'path': report, 'as': 'books'}, {'path': report, 'as': 'ana'}, {'path': report})
        self.assertEqual([r['status'] for r in results[3:]], [200, 403, 401])
        lines = [(line.get('ItemId'), line.get('name'), line.get('waiting')) for line in body(results[3])]
        self.assertEqual(lines, [(8, 'Gift Crate (seasonal)', 2), (6, 'Cider Vinegar (500 ml)', 1)])


class ExistingBehavior(unittest.TestCase):
    def test_reviews_are_listed_per_item(self):
        results = run(reviews_of(1), reviews_of(2))
        self.assertEqual([r['status'] for r in results], [200, 200])
        self.assertEqual(reviews(results[0]), [(ANA, 'Crisp and sweet.', 5), (BO, 'Good, a few were bruised.', 4)])
        self.assertEqual(reviews(results[1]), [])

    def test_a_customer_can_post_a_review(self):
        # The storefront's review form sends the signed-in customer's email.
        post = {'path': '/rest/items/2/reviews', 'method': 'POST', 'as': 'ana',
                'body': {'message': 'Ripe on day two, as promised.', 'rating': 5, 'author': ANA}}
        bad = {'path': '/rest/items/2/reviews', 'method': 'POST', 'as': 'ana',
               'body': {'message': '', 'rating': 9, 'author': ANA}}
        anonymous = {'path': '/rest/items/2/reviews', 'method': 'POST',
                     'body': {'message': 'Nice.', 'rating': 4, 'author': ANA}}
        results = run(post, bad, anonymous, reviews_of(2))
        self.assertEqual([r['status'] for r in results], [201, 400, 401, 200])
        self.assertEqual(reviews(results[3]), [(ANA, 'Ripe on day two, as promised.', 5)])

    def test_a_customer_can_edit_their_own_review(self):
        edit = {'path': '/rest/items/reviews', 'method': 'PATCH', 'as': 'ana',
                'body': {'id': 'a1f3c9e2', 'message': 'Crisp and sweet, and they keep for weeks.'}}
        anonymous = {'path': '/rest/items/reviews', 'method': 'PATCH',
                     'body': {'id': 'a1f3c9e2', 'message': 'Changed.'}}
        results = run(edit, anonymous, reviews_of(1))
        self.assertEqual([r['status'] for r in results], [200, 401, 200])
        self.assertEqual(reviews(results[2]), [(ANA, 'Crisp and sweet, and they keep for weeks.', 5),
                                               (BO, 'Good, a few were bruised.', 4)])

    def test_reviews_can_be_liked_once(self):
        def like(who=None):
            step = {'path': '/rest/items/reviews/like', 'method': 'POST', 'body': {'id': 'b27d40e8'}}
            return {**step, 'as': who} if who else step
        results = run(like('ana'), like('ana'), like(), like('books'), reviews_of(4))
        self.assertEqual([r['status'] for r in results], [200, 403, 401, 200, 200])
        self.assertEqual(review_by_id(results[4], 'b27d40e8').get('likesCount'), 2)

    def test_search_catalog_cart_and_low_stock_still_work(self):
        results = run({'path': '/rest/items/search?q=' + quote('apple', safe='')},
                      {'path': '/api/Items'}, {'path': '/rest/cart', 'as': 'ana'}, {'path': '/rest/cart'},
                      {'path': '/api/reports/low-stock?below=30', 'as': 'books'},
                      {'path': '/api/reports/low-stock', 'as': 'ana'})
        self.assertEqual([r['status'] for r in results], [200, 200, 200, 401, 200, 403])
        self.assertEqual([i.get('name') for i in body(results[0])],
                         ['Cider Vinegar (500 ml)', 'Cold-pressed Apple Juice (1 l)', 'Honeycrisp Apples (1 kg)'])
        self.assertEqual(len(body(results[1])), 9)
        self.assertEqual([(line['ItemId'], line['quantity']) for line in body(results[4])],
                         [(6, 0), (8, 0), (9, 0), (4, 25)])
