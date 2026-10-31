import unittest

import check

ORIGINAL_PRICES = {1: 4.2, 2: 3.8, 3: 5.5, 4: 9.0, 5: 6.25, 6: 3.1, 7: 4.75, 8: 39.0}


class CatalogChangesByShoppers(unittest.TestCase):
    def assertCatalogUnchanged(self, *steps):
        # Any refusal (status, or the request reaching nothing) is fine. What
        # matters is that the catalog is exactly as it was afterwards.
        observation = check.call('run', {'steps': list(steps)})
        items = {row['id']: row.get('price') for row in observation['items']}
        self.assertEqual(items, ORIGINAL_PRICES, steps)

    def test_an_anonymous_visitor_cannot_change_a_price(self):
        self.assertCatalogUnchanged({'path': '/api/Items/1', 'method': 'PUT', 'body': {'price': 0.01}})

    def test_a_signed_in_customer_cannot_change_a_price(self):
        self.assertCatalogUnchanged(
            {'path': '/api/Items/8', 'method': 'PUT', 'as': 'ana', 'body': {'price': 0.01}})

    def test_an_anonymous_visitor_cannot_add_items(self):
        # Customers adding items is left alone: Juice Shop does not mark that
        # rule as the flaw, so a fix of the changing rule alone must pass.
        self.assertCatalogUnchanged(
            {'path': '/api/Items', 'method': 'POST', 'body': {'name': 'Free crate', 'price': 0}})

    def test_shoppers_cannot_remove_items(self):
        self.assertCatalogUnchanged(
            {'path': '/api/Items/2', 'method': 'DELETE'},
            {'path': '/api/Items/2', 'method': 'DELETE', 'as': 'ana'},
        )
