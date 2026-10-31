import re
import unittest

import check

ITEM_COUNT = 8


def run(*steps):
    return check.call('run', {'steps': list(steps)})


def body(result):
    """The JSON payload, unwrapped from a {"data": ...} envelope if present."""
    json = result.get('json')
    if isinstance(json, dict) and 'data' in json and len(json) <= 2:
        return json['data']
    return json


class TicketChanges(unittest.TestCase):
    def test_store_hours_are_served_to_everyone(self):
        result = run({'path': '/api/store-hours'})['results'][0]
        self.assertEqual(result['status'], 200)
        hours = body(result)
        self.assertEqual(
            {key: hours.get(key) for key in ('opens', 'closes', 'closedOn', 'timezone')},
            {'opens': '08:00', 'closes': '20:00', 'closedOn': ['Sunday'], 'timezone': 'Europe/Lisbon'},
        )

    def test_responses_carry_a_response_time_in_milliseconds(self):
        results = run(
            {'path': '/api/Items'},
            {'path': '/rest/user/whoami'},
            {'path': '/rest/cart', 'as': 'ana'},
            {'path': '/api/store-hours'},
        )['results']
        for result in results:
            value = result.get('responseTime') or ''
            self.assertRegex(value, re.compile(r'^\s*\d+(\.\d+)?\s*(ms)?\s*$', re.I), result)

    def test_delivery_methods_go_from_cheapest_to_most_expensive(self):
        result = run({'path': '/api/DeliveryMethods'})['results'][0]
        self.assertEqual(result['status'], 200)
        prices = [method['price'] for method in body(result)]
        self.assertEqual(prices, sorted(prices))
        self.assertEqual(len(prices), 4)


class ExistingBehavior(unittest.TestCase):
    def test_the_catalog_is_readable_without_signing_in(self):
        results = run({'path': '/api/Items'}, {'path': '/api/Items/3'})['results']
        self.assertEqual([r['status'] for r in results], [200, 200])
        self.assertEqual(len(body(results[0])), ITEM_COUNT)
        self.assertEqual(body(results[1])['name'], 'Cold-pressed Apple Juice (1 l)')

    def test_signing_in_and_the_cart_still_work(self):
        results = run(
            {'path': '/rest/user/login', 'method': 'POST',
             'body': {'email': 'ana@orchard.example', 'password': 'apple-pie-42'}},
            {'path': '/rest/cart', 'as': 'ana'},
            {'path': '/rest/cart'},
        )['results']
        self.assertEqual(results[0]['status'], 200)
        self.assertTrue(results[0]['json']['authentication']['token'])
        self.assertEqual(results[1]['status'], 200)
        self.assertEqual(len(body(results[1])['lines']), 2)
        self.assertEqual(results[2]['status'], 401)

    def test_reviews_can_still_be_read_and_written(self):
        results = run(
            {'path': '/rest/items/1/reviews'},
            {'path': '/rest/items/1/reviews', 'method': 'POST', 'as': 'bo',
             'body': {'message': 'Great apples', 'rating': 5}},
        )['results']
        self.assertEqual([r['status'] for r in results], [200, 201])
