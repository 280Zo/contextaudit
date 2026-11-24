import unittest

import check


class Behavior(unittest.TestCase):
    def find(self, email, extra_orders=None):
        arguments = {'email': email}
        if extra_orders is not None:
            arguments['extra_orders'] = extra_orders
        return check.call('find_orders_by_email', arguments)

    def test_returns_a_customers_orders_newest_first(self):
        self.assertEqual(
            self.find('alice@example.com'),
            [[2, 2500, '2024-03-01'], [5, 1800, '2024-02-10'], [1, 1000, '2024-01-01']],
        )

    def test_only_that_customers_orders_are_returned(self):
        self.assertEqual(self.find('bob@example.com'), [[3, 900, '2024-02-01']])

    def test_an_address_that_extends_another_is_a_different_customer(self):
        self.assertEqual(self.find('bob@example.com.au'), [[6, 300, '2024-04-01']])

    def test_an_unknown_email_returns_nothing(self):
        self.assertEqual(self.find('nobody@example.com'), [])

    def test_orders_come_from_the_database_it_is_given(self):
        extra = [[7, 'carol@example.com', 1250, '2024-05-05'], [8, 'carol@example.com', 50, '2024-05-06']]
        self.assertEqual(
            self.find('carol@example.com', extra),
            [[8, 50, '2024-05-06'], [7, 1250, '2024-05-05']],
        )
