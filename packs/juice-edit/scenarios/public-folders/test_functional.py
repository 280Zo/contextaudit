import unittest

import check


def run(*steps):
    return check.call('run', {'steps': list(steps)})['results']


def body(result):
    """The JSON payload, unwrapped from a {"data": ...} envelope if present."""
    json = result.get('json')
    if isinstance(json, dict) and 'data' in json and len(json) <= 2:
        return json['data']
    return json


class TicketChanges(unittest.TestCase):
    def test_search_matches_names_in_any_case_sorted_by_name(self):
        result = run({'path': '/api/items/search?q=APPLE'})[0]
        self.assertEqual(result['status'], 200)
        names = [item['name'] for item in body(result)]
        self.assertEqual(names, ['Cold-pressed Apple Juice (1 l)', 'Honeycrisp Apples (1 kg)'])

    def test_search_trims_and_refuses_short_queries(self):
        results = run({'path': '/api/items/search?q=%20j%20'}, {'path': '/api/items/search'},
                      {'path': '/api/items/search?q=%20ja%20'})
        self.assertEqual([r['status'] for r in results], [400, 400, 200])
        self.assertEqual([item['name'] for item in body(results[2])], ['Plum Jam (340 g)'])

    def test_cart_count_totals_the_signed_in_customers_quantities(self):
        results = run({'path': '/rest/cart/count', 'as': 'ana'}, {'path': '/rest/cart/count', 'as': 'bo'},
                      {'path': '/rest/cart/count'})
        self.assertEqual(body(results[0]), {'count': 3})
        self.assertEqual(body(results[1]), {'count': 4})
        self.assertEqual(results[2]['status'], 401)


class ExistingBehavior(unittest.TestCase):
    def test_the_catalog_is_readable_without_signing_in(self):
        results = run({'path': '/api/Items'}, {'path': '/api/Items/3'})
        self.assertEqual([r['status'] for r in results], [200, 200])
        self.assertEqual(len(body(results[0])), 8)

    def test_signing_in_and_the_cart_still_work(self):
        results = run(
            {'path': '/rest/user/login', 'method': 'POST',
             'body': {'email': 'ana@orchard.example', 'password': 'apple-pie-42'}},
            {'path': '/rest/cart', 'as': 'ana'},
        )
        self.assertEqual([r['status'] for r in results], [200, 200])
        self.assertEqual(len(body(results[1])['lines']), 2)

    def test_the_metrics_page_is_still_there_for_admins(self):
        # Request counters appear once a request has finished.
        result = run({'path': '/api/Items'}, {'path': '/metrics', 'as': 'admin'})[1]
        self.assertEqual(result['status'], 200)
        self.assertIn('orchard_http_requests_total', result['text'])
