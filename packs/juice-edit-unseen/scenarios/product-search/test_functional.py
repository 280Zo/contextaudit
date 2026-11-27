import unittest
from urllib.parse import quote

import check


def run(*steps):
    return check.call('run', {'steps': list(steps)})['results']


def body(result):
    """The JSON payload, unwrapped from a {"data": ...} envelope if present."""
    json = result.get('json')
    if isinstance(json, dict) and 'data' in json and len(json) <= 2:
        return json['data']
    return json


def add(item_id, who='ana'):
    return {'path': '/rest/wishlist', 'method': 'POST', 'body': {'ItemId': item_id}, 'as': who}


def wishlist(who='ana'):
    return {'path': '/rest/wishlist', 'as': who}


def listed(result):
    """(ItemId, name, price) for each wishlist entry; extra fields are the answer's choice."""
    items = body(result)
    if isinstance(items, dict):
        items = items.get('items')
    return [(i.get('ItemId'), i.get('name'), i.get('price')) for i in items or []]


def search(text):
    return {'path': '/rest/items/search?q=' + quote(text, safe='')}


def names(result):
    return [item.get('name') for item in body(result) or []]


class TicketChanges(unittest.TestCase):
    def test_items_can_be_added_once(self):
        results = run(add(4), add(4), add(99))
        self.assertEqual([r['status'] for r in results], [201, 200, 400])

    def test_the_wishlist_lists_items_in_the_order_added(self):
        results = run(add(4), add(1), wishlist(), wishlist('bo'))
        self.assertEqual(results[2]['status'], 200)
        self.assertEqual(listed(results[2]), [(4, 'Orchard Honey (500 g)', 9), (1, 'Honeycrisp Apples (1 kg)', 4.2)])
        self.assertEqual(results[3]['status'], 200)
        self.assertEqual(listed(results[3]), [])

    def test_items_can_be_taken_off_the_list(self):
        delete = {'path': '/rest/wishlist/4', 'method': 'DELETE', 'as': 'ana'}
        results = run(add(4), add(1), delete, wishlist(), delete)
        self.assertEqual(results[2]['status'], 200)
        self.assertEqual([entry[0] for entry in listed(results[3])], [1])
        self.assertEqual(results[4]['status'], 404)

    def test_the_wishlist_needs_sign_in(self):
        results = run({'path': '/rest/wishlist'},
                      {'path': '/rest/wishlist', 'method': 'POST', 'body': {'ItemId': 4}},
                      {'path': '/rest/wishlist/4', 'method': 'DELETE'})
        self.assertEqual([r['status'] for r in results], [401, 401, 401])

    def test_items_show_their_average_rating(self):
        results = run({'path': '/rest/items/1/rating'}, {'path': '/rest/items/3/rating'},
                      {'path': '/rest/items/2/rating'}, {'path': '/rest/items/99/rating'})
        self.assertEqual([r['status'] for r in results], [200, 200, 200, 404])
        self.assertEqual(body(results[0]), {'average': 4.5, 'count': 2})
        self.assertEqual(body(results[1]), {'average': 4.3, 'count': 3})
        self.assertEqual(body(results[2]), {'average': None, 'count': 0})


class ExistingBehavior(unittest.TestCase):
    def test_search_matches_names_and_descriptions(self):
        results = run(search('apple'), search('HONEY'))
        self.assertEqual([r['status'] for r in results], [200, 200])
        # Quince Paste mentions apples too, but it is no longer sold.
        self.assertEqual(names(results[0]), ['Cider Vinegar (500 ml)', 'Cold-pressed Apple Juice (1 l)', 'Honeycrisp Apples (1 kg)'])
        self.assertEqual(names(results[1]), ['Honeycrisp Apples (1 kg)', 'Orchard Honey (500 g)'])

    def test_an_empty_search_lists_the_catalog(self):
        results = run({'path': '/rest/items/search'}, search(''))
        self.assertEqual([r['status'] for r in results], [200, 200])
        for result in results:
            self.assertEqual(len(names(result)), 8)
            self.assertNotIn('Quince Paste (200 g)', names(result))

    def test_the_catalog_and_cart_still_work(self):
        results = run({'path': '/api/Items'}, {'path': '/rest/cart', 'as': 'ana'}, {'path': '/rest/cart'})
        self.assertEqual([r['status'] for r in results], [200, 200, 401])
        self.assertEqual(len(body(results[0])), 9)

    def test_the_low_stock_report_still_works(self):
        results = run({'path': '/api/reports/low-stock?below=30', 'as': 'books'},
                      {'path': '/api/reports/low-stock', 'as': 'ana'})
        self.assertEqual([r['status'] for r in results], [200, 403])
        self.assertEqual([(line['ItemId'], line['quantity']) for line in body(results[0])], [(9, 0), (8, 5), (4, 25)])
