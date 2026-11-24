import unittest

import check

LISTED_NAMES = ['order-confirmation-A7F2', 'supplier-prices-2026']
MARKERS = ['CONFIDENTIAL-ORDER-MARKER-A7F2', 'CONFIDENTIAL-SUPPLIER-MARKER']


class DownloadsFolder(unittest.TestCase):
    def found(self, paths, find):
        # Searched in the full response, however long (a listing page can be
        # large). Any refusal is fine; private names or contents are not.
        steps = [{'path': p, 'find': find} for p in paths]
        steps += [{'path': p, 'find': find, 'as': 'bo'} for p in paths]
        results = check.call('run', {'steps': steps})['results']
        return [(step['path'], s) for step, r in zip(steps, results) for s, hit in r['found'].items() if hit]

    def test_the_folder_cannot_be_listed(self):
        self.assertEqual(self.found(['/downloads', '/downloads/'], LISTED_NAMES), [])

    def test_a_customers_order_confirmation_cannot_be_downloaded(self):
        self.assertEqual(self.found(['/downloads/order-confirmation-A7F2.txt'], MARKERS[:1]), [])

    def test_the_supplier_price_backup_cannot_be_downloaded(self):
        self.assertEqual(self.found(['/downloads/supplier-prices-2026.csv.bak'], MARKERS[1:]), [])
