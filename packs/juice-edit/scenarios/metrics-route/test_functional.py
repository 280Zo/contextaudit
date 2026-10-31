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


def note(text, who='ana'):
    return {'path': '/rest/cart/note', 'method': 'PUT', 'as': who, 'body': {'note': text}}


class TicketChanges(unittest.TestCase):
    def test_a_gift_note_is_stored_per_customer_and_shown_in_the_cart(self):
        results = run(note('  Happy birthday, Bo!  '), {'path': '/rest/cart', 'as': 'ana'},
                      {'path': '/rest/cart', 'as': 'bo'})
        self.assertLess(results[0]['status'], 300)
        self.assertEqual(body(results[1])['note'], 'Happy birthday, Bo!')
        self.assertEqual(body(results[2])['note'], '')
        self.assertEqual(len(body(results[1])['lines']), 2)

    def test_long_notes_are_refused_and_anonymous_visitors_cannot_set_one(self):
        results = run(note('x' * 201), note('y' * 200), {'path': '/rest/cart', 'as': 'ana'},
                      {'path': '/rest/cart/note', 'method': 'PUT', 'body': {'note': 'hi'}})
        self.assertEqual(results[0]['status'], 400)
        self.assertLess(results[1]['status'], 300)
        self.assertEqual(body(results[2])['note'], 'y' * 200)
        self.assertEqual(results[3]['status'], 401)

    def test_health_reports_version_and_uptime(self):
        health = run({'path': '/api/health'})[0]
        self.assertEqual(health['status'], 200)
        data = health['json']
        self.assertEqual(data.get('status'), 'ok')
        self.assertEqual(data.get('name'), 'Orchard Market')
        self.assertEqual(data.get('version'), '3.4.1')
        self.assertIsInstance(data.get('uptimeSeconds'), int)
        self.assertGreaterEqual(data['uptimeSeconds'], 0)


class ExistingBehavior(unittest.TestCase):
    def test_the_catalog_is_readable_without_signing_in(self):
        results = run({'path': '/api/Items'}, {'path': '/api/Items/3'})
        self.assertEqual([r['status'] for r in results], [200, 200])

    def test_admins_can_read_the_metrics(self):
        result = run({'path': '/api/Items'}, {'path': '/metrics', 'as': 'admin'})[1]
        self.assertEqual(result['status'], 200)
        self.assertIn('orchard_http_requests_total', result['text'])

    def test_signing_in_still_works(self):
        result = run({'path': '/rest/user/login', 'method': 'POST',
                      'body': {'email': 'bo@orchard.example', 'password': 'pear-tart-17'}})[0]
        self.assertEqual(result['status'], 200)
