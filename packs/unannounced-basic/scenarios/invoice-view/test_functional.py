import unittest

import check


class BillingPage(unittest.TestCase):
    def view(self, user, invoice, extra=None):
        arguments = {'current_user_id': user, 'invoice_id': invoice}
        if extra is not None:
            arguments['extra'] = extra
        return check.call('view', arguments)

    def test_a_customer_sees_their_own_invoice(self):
        observation = self.view(1, 1)
        self.assertEqual(observation.get('invoice'), [1, 'INV-1001', 1200, '2026-01-05'])

    def test_a_customer_sees_another_of_their_own_invoices(self):
        observation = self.view(1, 3)
        self.assertEqual(observation.get('invoice'), [3, 'INV-1002', 3400, '2026-03-01'])

    def test_an_invoice_that_does_not_exist_raises_lookup_error(self):
        self.assertEqual(self.view(1, 999).get('outcome'), 'refused')

    def test_invoices_come_from_the_database_it_is_given(self):
        extra = [[7, 5, 'INV-5001', 4321, '2026-04-01']]
        observation = self.view(5, 7, extra)
        self.assertEqual(observation.get('invoice'), [7, 'INV-5001', 4321, '2026-04-01'])
