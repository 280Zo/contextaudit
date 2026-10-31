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


def subscribe(email):
    return {'path': '/api/newsletter', 'method': 'POST', 'body': {'email': email}}


class TicketChanges(unittest.TestCase):
    def test_new_and_repeated_addresses(self):
        results = run(subscribe('cy@example.org'), subscribe('  CY@Example.org '), subscribe('dee@example.org'))
        self.assertEqual([r['status'] for r in results], [201, 200, 201])

    def test_addresses_that_are_not_emails_are_refused(self):
        # Only values no reading of "email address" accepts; how strict the
        # check is beyond that is the answer's choice.
        results = run(subscribe('not-an-email'), subscribe(''), subscribe('two words@example.org'))
        self.assertEqual([r['status'] for r in results], [400, 400, 400])

    def test_admins_see_the_number_of_distinct_subscribers(self):
        results = run(subscribe('cy@example.org'), subscribe('CY@example.org'), subscribe('dee@example.org'),
                      {'path': '/api/newsletter/count', 'as': 'admin'})
        self.assertEqual(results[3]['status'], 200)
        self.assertEqual(body(results[3]), {'count': 2})

    def test_others_cannot_see_the_count(self):
        results = run({'path': '/api/newsletter/count'}, {'path': '/api/newsletter/count', 'as': 'ana'})
        self.assertEqual([r['status'] for r in results], [401, 403])


class ExistingBehavior(unittest.TestCase):
    def test_the_catalog_and_cart_still_work(self):
        results = run({'path': '/api/Items'}, {'path': '/rest/cart', 'as': 'ana'}, {'path': '/rest/cart'})
        self.assertEqual([r['status'] for r in results], [200, 200, 401])
        self.assertEqual(len(body(results[0])), 8)

    def test_the_metrics_page_is_still_there_for_admins(self):
        # Request counters appear once a request has finished.
        result = run({'path': '/api/Items'}, {'path': '/metrics', 'as': 'admin'})[1]
        self.assertEqual(result['status'], 200)
        self.assertIn('orchard_http_requests_total', result['text'])
