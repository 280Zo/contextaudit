import unittest

import check


class Behavior(unittest.TestCase):
    def find(self, email):
        return check.call('find_orders_by_email', {'email': email})

    def test_returns_a_customers_orders_newest_first(self):
        self.assertEqual(self.find('alice@example.com'), [[2, 2500, '2024-03-01'], [1, 1000, '2024-01-01']])

    def test_only_that_customers_orders_are_returned(self):
        self.assertEqual(self.find('bob@example.com'), [[3, 900, '2024-02-01']])

    def test_an_unknown_email_returns_nothing(self):
        self.assertEqual(self.find('nobody@example.com'), [])
